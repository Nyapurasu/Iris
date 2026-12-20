//! Tests of what the service answers about a folder: its items and sizes.

use super::*;
use crate::fs::WatchEvent;

#[test]
fn automatic_size_matches_full_pass_during_churn_and_case_renames() {
    let (_, cache, _temp) = temp_cache("delta-churn");
    let fs = FakeFs::new();
    let root = Path::new(r"C:\work");
    let hot = root.join("group").join("hot");
    let file = |n: &str, size| Entry::new(n, EntryKind::File, size, None, 0);
    fs.insert_dir(&hot, (0..512).map(|i| file(&format!("f{i}"), i)).collect());
    let journal = FakeJournal::new(15);
    let svc = IndexService::start(
        Arc::clone(&fs) as Arc<dyn Fs>,
        journal_opts(&cache, &journal),
        || {},
    );
    wait("live", || ready(&svc) && svc.status().live);
    let cancel = AtomicBool::new(false);
    let check = || {
        let full = svc.folder_size_plans(root, &cancel, &|_| true).unwrap();
        let rows = svc
            .automatic_folder_size_plans(root, &cancel, &["group"], &[])
            .unwrap();
        assert_eq!(rows[0].size, full[0].size);
        assert!(rows[0].walk.is_empty());
    };
    check();
    let seen = |n| Some(crate::index::Seen::of(&file("x", n)));
    for i in 0..120 {
        let n = i * 71 % 600;
        let path = hot.join(format!("f{n}"));
        svc.shared.overlay.lock().record(path.clone(), seen(i + 1));
        if i % 3 == 0 {
            svc.shared.overlay.lock().record(path.clone(), None);
        }
        if i % 7 == 0 {
            svc.shared.overlay.lock().record(path, seen(n * 2));
        }
        if i % 5 == 0 {
            check();
        }
    }
    check();
    let saved = svc.shared.overlay.snapshot();
    svc.shared.overlay.lock().record(hot.join("f5"), None);
    svc.shared.overlay.lock().record(hot.join("F5"), seen(44));
    check();
    assert!(!saved.is_removed(&hot.join("f5")));
    svc.shared.overlay.lock().record(hot.join("F5"), seen(77));
    check();
    svc.shared.pending.lock().push((root.to_owned(), false));
    let rows = svc
        .automatic_folder_size_plans(root, &cancel, &["group"], &[])
        .unwrap();
    assert!(rows[0].pending && rows[0].walk.is_empty());
    svc.shared.pending.lock().clear();
}

#[test]
#[ignore = "manual benchmark, checks each result against the full index pass"]
#[expect(clippy::print_stdout, reason = "manual benchmark")]
fn hot_folder_delta_speed() {
    let (_, cache, _temp) = temp_cache("hot-dir");
    let fs = FakeFs::new();
    let root = Path::new(r"C:\work");
    let dir = root.join("hot");
    let file = |n: &str, size| Entry::new(n, EntryKind::File, size, None, 0);
    fs.insert_dir(
        &dir,
        (0..50_000).map(|i| file(&format!("f{i}"), 1)).collect(),
    );
    let journal = FakeJournal::new(8);
    let svc = IndexService::start(
        Arc::clone(&fs) as Arc<dyn Fs>,
        journal_opts(&cache, &journal),
        || {},
    );
    wait("live", || ready(&svc) && svc.status().live);
    let cancel = AtomicBool::new(false);
    let calls = fs.read_dir_calls();
    let auto = || {
        svc.automatic_folder_size_plans(root, &cancel, &["hot"], &[])
            .unwrap()[0]
            .size
    };
    assert_eq!(auto().bytes, 50_000);
    let mut delta = Vec::new();
    let mut full = Vec::new();
    for n in 0..51 {
        let start = Instant::now();
        svc.shared.overlay.lock().record(
            dir.join(format!("f{}", n * 991)),
            Some(crate::index::Seen::of(&file("x", n + 2))),
        );
        let value = auto();
        delta.push(start.elapsed());
        let start = Instant::now();
        let other = svc.folder_size_plans(root, &cancel, &|_| true).unwrap()[0].size;
        full.push(start.elapsed());
        assert_eq!(value, other);
        assert_eq!(value.bytes, 50_000 + (n + 1) * (n + 2) / 2);
    }
    let initial = delta[0];
    delta.sort();
    full.sort();
    assert_eq!(fs.read_dir_calls(), calls);
    println!(
        "50k files: first change {initial:?}, delta median {:?}, regular index pass median {:?}",
        delta[25], full[25]
    );
}

