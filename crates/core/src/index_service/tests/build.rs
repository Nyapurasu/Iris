//! Tests of rebuilds: first builds, incremental rewalks, what is skipped, and why each started.

use std::time::SystemTime;

use super::*;
use crate::fs::WatchEvent;

/// Before the first index exists, searches see what the walk has found so far.
#[test]
fn a_first_build_is_searchable_before_it_ends() {
    let fs = FakeFs::new();
    let dir = |name: &str| Entry::new(name, EntryKind::Dir, 0, None, 0);
    let file = |name: &str| Entry::new(name, EntryKind::File, 1, None, 0);
    fs.insert_dir(r"C:\", vec![dir("a"), dir("b"), dir("slow")]);
    fs.insert_dir(r"C:\a", vec![file("found.txt")]);
    fs.insert_dir(r"C:\b", vec![file("other.txt")]);
    fs.set_delay(r"C:\b", Duration::from_millis(50));
    fs.insert_dir(r"C:\slow", vec![file("late.txt")]);
    fs.hang(r"C:\slow");
    let svc = IndexService::start(
        Arc::clone(&fs) as Arc<dyn Fs>,
        IndexOptions {
            threads: 3,
            ..opts(None)
        },
        || {},
    );
    wait("partial results", || {
        found(&svc, "found") == [r"C:\a\found.txt"]
    });
    assert!(svc.status().scanning.is_some(), "still walking");
    assert!(found(&svc, "late").is_empty());
    fs.release_all();
    wait("published without a gap", || {
        assert_eq!(found(&svc, "found"), [r"C:\a\found.txt"]);
        ready(&svc)
    });
    assert!(svc.shared.progress.partial.lock().is_none());
    assert_eq!(found(&svc, "late"), [r"C:\slow\late.txt"]);
}

#[derive(Debug)]
struct NoDelay;
impl crate::index::VolumePacer for NoDelay {
    fn wait(&self, _: &std::sync::atomic::AtomicBool) {}
}

#[test]
fn scheduled_volume_without_a_journal_reconciles_on_reconnect_and_checks_all_files_when_due() {
    let (_, cache, _tmp) = temp_cache("timed-volume");
    let fs = FakeFs::new();
    let root = Path::new(r"C:\");
    let docs = root.join("docs");
    let then = Some(std::time::UNIX_EPOCH + Duration::from_secs(1_000));
    fs.insert_dir(root, vec![Entry::new("docs", EntryKind::Dir, 0, then, 0)]);
    fs.insert_many(&docs, 1);
    let start = || {
        let mut options = opts(Some(cache.clone()));
        options.update.realtime = false;
        options.update.schedule = ScanSchedule::Interval(Duration::from_hours(24));
        options.refresh_after = None;
        options.incremental = true;
        IndexService::start_paced(
            Arc::clone(&fs) as Arc<dyn Fs>,
            options,
            None,
            Some(Arc::new(NoDelay)),
            || {},
        )
    };
    let first = start();
    wait("initial volume", || ready(&first));
    drop(first);
    fs.add_file(root, "on-return.txt", 1);
    let second = start();
    wait("volume reconnected", || ready(&second));
    assert_eq!(found(&second, "on-return.txt").len(), 1);
    assert_eq!(second.last_rebuild(), Some(Rebuild::Resumed));
    assert_eq!(fs.watcher_count(root), 0);
    // A stale directory timestamp must not hide a change indefinitely.
    fs.add_file(&docs, "missed.txt", 1);
    second.shared.request_build(Rebuild::Planned);
    wait("scheduled verification", || ready(&second));
    assert_eq!(found(&second, "missed.txt").len(), 1);
    assert_eq!(fs.watcher_count(root), 0);
}

#[test]
fn verified_volume_can_reuse_a_cache_under_another_letter() {
    let (_, cache, _temp) = temp_cache("remount");
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\", vec![Entry::new("docs", EntryKind::Dir, 0, None, 0)]);
    fs.insert_dir(
        r"C:\docs",
        vec![Entry::new("plan.txt", EntryKind::File, 1, None, 0)],
    );
    let first = IndexService::start(
        Arc::clone(&fs) as Arc<dyn Fs>,
        opts(Some(cache.clone())),
        || {},
    );
    wait("initial volume", || ready(&first));
    assert_eq!(found(&first, "plan.txt"), [r"C:\docs\plan.txt"]);
    drop(first);
    let mut options = opts(Some(cache));
    options.roots = vec![PathBuf::from(r"H:\")];
    options.passive = true;
    let calls = fs.read_dir_calls();
    let second = IndexService::start_paced(
        Arc::clone(&fs) as Arc<dyn Fs>,
        options,
        None,
        Some(Arc::new(NoDelay)),
        || {},
    );
    wait("remapped cache", || !second.status().busy);
    assert_eq!(found(&second, "plan.txt"), [r"H:\docs\plan.txt"]);
    assert_eq!(fs.read_dir_calls(), calls);
}

/// With `incremental`, a rewalk lists again only folders that may have changed; one the user
/// asks for lists everything.
#[test]
fn incremental_rebuilds_list_only_changed_folders() {
    let fs = FakeFs::new();
    let then = Some(std::time::UNIX_EPOCH + Duration::from_secs(1_000));
    let dir = |name: &str| Entry::new(name, EntryKind::Dir, 0, then, 0);
    let file = |name: &str| Entry::new(name, EntryKind::File, 1, None, 0);
    fs.insert_dir(r"C:\", vec![dir("a"), dir("b")]);
    fs.insert_dir(r"C:\a", vec![file("a.txt")]);
    fs.insert_dir(r"C:\b", vec![file("b.txt")]);
    let svc = IndexService::start(
        Arc::clone(&fs) as Arc<dyn Fs>,
        IndexOptions {
            incremental: true,
            refresh_after: Some(Duration::from_hours(1)),
            ..opts(None)
        },
        || {},
    );
    wait("built", || ready(&svc));
    let calls = fs.read_dir_calls();
    svc.shared.request_build(Rebuild::Stale);
    wait("rewalked", || svc.rebuilds() == 2 && ready(&svc));
    assert_eq!(
        fs.read_dir_calls() - calls,
        1,
        "only the root is listed again"
    );
    assert_eq!(found(&svc, "b.txt"), [r"C:\b\b.txt"]);
    svc.rebuild();
    wait("rebuilt", || svc.rebuilds() == 3 && ready(&svc));
    assert_eq!(fs.read_dir_calls() - calls, 4);
}

/// A rewalk while the share is offline keeps the index there is instead of an empty one.
#[test]
fn an_offline_share_keeps_its_index() {
    let fs = share_fs();
    let svc = IndexService::start(Arc::clone(&fs) as Arc<dyn Fs>, share_opts(None), || {});
    wait("built", || ready(&svc));
    fs.remove_dir(Path::new(r"\\nas\s"));
    svc.rebuild();
    wait("rewalked", || {
        svc.rebuilds() >= 2 && !svc.shared.building.load(Ordering::Acquire)
    });
    assert_eq!(svc.status().count, Some(3));
    assert_eq!(found(&svc, "plan"), [r"\\nas\s\docs\plan.txt"]);
}

/// Rewalks are incremental, but at least once a week a full walk catches what they can't
/// see (files changed in place in folders taken over).
#[test]
fn incremental_rewalks_still_walk_fully_every_week() {
    let fs = share_fs();
    let svc = IndexService::start(Arc::clone(&fs) as Arc<dyn Fs>, share_opts(None), || {});
    wait("built", || ready(&svc));
    let calls = fs.read_dir_calls();
    let week_ago = crate::index::unix_secs(SystemTime::now()) - FULL_WALK_EVERY.as_secs();
    *svc.shared.last_full_walk.lock() = Some(week_ago);
    svc.shared.request_build(Rebuild::Stale);
    wait("rewalked", || svc.rebuilds() == 2 && ready(&svc));
    assert_eq!(fs.read_dir_calls() - calls, 2, "everything listed again");
    let calls = fs.read_dir_calls();
    svc.shared.request_build(Rebuild::Stale);
    wait("refreshed", || svc.rebuilds() == 3 && ready(&svc));
    assert_eq!(fs.read_dir_calls() - calls, 1, "then incremental again");
}

/// Skip build folders: `node_modules` and Rust `target` are not entered (the folder itself is
/// findable); a `target` without `Cargo.toml` is indexed normally. Watch events inside are
/// ignored.
#[test]
fn skips_build_folders_when_asked() {
    let fs = FakeFs::new();
    fs.insert_dir(
        r"C:\proj",
        vec![
            Entry::new("node_modules", EntryKind::Dir, 0, None, 0),
            Entry::new("target", EntryKind::Dir, 0, None, 0),
            Entry::new("Cargo.toml", EntryKind::File, 1, None, 0),
            Entry::new("main-report.rs", EntryKind::File, 1, None, 0),
        ],
    );
    fs.insert_dir(
        r"C:\proj\node_modules",
        vec![Entry::new("lib-report.js", EntryKind::File, 1, None, 0)],
    );
    fs.insert_dir(
        r"C:\proj\target",
        vec![Entry::new("build-report.o", EntryKind::File, 1, None, 0)],
    );
    fs.insert_dir(
        r"C:\photos",
        vec![Entry::new("target", EntryKind::Dir, 0, None, 0)],
    );
    fs.insert_dir(
        r"C:\photos\target",
        vec![Entry::new("trip-report.jpg", EntryKind::File, 1, None, 0)],
    );
    let svc = IndexService::start(
        Arc::clone(&fs) as Arc<dyn Fs>,
        IndexOptions {
            spelling: crate::Transliteration::new(
                Some(crate::SearchSpelling::Pinyin),
                false,
                false,
            ),
            skip_build_dirs: true,
            ..opts(None)
        },
        || {},
    );
    wait("index built", || ready(&svc));
    let mut hits = found(&svc, "report");
    hits.sort();
    assert_eq!(
        hits,
        [
            r"C:\photos\target\trip-report.jpg",
            r"C:\proj\main-report.rs"
        ]
    );
    assert_eq!(found(&svc, "node_modules"), [r"C:\proj\node_modules"]);

    fs.add_file(Path::new(r"C:\proj\target"), "new-report.o", 1);
    fs.add_file(Path::new(r"C:\proj"), "new-report.md", 1);
    fs.emit(
        Path::new(r"C:\"),
        &WatchEvent::Changed(vec![
            PathBuf::from(r"C:\proj\target\new-report.o"),
            PathBuf::from(r"C:\proj\new-report.md"),
        ]),
    );
    wait("new file in project", || {
        found(&svc, "new-report").len() == 1
    });
    assert_eq!(found(&svc, "new-report"), [r"C:\proj\new-report.md"]);
}

/// Excluded folders: findable themselves, contents not indexed (case-insensitive), watch events
/// inside ignored. Changing the exclusions invalidates the saved index.
#[test]
fn excluded_folders_are_not_indexed_and_invalidate_the_cache() {
    let (_, cache, _tmp) = temp_cache("excluded");
    let fs = FakeFs::new();
    fs.insert_dir(
        r"C:\",
        vec![
            Entry::new("Games", EntryKind::Dir, 0, None, 0),
            Entry::new("Work", EntryKind::Dir, 0, None, 0),
        ],
    );
    fs.insert_dir(
        r"C:\Games",
        vec![Entry::new("level-report.dat", EntryKind::File, 1, None, 0)],
    );
    fs.insert_dir(
        r"C:\Work",
        vec![Entry::new("q3-report.docx", EntryKind::File, 1, None, 0)],
    );
    let excluded = |list: &[&str]| IndexOptions {
        spelling: crate::Transliteration::new(Some(crate::SearchSpelling::Pinyin), false, false),
        excluded: list.iter().map(PathBuf::from).collect(),
        ..opts(Some(cache.clone()))
    };
    {
        let svc = IndexService::start(
            Arc::clone(&fs) as Arc<dyn Fs>,
            excluded(&[r"c:\games\"]),
            || {},
        );
        wait("index built", || ready(&svc));
        assert_eq!(found(&svc, "report"), [r"C:\Work\q3-report.docx"]);
        assert_eq!(found(&svc, "games"), [r"C:\Games"]);
        fs.add_file(Path::new(r"C:\Games"), "new-report.sav", 1);
        fs.add_file(Path::new(r"C:\Work"), "new-report.md", 1);
        fs.emit(
            Path::new(r"C:\"),
            &WatchEvent::Changed(vec![
                PathBuf::from(r"C:\Games\new-report.sav"),
                PathBuf::from(r"C:\Work\new-report.md"),
            ]),
        );
        wait("new file", || !found(&svc, "new-report").is_empty());
        assert_eq!(found(&svc, "new-report"), [r"C:\Work\new-report.md"]);
    }
    // Removing the exclusion invalidates the save; found after the rebuild.
    let svc = IndexService::start(fs, excluded(&[]), || {});
    wait("rebuild", || found(&svc, "level-report").len() == 1);
    drop(svc);
}

#[test]
fn exclusion_rules_compare_paths_loosely() {
    let rules = BuildRules {
        spelling: crate::Transliteration::new(Some(crate::SearchSpelling::Pinyin), false, false),
        skip_build_dirs: false,
        excluded: vec![PathBuf::from(r"D:\Media\"), PathBuf::from(r"E:\")],
        hide_excluded: false,
        max_items: None,
    };
    assert!(rules.is_inside_excluded(Path::new(r"d:\media\a.mp4")));
    assert!(!rules.is_inside_excluded(Path::new(r"D:\Media")));
    assert!(!rules.is_inside_excluded(Path::new(r"D:\Media2\a.mp4")));
    assert!(rules.is_inside_excluded(Path::new(r"E:\x")));
    assert_eq!(BuildRules::default().fingerprint(), 0);
    let same = BuildRules {
        spelling: crate::Transliteration::new(Some(crate::SearchSpelling::Pinyin), false, false),
        skip_build_dirs: true,
        excluded: vec![PathBuf::from(r"e:\"), PathBuf::from(r"d:\media")],
        hide_excluded: false,
        max_items: None,
    };
    assert_eq!(rules.fingerprint(), same.fingerprint());
    assert_ne!(rules.fingerprint(), 0);
}

/// Tight resources (`can_build` says no): no walk, status shows deferred; catches up once
/// allowed.
#[test]
fn defers_building_while_resources_are_tight() {
    let fs = FakeFs::new();
    fs.insert_dir(
        r"C:\a",
        vec![Entry::new("report.docx", EntryKind::File, 1, None, 0)],
    );
    let ok = Arc::new(AtomicBool::new(false));
    let gate = Arc::clone(&ok);
    let svc = IndexService::start(
        fs,
        IndexOptions {
            can_build: Arc::new(move || gate.load(Ordering::Relaxed)),
            ..opts(None)
        },
        || {},
    );
    wait("deferred", || svc.status().waiting);
    assert_eq!(svc.status().count, None, "no walk");
    ok.store(true, Ordering::Relaxed);
    wait("builds once resources allow", || {
        ready(&svc) && !svc.status().waiting
    });
    assert_eq!(found(&svc, "report"), [r"C:\a\report.docx"]);
}

#[test]
fn serves_the_cached_index_while_rebuilding() {
    let tmp_dir = tempfile::tempdir().unwrap();
    let dir = tmp_dir.path().to_path_buf();
    let cache = dir.join("index.bin");
    let fs = FakeFs::new();
    fs.insert_dir(
        r"C:\old",
        vec![Entry::new("old-report.txt", EntryKind::File, 1, None, 0)],
    );
    {
        let svc = IndexService::start(fs, opts(Some(cache.clone())), || {});
        wait("first build", || ready(&svc));
    }
    assert!(cache.exists());

    // Second start: disk changed and the walk hangs, so the saved index answers with old data.
    let fs = FakeFs::new();
    fs.insert_dir(
        r"C:\new",
        vec![Entry::new("new-report.txt", EntryKind::File, 1, None, 0)],
    );
    fs.hang(r"C:\");
    let svc = IndexService::start(Arc::clone(&fs) as Arc<dyn Fs>, opts(Some(cache)), || {});
    wait("cache loaded", || svc.status().count.is_some());
    assert!(svc.status().scanning.is_some(), "rebuilding meanwhile");
    assert_eq!(found(&svc, "report"), [r"C:\old\old-report.txt"]);

    // Rebuild done: swapped for the new one.
    fs.release_all();
    wait("rebuild done", || ready(&svc));
    assert_eq!(found(&svc, "report"), [r"C:\new\new-report.txt"]);
    drop(svc);
}

/// A rebuild asked for while one runs isn't dropped: it follows the running one (a journal gap
/// during a merge used to leave the drive with no change source until restart).
#[test]
fn a_rebuild_asked_for_during_one_follows_it() {
    let fs = FakeFs::new();
    fs.insert_dir(
        r"C:\a",
        vec![Entry::new("report.docx", EntryKind::File, 1, None, 0)],
    );
    let svc = IndexService::start(Arc::clone(&fs) as Arc<dyn Fs>, opts(None), || {});
    wait("first build", || ready(&svc));
    let before = svc.rebuilds();
    fs.set_delay(r"C:\a", Duration::from_millis(200));
    svc.rebuild();
    wait("rebuilding", || svc.status().scanning.is_some());
    svc.rebuild();
    wait("both rebuilds ran", || svc.rebuilds() == before + 2);
    wait("done", || ready(&svc));
}

/// #1242: a rebuild that reaches its memory budget is let go: the index it was to replace keeps
/// serving, and it is tried again later.
#[test]
fn a_rebuild_past_its_memory_budget_keeps_the_index() {
    let me = Path::new(r"C:\Users\me");
    let fs = FakeFs::new();
    fs.insert_dir(
        me,
        (0..50_000)
            .map(|i| Entry::new(format!("f{i}.txt").as_str(), EntryKind::File, 1, None, 0))
            .collect(),
    );
    let svc = IndexService::start(Arc::clone(&fs) as Arc<dyn Fs>, opts(None), || {});
    wait("first build", || ready(&svc));
    let items = svc.shared.index.read().as_ref().map(|i| i.len());
    fs.add_file(me, "new.txt", 1);
    // SAFETY: nextest runs each test in a process of its own, and this one reads the variable
    // only on the rebuild it starts next.
    unsafe { std::env::set_var("IRIS_INDEX_BUDGET_MB", "1") };
    svc.rebuild();
    wait("let go and scheduled again", || {
        !svc.shared.building.load(Ordering::Acquire) && svc.shared.scheduled.lock().is_some()
    });
    // SAFETY: as above.
    unsafe { std::env::remove_var("IRIS_INDEX_BUDGET_MB") };
    assert_eq!(svc.last_rebuild(), Some(Rebuild::Requested));
    assert_eq!(
        svc.shared.index.read().as_ref().map(|i| i.len()),
        items,
        "the index it was to replace serves on"
    );
    assert_eq!(found(&svc, "f49999.txt"), [r"C:\Users\me\f49999.txt"]);
}

/// Every rebuild carries its reason (it goes into the log line): first build, too many
/// changes at once, asked for, settings changed. Too many changes since the build no longer
/// rebuild: they are folded into the index without walking.
#[test]
fn rebuilds_say_why() {
    let (_, cache, _tmp) = temp_cache("reasons");
    let me = Path::new(r"C:\Users\me");
    let fs = FakeFs::new();
    fs.insert_dir(
        me,
        vec![Entry::new("report.docx", EntryKind::File, 1, None, 0)],
    );
    {
        let svc = IndexService::start(
            Arc::clone(&fs) as Arc<dyn Fs>,
            opts(Some(cache.clone())),
            || {},
        );
        wait("first build", || ready(&svc));
        assert_eq!(svc.last_rebuild(), Some(Rebuild::NoIndex));

        // Changes trickle in until the overlay holds more than OVERLAY_MAX records: merged,
        // not walked again.
        let walked = fs.read_dir_calls();
        for i in 0..=OVERLAY_MAX {
            let name = format!("note-{i}.txt");
            fs.add_file(me, &name, 1);
            fs.emit(
                Path::new(r"C:\"),
                &WatchEvent::Changed(vec![me.join(&name)]),
            );
            wait("change recorded", || {
                svc.merges() > 0 || found(&svc, &format!("note-{i}.txt")).len() == 1
            });
        }
        wait("merged", || svc.merges() == 1 && ready(&svc));
        assert_eq!(fs.read_dir_calls(), walked, "no rewalk");
        assert_eq!(svc.last_rebuild(), Some(Rebuild::NoIndex));
        assert_eq!(svc.shared.overlay.lock().len(), 0);
        assert_eq!(found(&svc, "note-20.txt"), [r"C:\Users\me\note-20.txt"]);

        // More than OVERLAY_MAX at once: rebuilt.
        let burst: Vec<PathBuf> = (0..=OVERLAY_MAX)
            .map(|i| {
                let name = format!("burst-{i}.txt");
                fs.add_file(me, &name, 1);
                me.join(name)
            })
            .collect();
        fs.emit(Path::new(r"C:\"), &WatchEvent::Changed(burst));
        wait("burst rebuild", || {
            svc.last_rebuild() == Some(Rebuild::TooManyChanges(OVERLAY_MAX + 1))
        });
        wait("rebuilt", || {
            ready(&svc) && found(&svc, "burst-3.txt").contains(&r"C:\Users\me\burst-3.txt".into())
        });
        svc.rebuild();
        wait("asked", || svc.last_rebuild() == Some(Rebuild::Requested));
        wait("rebuilt", || ready(&svc));
    }
    // Saved with build folders indexed; now they are skipped: the save doesn't fit.
    let svc = IndexService::start(
        Arc::clone(&fs) as Arc<dyn Fs>,
        IndexOptions {
            spelling: crate::Transliteration::new(
                Some(crate::SearchSpelling::Pinyin),
                false,
                false,
            ),
            skip_build_dirs: true,
            ..opts(Some(cache))
        },
        || {},
    );
    wait("settings rebuild", || ready(&svc));
    assert_eq!(svc.last_rebuild(), Some(Rebuild::SettingsChanged));
    drop(svc);
    assert_eq!(
        Rebuild::OverlayFull(100_001).to_string(),
        "100001 changes since the last build"
    );
    assert_eq!(Rebuild::JournalGap.to_string(), "journal gap");
}

#[test]
fn index_rotation_bounds_unchanged_leaf_reads_and_detects_stale_timestamps() {
    let fs = FakeFs::new();
    let stamp = Some(std::time::UNIX_EPOCH + Duration::from_secs(1000));
    let root = Path::new(r"C:\");
    fs.insert_dir(
        root,
        ('a'..='p')
            .map(|i| Entry::new(format!("leaf{i}"), EntryKind::Dir, 0, stamp, 0))
            .collect(),
    );
    for i in 'a'..='p' {
        fs.insert_many(root.join(format!("leaf{i}")), 100);
    }
    let mut options = opts(None);
    options.update.realtime = false;
    options.update.schedule = ScanSchedule::Interval(Duration::from_hours(24));
    options.incremental = true;
    options.refresh_after = None;
    let svc = IndexService::start_paced(
        Arc::clone(&fs) as Arc<dyn Fs>,
        options,
        None,
        Some(Arc::new(NoDelay)),
        || {},
    );
    wait("initial", || ready(&svc));
    for i in 'a'..='p' {
        fs.add_file(&root.join(format!("leaf{i}")), "check-rotation", 1);
    }
    for pass in 1..=4 {
        let mut dirs: Vec<_> = ('a'..='p')
            .map(|i| Entry::new(format!("leaf{i}"), EntryKind::Dir, 0, stamp, 0))
            .collect();
        dirs.rotate_left(pass);
        for dir in dirs {
            fs.add_entry(root, dir);
        }
        let before = fs.read_dir_calls();
        svc.shared.request_build(Rebuild::Planned);
        wait("scheduled rotation", || ready(&svc));
        assert_eq!(
            fs.read_dir_calls() - before,
            5,
            "root plus four sampled leaves"
        );
        assert_eq!(
            svc.search("check-rotation", Clock::default(), 32, false)
                .len(),
            pass * 4
        );
    }
    let before = fs.read_dir_calls();
    svc.rebuild();
    wait("explicit full", || ready(&svc));
    assert_eq!(fs.read_dir_calls() - before, 17);
}

#[test]
fn index_cloud_names_include_data_placeholders_but_skip_recall_on_open_and_links() {
    let fs = FakeFs::new();
    let root = Path::new(r"C:\");
    fs.insert_dir(
        root,
        vec![
            Entry::new("cloud", EntryKind::Dir, 0, None, 0x0040_0410),
            Entry::new("recall", EntryKind::Dir, 0, None, 0x0044_0410),
            Entry::new("offline", EntryKind::Dir, 0, None, 0x1010),
            Entry::new(
                "link",
                EntryKind::Link { is_dir: true },
                0,
                None,
                0x0040_0410,
            ),
            Entry::new("denied", EntryKind::Dir, 0, None, 0x0040_0410),
        ],
    );
    for name in ["cloud", "recall", "offline", "link", "denied"] {
        fs.insert_dir(
            root.join(name),
            vec![Entry::new(
                "weekly.txt",
                EntryKind::File,
                42,
                None,
                0x0040_0400,
            )],
        );
    }
    fs.fail_listing(&root.join("denied"), Some(5));
    let svc = IndexService::start(Arc::clone(&fs) as Arc<dyn Fs>, opts(None), || {});
    wait("cloud metadata", || ready(&svc));
    assert_eq!(found(&svc, "weekly"), [r"C:\cloud\weekly.txt"]);
    assert_ne!(
        svc.search("weekly", Clock::default(), 1, false)[0].attributes() & 0x0040_0000,
        0
    );
    assert_eq!(fs.read_dir_calls(), 3);
    assert!(!svc.covers_folder(&root.join("denied"), &AtomicBool::new(false)));
    assert_eq!(svc.unavailable_folders(), 1);
}