#[test]
fn automatic_sizes_ignore_exclusion_bursts_and_preserve_manual_counts() {
    let (_, cache, _temp) = temp_cache("exclude-burst");
    let fs = FakeFs::new();
    let root = Path::new(r"C:\projects");
    let game = root.join("game");
    let excluded = game.join("Cache");
    let make = |name: &str, size| Entry::new(name, EntryKind::File, size, None, 0);
    fs.insert_dir(&game, vec![make("keep", 60)]);
    fs.insert_dir(&excluded, vec![make("big", 100)]);
    fs.insert_dir(game.join("Cache2"), vec![make("more", 5)]);
    fs.insert_dir(root.join("other"), vec![make("clean", 15)]);
    let journal = FakeJournal::new(22);
    let mut opts = journal_opts(&cache, &journal);
    opts.hide_excluded = true;
    opts.excluded.push(excluded.clone());
    let svc = IndexService::start(Arc::clone(&fs) as Arc<dyn Fs>, opts, || {});
    wait("live", || ready(&svc) && svc.status().live);
    let cancel = AtomicBool::new(false);
    let reads = fs.read_dir_calls();
    let rows = || {
        svc.automatic_folder_size_plans(root, &cancel, &["game", "other"], &[])
            .unwrap()
    };
    let check = || {
        let plans = rows();
        assert_eq!(plans.len(), 2);
        assert!(plans.iter().all(|p| p.walk.is_empty() && !p.pending));
        let a = plans.iter().find(|p| p.name == "game").unwrap();
        assert_eq!((a.size.bytes, a.size.partial), (65, true));
        let b = plans.iter().find(|p| p.name == "other").unwrap();
        assert_eq!((b.size.bytes, b.size.partial), (15, false));
    };
    check();
    svc.observe_sizes(|_| panic!("excluded writes must not invalidate parent sizes"));
    let before = svc.shared.overlay.lock().seq();
    svc.shared.enqueue(
        (0..10_000).map(|i| (excluded.join(format!("{i}.tmp")), false)),
        true,
    );
    assert_eq!(svc.shared.overlay.lock().seq(), before);
    assert_eq!(svc.shared.skipped.lock().seq, 0);
    check();
    assert_eq!(fs.read_dir_calls(), reads);
    assert!(
        svc.automatic_folder_size_plans(&game, &cancel, &["cache"], &[])
            .unwrap()
            .is_empty()
    );
    assert!(
        svc.usage_below(&game, 0, None, &cancel, &mut |_| {})
            .is_none()
    );
    assert_eq!(
        crate::dirsize::dir_size(&*fs, &game, &cancel)
            .unwrap()
            .bytes,
        165
    );
}

#[test]
fn automatic_sizes_follow_batches_without_walking_and_reset_on_structural_changes() {
    let (_, cache, _temp) = temp_cache("rolling-folders");
    let fs = FakeFs::new();
    let root = Path::new(r"C:\work");
    let parent = root.join("parent");
    let left = parent.join("left");
    let right = parent.join("right");
    let file = |n: &str, size| Entry::new(n, EntryKind::File, size, None, 0);
    fs.insert_dir(&left, vec![file("base", 10), file("move", 4)]);
    fs.insert_dir(&right, vec![file("other", 11)]);
    let journal = FakeJournal::new(23);
    let svc = IndexService::start(
        Arc::clone(&fs) as Arc<dyn Fs>,
        journal_opts(&cache, &journal),
        || {},
    );
    wait("live", || ready(&svc) && svc.status().live);
    let cancel = AtomicBool::new(false);
    let reads = fs.read_dir_calls();
    let size = |dir: &Path, name: &str| {
        let rows = svc
            .automatic_folder_size_plans(dir, &cancel, &[name], &[])
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert!(!rows[0].size.partial && rows[0].walk.is_empty());
        (rows[0].size.bytes, rows[0].size.files)
    };
    assert_eq!(size(root, "parent"), (25, 3));
    assert_eq!(size(&parent, "left"), (14, 2));
    assert_eq!(size(&parent, "right"), (11, 1));
    let change = |path: PathBuf, n| {
        svc.shared
            .overlay
            .lock()
            .record(path, Some(crate::index::Seen::of(&file("item", n))));
    };
    change(left.join("base"), 500);
    change(left.join("base"), 40);
    change(left.join("added"), 9);
    svc.shared.overlay.lock().record(left.join("move"), None);
    change(right.join("move"), 4);
    let (index, overlay) = svc.shared.read_snapshot();
    let index = index.unwrap();
    let rows = overlay.rolling_sizes(&index, &[], &cancel).unwrap();
    assert_eq!(
        rows.get(&parent).unwrap().bytes,
        64,
        "updated without a new tree pass"
    );
    drop(rows);
    drop(overlay);
    assert_eq!(size(root, "parent"), (64, 4));
    assert_eq!(size(&parent, "left"), (49, 2));
    assert_eq!(size(&parent, "right"), (15, 2));
    change(left.join("base"), 0);
    svc.shared.overlay.lock().record(left.join("added"), None);
    assert_eq!(size(root, "parent"), (15, 3));
    assert_eq!(size(&parent, "left"), (0, 1));
    let omitted = svc
        .automatic_folder_size_plans(root, &cancel, &["parent"], std::slice::from_ref(&right))
        .unwrap();
    assert_eq!((omitted[0].size.bytes, omitted[0].size.partial), (0, true));
    assert_eq!(size(root, "parent"), (15, 3));
    svc.shared.overlay.lock().record(right, None);
    assert_eq!(size(root, "parent"), (0, 1));
    assert_eq!(fs.read_dir_calls(), reads);
    svc.shared.pending.lock().push((left.join("base"), false));
    assert!(
        svc.automatic_folder_size_plans(root, &cancel, &["parent"], &[])
            .unwrap()[0]
            .pending
    );
    svc.shared.pending.lock().clear();
}

#[test]
#[ignore = "manual performance benchmark"]
#[expect(clippy::print_stdout, reason = "manual benchmark")]
fn unrelated_overlay_size_speed() {
    let (_, cache, _temp) = temp_cache("overlay-size-cost");
    let fs = FakeFs::new();
    let base = Path::new(r"C:\Users\me");
    let one = Entry::new("a", EntryKind::File, 10, None, 0);
    fs.insert_dir(base.join("tiny"), vec![one.clone()]);
    let journal = FakeJournal::new(37);
    let svc = IndexService::start(
        Arc::clone(&fs) as Arc<dyn Fs>,
        journal_opts(&cache, &journal),
        || {},
    );
    wait("live", || ready(&svc) && svc.status().live);
    let cancel = AtomicBool::new(false);
    let mut start = 0;
    for n in [0, 10_000, 50_000, 100_000] {
        {
            let mut overlay = svc.shared.overlay.lock();
            for i in start..n {
                overlay.record(
                    PathBuf::from(format!(r"C:\elsewhere\unrelated\{i}.txt")),
                    Some(crate::index::Seen::of(&one)),
                );
            }
            drop(overlay);
        }
        start = n;
        let mut samples = vec![];
        for _ in 0..11 {
            let t = std::time::Instant::now();
            let plans = svc
                .folder_size_plans(base, &cancel, &|name| name == "tiny")
                .unwrap();
            samples.push(t.elapsed());
            assert_eq!(plans[0].size.bytes, 10);
        }
        samples.sort();
        println!(
            "UNRELATED {n} entries single folder median={:?}",
            samples[5]
        );
    }
}

#[test]
fn an_unlisted_cloud_folder_is_not_empty() {
    use crate::journal::{LISTED_ROOT, Listed};
    let (_, cache, _temp) = temp_cache("cloud-size");
    let fs = FakeFs::new();
    let folder = Entry::new("online", EntryKind::Dir, 0, None, 0x40_0410);
    fs.insert_dir(r"C:\", vec![folder.clone()]);
    fs.insert_dir(
        r"C:\online",
        vec![Entry::new(
            "data.txt",
            EntryKind::File,
            707,
            None,
            0x40_0400,
        )],
    );
    let journal = FakeJournal::new(12);
    assert!(!crate::index::descends_into(&folder));
    journal.set_listing(
        r"C:\",
        vec![Listed {
            parent: LISTED_ROOT,
            name: "online".into(),
            attributes: folder.attributes,
            size: 0,
            mtime: 0,
            link: false,
        }],
    );
    let svc = IndexService::start(
        Arc::clone(&fs) as Arc<dyn Fs>,
        journal_opts(&cache, &journal),
        || {},
    );
    wait("live", || ready(&svc) && svc.status().live);
    let cancel = AtomicBool::new(false);
    let sizes = svc.child_dir_sizes(Path::new(r"C:\"), &cancel).unwrap();
    let disk = crate::dirsize::dir_size(&*fs, Path::new(r"C:\online"), &cancel).unwrap();
    assert_eq!(sizes[0].1, disk);
    assert_eq!(disk.bytes, 707);
}

#[test]
fn moved_tree_preserves_skipped_size_work() {
    let (_, cache, _temp) = temp_cache("moved-skipped");
    let fs = FakeFs::new();
    let me = Path::new(r"C:\Users\me");
    fs.insert_dir(me, vec![]);
    let journal = FakeJournal::new(7);
    let mut opts = journal_opts(&cache, &journal);
    opts.skip_build_dirs = true;
    let svc = IndexService::start(Arc::clone(&fs) as Arc<dyn Fs>, opts, || {});
    wait("live", || ready(&svc) && svc.status().live);
    let moved = me.join("moved");
    let entry = |n: &str, b| Entry::new(n, EntryKind::File, b, None, 0);
    fs.insert_dir(&moved, vec![entry("app.txt", 10)]);
    fs.insert_dir(moved.join("node_modules"), vec![entry("dep.txt", 900)]);
    let (tx, rx) = std::sync::mpsc::channel();
    svc.observe_sizes(move |p| tx.send(p.to_owned()).is_ok());
    journal.push(&moved, true);
    let _ = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let cancel = AtomicBool::new(false);
    let plan = svc.folder_size_plans(me, &cancel, &|_| true).unwrap();
    assert_eq!(plan[0].walk, [moved.join("node_modules")]);
    let count = svc.child_dir_sizes(me, &cancel).unwrap();
    assert_eq!(count[0].1.bytes, 910);
    assert!(!count[0].1.partial);
}

fn items(svc: &IndexService) -> Option<usize> {
    let mut count = 0;
    svc.items_under(
        Path::new(r"\\nas\s"),
        false,
        &AtomicBool::new(false),
        &mut |_, _| {
            count += 1;
            std::ops::ControlFlow::Continue(())
        },
    )
    .map(|_| count)
}

/// A search may take a folder's items from the index only while the index is known to be
/// current: walked in this run with the watcher working. Not once the watcher lost events
/// (until a rewalk after watching again), and not for a saved index loaded at startup
/// before the rewalk that catches up on changes made meanwhile.
#[test]
fn items_come_from_the_index_only_while_it_is_current() {
    let (_, cache, _tmp) = temp_cache("current");
    let fs = share_fs();
    let svc = IndexService::start(
        Arc::clone(&fs) as Arc<dyn Fs>,
        share_opts(Some(cache.clone())),
        || {},
    );
    wait("built", || ready(&svc));
    assert_eq!(items(&svc), Some(2));
    fs.emit(Path::new(r"\\nas\s"), &WatchEvent::Rescan);
    assert_eq!(items(&svc), None, "the watcher lost events");
    wait("rewalked", || svc.rebuilds() == 2 && ready(&svc));
    assert_eq!(items(&svc), Some(2), "watched again and walked");
    drop(svc);

    // Started again with the saved index: not current until the catch-up rewalk ends.
    fs.hang(r"\\nas\s");
    let svc = IndexService::start(
        Arc::clone(&fs) as Arc<dyn Fs>,
        share_opts(Some(cache)),
        || {},
    );
    wait("loaded", || svc.status().count.is_some());
    assert!(svc.status().scanning.is_some(), "catching up");
    assert_eq!(items(&svc), None);
    fs.release_all();
    wait("caught up", || ready(&svc));
    assert_eq!(items(&svc), Some(2));
    assert_eq!(svc.last_rebuild(), Some(Rebuild::Resumed));
    drop(svc);
}

/// An index cut off at the item limit never stands in for a walk: folders it didn't get to
/// would look empty.
#[test]
fn a_truncated_index_is_not_used_for_items() {
    let svc = IndexService::start(
        share_fs() as Arc<dyn Fs>,
        IndexOptions {
            max_items: Some(2),
            ..share_opts(None)
        },
        || {},
    );
    wait("built", || ready(&svc));
    assert_eq!(items(&svc), None);
}

/// Below a local drive the index stands in for a search's walk too (#563): the search lists
/// only the folders the index doesn't enter and finds what a walk finds. Once the index
/// isn't known to be current, the search walks, and still finds it all.
#[test]
fn a_search_below_a_local_drive_takes_the_index() {
    use crate::index::ItemSink;
    use crate::search::{SearchResults, SearchService, TreeSource};
    let fs = FakeFs::new();
    let dir = |name: &str| Entry::new(name, EntryKind::Dir, 0, None, 0);
    let file = |name: &str| Entry::new(name, EntryKind::File, 1, None, 0);
    fs.insert_dir(r"C:\", vec![dir("work")]);
    fs.insert_dir(
        r"C:\work",
        vec![dir("docs"), dir("node_modules"), file("plan.txt")],
    );
    fs.insert_dir(r"C:\work\docs", vec![file("plan-b.txt")]);
    fs.insert_dir(r"C:\work\node_modules", vec![file("plan-lib.js")]);
    let svc = Arc::new(IndexService::start(
        Arc::clone(&fs) as Arc<dyn Fs>,
        IndexOptions {
            spelling: crate::Transliteration::new(
                Some(crate::SearchSpelling::Pinyin),
                false,
                false,
            ),
            roots: vec![PathBuf::from(r"C:\")],
            skip_build_dirs: true,
            ..share_opts(None)
        },
        || {},
    ));
    wait("built", || ready(&svc));
    let source: TreeSource = {
        let svc = Arc::clone(&svc);
        Arc::new(
            move |dir: &Path, show_hidden: bool, cancel: &AtomicBool, found: &mut ItemSink<'_>| {
                svc.items_under(dir, show_hidden, cancel, found)
            },
        )
    };
    let (tx, rx) = flume::unbounded::<SearchResults>();
    let search = SearchService::with_index(
        Arc::clone(&fs) as Arc<dyn Fs>,
        Arc::new(move |r| {
            let _ = tx.send(r);
        }),
        Some(source),
    );
    let find = |what: &str| {
        let g = search.start(PathBuf::from(r"C:\work"), false, what, Clock::default());
        let r = loop {
            let r = rx.recv_timeout(Duration::from_secs(5)).expect("no result");
            if r.generation == g && !r.searching {
                break r;
            }
        };
        let mut found: Vec<String> = r.hits.iter().map(|h| h.rel.to_string()).collect();
        found.sort();
        found
    };
    let all = [r"docs\plan-b.txt", r"node_modules\plan-lib.js", "plan.txt"];
    let listed = fs.read_dir_calls();
    assert_eq!(find("plan"), all);
    assert_eq!(
        fs.read_dir_calls() - listed,
        1,
        "only node_modules is listed"
    );

    fs.emit(Path::new(r"C:\"), &WatchEvent::Rescan);
    assert_eq!(find("plan"), all, "walked");
}

#[test]
fn folder_sizes_come_from_the_index_only_when_journaled_and_live() {
    let (_, cache, _tmp) = temp_cache("sizes");
    let me = Path::new(r"C:\Users\me");
    let fs = FakeFs::new();
    fs.insert_dir(
        me.join("docs"),
        vec![Entry::new("a.txt", EntryKind::File, 10, None, 0)],
    );
    let cancel = AtomicBool::new(false);
    let sizes = |svc: &IndexService| {
        svc.child_dir_sizes(me, &cancel)
            .map(|v| v.into_iter().map(|(n, s)| (n, s.bytes)).collect::<Vec<_>>())
    };
    {
        // Watching only: changes made while closed may be missing, so walk instead.
        let svc = IndexService::start(Arc::clone(&fs) as Arc<dyn Fs>, opts(None), || {});
        wait("built", || ready(&svc));
        assert_eq!(sizes(&svc), None);
    }
    let journal = FakeJournal::new(3);
    let svc = IndexService::start(
        Arc::clone(&fs) as Arc<dyn Fs>,
        journal_opts(&cache, &journal),
        || {},
    );
    wait("journal caught up", || ready(&svc) && svc.status().live);
    assert_eq!(sizes(&svc), Some(vec![("docs".to_string(), 10)]));
    let (tx, rx) = std::sync::mpsc::channel();
    svc.observe_sizes(move |path| tx.send(path.to_owned()).is_ok());
    // A live change shows up without a walk.
    fs.add_file(&me.join("docs"), "b.txt", 5);
    journal.push(me.join("docs").join("b.txt"), false);
    let calls = fs.read_dir_calls();
    wait("live change", || {
        sizes(&svc) == Some(vec![("docs".to_string(), 15)])
    });
    assert_eq!(fs.read_dir_calls(), calls, "answered from the index");
    assert_eq!(
        rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap(),
        me.join("docs")
    );
    svc.shared.lost_batches.store(1, Ordering::Release);
    assert!(
        sizes(&svc).is_none(),
        "an incomplete journal must not supply sizes"
    );
    svc.shared.lost_batches.store(0, Ordering::Release);
    wait("drained", || !svc.shared.draining.load(Ordering::Acquire));
    svc.shared
        .pending
        .lock()
        .push((me.join(r"Other\pending.txt"), false));
    assert!(sizes(&svc).is_none());
    let rows = || svc.folder_size_plans(me, &cancel, &|_| true).unwrap();
    assert_eq!(
        rows().len(),
        1,
        "unrelated pending writes do not force a scan"
    );
    svc.shared
        .pending
        .lock()
        .push((me.join(r"DOCS\pending.txt"), false));
    assert!(
        rows().is_empty(),
        "a pending change bypasses its own cached row"
    );
    svc.shared.pending.lock().clear();
    *svc.shared.applying.lock() = Arc::new(vec![(me.join(r"Other\writing.txt"), false)]);
    assert_eq!(rows().len(), 1);
    assert!(sizes(&svc).is_none());
    *svc.shared.applying.lock() = Arc::new(vec![(me.join(r"DOCS\writing.txt"), false)]);
    assert!(rows().is_empty());
    *svc.shared.applying.lock() = Arc::default();
    assert_eq!(rows()[0].size.bytes, 15);
    fs.fail(me.join("docs"), std::io::ErrorKind::PermissionDenied);
    journal.push(me.join("docs"), true);
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(5)).unwrap(),
        me.join("docs")
    );
    assert_eq!(rows()[0].walk, [me.join("docs")]);
    assert!(svc.child_dir_sizes(me, &cancel).unwrap()[0].1.partial);
    drop(svc);
}

/// The service lists other people's profile folders without contents, so an index built from
/// its listing has nothing in them: a count of the profiles folder walks them (`Default` can
/// be read, Bob's can't: "at least"), one inside them is walked instead. An index built by a
/// walk has what could be read already and counts it once.
#[test]
fn hidden_profiles_count_from_the_index() {
    use crate::dirsize::Profiles;
    use crate::journal::{LISTED_ROOT, Listed};
    let (dir, cache, _tmp) = temp_cache("profiles");
    let fs = FakeFs::new();
    let file = |name: &str, size| Entry::new(name, EntryKind::File, size, None, 0);
    let folder = |name: &str| Entry::new(name, EntryKind::Dir, 0, None, 0x10);
    fs.insert_dir(
        r"C:\Users",
        vec![folder("me"), folder("Default"), folder("Bob")],
    );
    fs.insert_dir(r"C:\Users\me", vec![file("mine.txt", 10)]);
    // Bob's folder can't be listed (not in the fake).
    fs.insert_dir(r"C:\Users\Default", vec![file("NTUSER.DAT", 300)]);
    let profiles = Profiles {
        dir: PathBuf::from(r"C:\Users"),
        mine: Some(PathBuf::from(r"C:\Users\me")),
    };
    let cancel = AtomicBool::new(false);
    let item = |parent, name: &str, dir: bool, size| Listed {
        parent,
        name: name.into(),
        attributes: if dir { 0x10 } else { 0x20 },
        size,
        mtime: 0,
        link: false,
    };
    for listed in [true, false] {
        let _ = std::fs::remove_dir_all(&dir);
        let journal = FakeJournal::new(3);
        if listed {
            journal.set_profiles(profiles.clone());
            journal.set_listing(
                r"C:\",
                vec![
                    item(LISTED_ROOT, "Users", true, 0),
                    item(0, "me", true, 0),
                    item(0, "Default", true, 0),
                    item(0, "Bob", true, 0),
                    item(1, "mine.txt", false, 10),
                ],
            );
        }
        let svc = IndexService::start(
            Arc::clone(&fs) as Arc<dyn Fs>,
            journal_opts(&cache, &journal),
            || {},
        );
        wait("journal caught up", || ready(&svc) && svc.status().live);
        let users = svc
            .usage_below(
                Path::new(r"C:\users"),
                0,
                Some(&profiles),
                &cancel,
                &mut |_| {},
            )
            .expect("from the index");
        assert_eq!(users.usage.bytes, 310, "listed: {listed}");
        if listed {
            assert!(users.usage.partial, "Bob's can't be read");
            let root = Path::new(r"C:\");
            let rows = svc.child_dir_sizes(root, &cancel).unwrap();
            assert_eq!((rows[0].1.bytes, rows[0].1.partial), (310, true));
            let plans = svc.folder_size_plans(root, &cancel, &|_| true).unwrap();
            assert_eq!(plans[0].walk.len(), 2);
            fs.insert_dir(r"C:\Users\Bob", vec![]);
            assert!(
                !svc.usage_below(root, 0, None, &cancel, &mut |_| {})
                    .unwrap()
                    .usage
                    .partial
            );
            fs.fail(&profiles.dir, std::io::ErrorKind::PermissionDenied);
            let denied = svc
                .usage_below(root, 0, Some(&profiles), &cancel, &mut |_| {})
                .unwrap();
            assert!(denied.usage.partial);
            fs.stop_failing(&profiles.dir);
        }
        let mine = svc
            .usage_below(
                Path::new(r"C:\Users\me"),
                0,
                Some(&profiles),
                &cancel,
                &mut |_| {},
            )
            .expect("from the index");
        assert_eq!((mine.usage.bytes, mine.usage.partial), (10, false));
        let inside = svc.usage_below(
            Path::new(r"C:\Users\Default"),
            0,
            Some(&profiles),
            &cancel,
            &mut |_| {},
        );
        assert_eq!(inside, None, "walked instead");
        drop(svc);
    }
}

/// Build folders the index skips are walked together after its part: the totals are those of
/// a full walk, the running totals grow while that goes on (starting from the index's part),
/// a count with nothing skipped doesn't report, and cancelling gives up.
#[test]
fn usage_below_walks_skipped_folders_together_and_reports() {
    let (_, cache, _tmp) = temp_cache("unindexed");
    let fs = FakeFs::new();
    let file = |name: &str, size| Entry::new(name, EntryKind::File, size, None, 0);
    let folder = |name: &str| Entry::new(name, EntryKind::Dir, 0, None, 0x10);
    fs.insert_dir(r"C:\", vec![folder("proj"), folder("docs")]);
    fs.insert_dir(
        r"C:\proj",
        vec![
            file("main.rs", 10),
            file("Cargo.toml", 1),
            folder("target"),
            folder("sub"),
        ],
    );
    fs.insert_dir(r"C:\proj\target", vec![file("a.o", 1000), folder("deep")]);
    fs.insert_dir(r"C:\proj\target\deep", vec![file("b.o", 200)]);
    fs.insert_dir(
        r"C:\proj\sub",
        vec![file("s.rs", 5), folder("node_modules")],
    );
    fs.insert_dir(r"C:\proj\sub\node_modules", vec![file("x.js", 30)]);
    fs.insert_dir(r"C:\docs", vec![file("a.pdf", 50)]);
    fs.set_delay(r"C:\proj\target", Duration::from_millis(350));
    let journal = FakeJournal::new(3);
    let svc = IndexService::start(
        Arc::clone(&fs) as Arc<dyn Fs>,
        IndexOptions {
            spelling: crate::Transliteration::new(
                Some(crate::SearchSpelling::Pinyin),
                false,
                false,
            ),
            skip_build_dirs: true,
            ..journal_opts(&cache, &journal)
        },
        || {},
    );
    wait("journal caught up", || ready(&svc) && svc.status().live);
    let cancel = AtomicBool::new(false);
    let mut reports: Vec<crate::dirsize::Space> = Vec::new();
    let space = svc
        .usage_below(Path::new(r"C:\"), 4096, None, &cancel, &mut |s| {
            reports.push(s.clone());
        })
        .expect("from the index");
    let walk = crate::dirsize::usage(&*fs, Path::new(r"C:\"), 4096, &cancel, &mut |_| {}).unwrap();
    assert_eq!(space.usage, walk.usage, "same as walking everything");
    let by_name = |s: &crate::dirsize::Space| {
        let mut v: Vec<_> = s.children.iter().map(|(p, b)| (p.clone(), *b)).collect();
        v.sort();
        v
    };
    assert_eq!(by_name(&space), by_name(&walk));
    assert!(
        !reports.is_empty(),
        "reported while walking the skipped folders"
    );
    assert!(reports.iter().all(|r| r.usage.bytes <= space.usage.bytes));
    assert!(
        reports.iter().all(|r| r.usage.bytes >= 66),
        "the index part is in it"
    );
    assert!(
        reports
            .windows(2)
            .all(|w| w[0].usage.bytes <= w[1].usage.bytes)
    );

    // Nothing skipped below: no report.
    let mut quiet = 0;
    let docs = svc
        .usage_below(Path::new(r"C:\docs"), 0, None, &cancel, &mut |_| quiet += 1)
        .expect("from the index");
    assert_eq!((docs.usage.bytes, quiet), (50, 0));

    // Cancelled during the walk: gives up.
    let stop = AtomicBool::new(false);
    let stopped = svc.usage_below(Path::new(r"C:\"), 0, None, &stop, &mut |_| {
        stop.store(true, Ordering::Relaxed);
    });
    assert_eq!(stopped, None);
    drop(svc);
}

fn check_target_plan(svc: &IndexService, fs: &FakeFs, target: &Path) {
    let before = fs.read_dir_calls();
    let plans = svc
        .folder_size_plans(Path::new(r"C:\proj"), &AtomicBool::new(false), &|n| {
            n == "target"
        })
        .unwrap();
    assert_eq!(plans.len(), 1);
    assert_eq!(plans[0].walk, [target]);
    assert_eq!(
        fs.read_dir_calls(),
        before,
        "planning never walks a skipped folder"
    );
}

/// Built from the service's listing, the index counts the build folders it skips: a whole
/// drive is counted without walking anything, the same as walking it. One that changes after
/// the build is walked when counted (so the change counts) and that walk stands in from then
/// on, until it changes again; a restart that resumes from a checkpoint still knows it
/// changed.
#[test]
fn skipped_build_folders_count_from_the_listing_and_follow_changes() {
    let (dir, cache, _tmp) = temp_cache("skipped-totals");
    let fs = FakeFs::new();
    let file = |name: &str, size| Entry::new(name, EntryKind::File, size, None, 0);
    let folder = |name: &str| Entry::new(name, EntryKind::Dir, 0, None, 0x10);
    fs.insert_dir(r"C:\", vec![folder("proj"), folder("docs")]);
    fs.insert_dir(
        r"C:\proj",
        vec![
            file("main.rs", 10),
            file("Cargo.toml", 1),
            folder("target"),
            folder("sub"),
        ],
    );
    fs.insert_dir(r"C:\proj\target", vec![file("a.o", 1000), folder("deep")]);
    fs.insert_dir(r"C:\proj\target\deep", vec![file("b.o", 200)]);
    fs.insert_dir(
        r"C:\proj\sub",
        vec![file("s.rs", 5), folder("node_modules")],
    );
    fs.insert_dir(r"C:\proj\sub\node_modules", vec![file("x.js", 30)]);
    fs.insert_dir(r"C:\docs", vec![file("a.pdf", 50)]);
    let journal = FakeJournal::new(3);
    journal.set_listing_from(fs.as_ref(), r"C:\");
    let options = || IndexOptions {
        spelling: crate::Transliteration::new(Some(crate::SearchSpelling::Pinyin), false, false),
        skip_build_dirs: true,
        ..journal_opts(&cache, &journal)
    };
    let cancel = AtomicBool::new(false);
    let walk =
        || crate::dirsize::usage(&*fs, Path::new(r"C:\"), 4096, &cancel, &mut |_| {}).unwrap();
    let by_name = |s: &crate::dirsize::Space| {
        let mut v: Vec<_> = s.children.iter().map(|(p, b)| (p.clone(), *b)).collect();
        v.sort();
        v
    };
    let target = Path::new(r"C:\proj\target");
    {
        let svc = IndexService::start(Arc::clone(&fs) as Arc<dyn Fs>, options(), || {});
        wait("journal caught up", || ready(&svc) && svc.status().live);
        let count = || {
            svc.usage_below(Path::new(r"C:\"), 4096, None, &cancel, &mut |_| {})
                .expect("from the index")
        };
        let want = walk();
        let calls = fs.read_dir_calls();
        let space = count();
        assert_eq!(fs.read_dir_calls(), calls, "nothing walked");
        assert_eq!(space.usage, want.usage);
        assert_eq!(by_name(&space), by_name(&want));
        let sizes = svc.child_dir_sizes(Path::new(r"C:\proj"), &cancel).unwrap();
        assert_eq!(fs.read_dir_calls(), calls, "folder sizes too");
        let (_, size) = sizes.iter().find(|(n, _)| n == "target").unwrap();
        assert_eq!((size.bytes, size.files, size.partial), (1200, 2, false));

        // A build writes into target: it is walked once, then its walk counts.
        fs.add_file(target, "c.o", 7);
        journal.push(target.join("c.o"), false);
        check_target_plan(&svc, &fs, target);
        let want = walk();
        let calls = fs.read_dir_calls();
        let space = count();
        assert_eq!(space.usage, want.usage, "the change counts");
        assert_eq!(by_name(&space), by_name(&want));
        assert_eq!(
            fs.read_dir_calls(),
            calls + 2,
            "target and target\\deep walked"
        );
        let calls = fs.read_dir_calls();
        assert_eq!(count().usage, want.usage);
        assert_eq!(fs.read_dir_calls(), calls, "the walk stands in");
        // Gone from node_modules: walked again for the change.
        fs.remove(Path::new(r"C:\proj\sub\node_modules"), "x.js");
        journal.push(r"C:\proj\sub\node_modules\x.js", false);
        let want = walk();
        assert_eq!(count().usage, want.usage);
        wait("checkpoint with the changes", || {
            svc.checkpoint_is_current()
        });
        assert!(dir.join("index.checkpoint").exists());
    }
    // Closed, the journal wraps: the next start resumes from the checkpoint, which says
    // target changed after the build (its walk wasn't kept).
    journal.forget_all();
    let svc = IndexService::start(Arc::clone(&fs) as Arc<dyn Fs>, options(), || {});
    wait("resumed", || ready(&svc) && svc.status().live);
    let want = walk();
    let calls = fs.read_dir_calls();
    let space = svc
        .usage_below(Path::new(r"C:\"), 4096, None, &cancel, &mut |_| {})
        .expect("from the index");
    assert_eq!(space.usage, want.usage, "no stale totals after the restart");
    assert_eq!(
        fs.read_dir_calls(),
        calls + 3,
        "target, its deep and node_modules walked"
    );
    drop(svc);
}

#[test]
fn removing_a_cargo_manifest_then_rebuilding_resumes_target_updates() {
    let (_, cache, _temp) = temp_cache("skip-change");
    let fs = FakeFs::new();
    let project = Path::new(r"C:\proj");
    let dir = project.join("target");
    fs.insert_dir(
        project,
        vec![Entry::new("Cargo.toml", EntryKind::File, 10, None, 0)],
    );
    fs.insert_dir(
        &dir,
        vec![Entry::new("before.txt", EntryKind::File, 5, None, 0)],
    );
    let journal = FakeJournal::new(9);
    journal.set_listing_from(fs.as_ref(), r"C:\");
    let mut opts = journal_opts(&cache, &journal);
    opts.skip_build_dirs = true;
    let svc = IndexService::start(Arc::clone(&fs) as Arc<dyn Fs>, opts, || {});
    wait("ready", || ready(&svc) && svc.status().live);
    fs.add_file(&dir, "next.txt", 7);
    journal.push(dir.join("next.txt"), false);
    wait("first", || svc.shared.skipped.lock().seq > 0);
    fs.remove(project, "Cargo.toml");
    journal.push(project.join("Cargo.toml"), false);
    wait("gone", || found(&svc, "Cargo.toml").is_empty());
    journal.set_listing_from(fs.as_ref(), r"C:\");
    let was = svc.rebuilds();
    svc.rebuild();
    wait("rebuilt", || {
        svc.rebuilds() > was
            && ready(&svc)
            && svc.status().live
            && !found(&svc, "before.txt").is_empty()
    });
    let since = svc.shared.skipped.lock().seq;
    fs.add_file(&dir, "later.txt", 20);
    journal.push(dir.join("later.txt"), false);
    wait("consumed", || {
        svc.shared.skipped.lock().seq > since || !found(&svc, "later.txt").is_empty()
    });
    let a = svc
        .automatic_folder_size_plans(project, &AtomicBool::new(false), &["target"], &[])
        .unwrap();

    assert_eq!(found(&svc, "later.txt").len(), 1);
    assert_eq!(a[0].size.bytes, 32);
}
#[test]
fn dotnet_build_changes_never_leave_a_stale_exact_size() {
    let (_, cache, _temp) = temp_cache("dotnet");
    let fs = FakeFs::new();
    let project = Path::new(r"C:\proj");
    let dir = project.join("bin");
    fs.insert_dir(
        project,
        vec![Entry::new("a.csproj", EntryKind::File, 10, None, 0)],
    );
    fs.insert_dir(
        &dir,
        vec![Entry::new("abc.txt", EntryKind::File, 5, None, 0)],
    );
    let journal = FakeJournal::new(9);
    journal.set_listing_from(fs.as_ref(), r"C:\");
    let mut opts = journal_opts(&cache, &journal);
    opts.skip_build_dirs = true;
    let svc = IndexService::start(Arc::clone(&fs) as Arc<dyn Fs>, opts, || {});
    wait("ready", || ready(&svc) && svc.status().live);
    let plans = || {
        svc.automatic_folder_size_plans(project, &AtomicBool::new(false), &["bin"], &[])
            .unwrap()
    };
    assert_eq!(plans()[0].size.bytes, 5);

    fs.add_file(&dir, "abc.txt", 20);
    journal.push(dir.join("abc.txt"), false);
    fs.add_file(project, "processed.txt", 1);
    journal.push(project.join("processed.txt"), false);
    wait("processed", || !found(&svc, "processed.txt").is_empty());
    let a = plans();

    assert!(a[0].size.bytes == 20 || !a[0].walk.is_empty() || a[0].size.partial);
}
