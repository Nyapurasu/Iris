//! Regression coverage for orphaned changes, crash recovery and write amplification.
use super::*;
use crate::index::Seen;
use crate::journal::Change;
use std::fs;

#[test]
fn index_queries_share_one_revision_and_defer_automatic_maintenance() {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\", Vec::new());
    let svc = IndexService::start(fs, opts(None), || {});
    wait("built", || ready(&svc));
    let shared = &svc.shared;
    let path = Path::new(r"C:\first");
    for i in 0..=OVERLAY_MAX {
        shared
            .overlay
            .lock()
            .record(format!(r"C:\file-{i}").into(), Some(file(1)));
    }
    let before = shared.overlay.snapshot();
    assert!(Arc::ptr_eq(&before, &shared.overlay.snapshot()));
    shared.queries.fetch_add(1, Ordering::Relaxed);
    assert!(shared.merge_due().is_none());
    shared.overlay.lock().record(path.to_owned(), Some(file(2)));
    shared.queries.fetch_sub(1, Ordering::Relaxed);
    assert!(shared.merge_due().is_some());
    assert_eq!(before.seen(path), None);
    assert_eq!(shared.overlay.snapshot().seen(path), Some(file(2)));
    assert_eq!(found(&svc, "first"), [r"C:\first"]);
    assert_eq!(shared.queries.load(Ordering::Relaxed), 0);
    let journal = CheckpointPolicy::DEFAULT.adjusted(false, true);
    assert!(!journal.due(20_000, false, Some(Duration::from_mins(10))));
    assert!(journal.due(1, false, Some(Duration::from_mins(20))));
    assert!(CheckpointPolicy::DEFAULT.adjusted(true, true).due(
        1,
        false,
        Some(Duration::from_mins(10))
    ));
}

fn file(size: u64) -> Seen {
    Seen::of(&Entry::new("leaf", EntryKind::File, size, None, 0))
}

fn cached(cache: &Path, fs: &Arc<FakeFs>) -> IndexService {
    let svc = IndexService::start(
        Arc::clone(fs) as Arc<dyn Fs>,
        IndexOptions {
            refresh_after: Some(Duration::from_hours(24)),
            ..opts(Some(cache.to_owned()))
        },
        || {},
    );
    wait("cached volume", || ready(&svc));
    svc
}

#[test]
fn index_pruned_descendants_are_filtered_and_the_folder_can_return() {
    let fs = FakeFs::new();
    let root = Path::new(r"C:\");
    let folder = root.join("InFlight");
    fs.insert_dir(
        root,
        vec![Entry::new("InFlight", EntryKind::Dir, 0, None, 6)],
    );
    fs.insert_dir(
        &folder,
        vec![Entry::new("payload", EntryKind::File, 1, None, 0)],
    );
    let svc = IndexService::start(Arc::clone(&fs) as Arc<dyn Fs>, opts(None), || {});
    wait("initial", || ready(&svc));
    let child = folder.join("payload");
    let shared = &svc.shared;
    assert!(
        shared
            .filter_changes(std::iter::once((child.clone(), false)), true)
            .is_empty()
    );
    let burst = (0..100_001).map(|n| (folder.join(format!("file{n}")), false));
    assert!(shared.filter_changes(burst, true).is_empty());
    shared.overlay.lock().record(child.clone(), Some(file(1)));
    shared.check_overlay();
    assert!(shared.overlay.lock().is_empty(), "legacy orphan cleaned");
    fs.add_entry(root, Entry::new("InFlight", EntryKind::Dir, 0, None, 0));
    let paths = shared.filter_changes([(folder.clone(), false)].into_iter(), true);
    assert_eq!(paths.len(), 1);
    shared.apply_paths(&paths, false).unwrap();
    assert_eq!(found(&svc, "payload"), [child.display().to_string()]);
    shared.request_build(Rebuild::Restored);
    wait("restored", || ready(&svc) && svc.merges() == 1);
    assert!(shared.overlay.lock().is_empty());
    assert_eq!(found(&svc, "payload").len(), 1);
}

#[test]
fn index_orphans_do_not_rewrite_a_volume_and_local_repair_preserves_hits() {
    let (_, cache, _tmp) = temp_cache("unplaced");
    let fs = FakeFs::new();
    let root = Path::new(r"C:\");
    fs.insert_dir(root, Vec::new());
    let svc = cached(&cache, &fs);
    let shared = &svc.shared;
    let before = fs::read(&cache).unwrap();
    let parent = root.join("missing");
    for i in 0..=OVERLAY_MAX {
        shared
            .overlay
            .lock()
            .record(parent.join(format!("orphan-{i:03}")), Some(file(2)));
    }
    shared.request_merge_if_due();
    wait("unplaceable records retained", || {
        ready(&svc) && shared.merge_due().is_none()
    });
    assert_eq!(svc.merges(), 0);
    assert_eq!(fs::read(&cache).unwrap(), before);
    assert_eq!(shared.overlay.lock().len(), OVERLAY_MAX + 1);
    assert_eq!(found(&svc, "orphan-000").len(), 1);
    shared
        .overlay
        .lock()
        .record(root.join("new-file"), Some(file(1)));
    shared.request_build(Rebuild::OverlayFull(OVERLAY_MAX + 2));
    assert!(
        !shared.building.load(Ordering::Acquire),
        "obsolete request ignored"
    );
    assert_eq!(found(&svc, "new-file").len(), 1);
    svc.save_changes();
    drop(svc);
    let svc = cached(&cache, &fs);
    assert_eq!(found(&svc, "orphan-000").len(), 1);
    let walks = fs.read_dir_calls();
    fs.add_entry(root, Entry::new("missing", EntryKind::Dir, 0, None, 0));
    svc.shared.check_overlay();
    assert!(svc.shared.overlay.lock().seen(&parent).unwrap().is_dir);
    svc.shared.request_build(Rebuild::Restored);
    wait("fold repaired entries", || svc.merges() == 1 && ready(&svc));
    assert_eq!(fs.read_dir_calls(), walks);
    assert!(svc.shared.overlay.lock().is_empty());
    assert_eq!(found(&svc, "orphan-000").len(), 1);
}

#[test]
fn index_low_yield_checkpoint_stays_searchable_without_a_full_write() {
    let (_, cache, _tmp) = temp_cache("low-yield");
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\", Vec::new());
    let svc = cached(&cache, &fs);
    for i in 0..=OVERLAY_MAX {
        svc.shared
            .overlay
            .lock()
            .record(PathBuf::from(format!(r"C:\lost\item{i:03}")), Some(file(1)));
    }
    svc.shared
        .overlay
        .lock()
        .record(PathBuf::from(r"C:\useful"), Some(file(1)));
    svc.shared.request_merge_if_due();
    wait("low yield deferred", || {
        ready(&svc) && svc.shared.merge_due().is_none()
    });
    assert_eq!(svc.merges(), 0);
    assert!(svc.shared.overlay.lock().len() > OVERLAY_MAX);
    svc.save_changes();
    drop(svc);
    let svc = cached(&cache, &fs);
    assert!(
        svc.shared.merge_due().is_none(),
        "restart must remember the previous attempt"
    );
    assert_eq!(found(&svc, "useful"), [r"C:\useful"]);
    assert_eq!(found(&svc, "item000"), [r"C:\lost\item000"]);
}

#[test]
fn index_transient_aliases_never_hide_an_existing_file() {
    let fs = FakeFs::new();
    fs.insert_dir(
        r"C:\",
        vec![Entry::new("before", EntryKind::File, 5, None, 0)],
    );
    let svc = IndexService::start(Arc::clone(&fs) as Arc<dyn Fs>, opts(None), || {});
    wait("initial", || ready(&svc));
    let chain = || {
        ["before", "temporary", "after"]
            .map(|n| Change {
                path: Path::new(r"C:\").join(n),
                moved_in: false,
                transient: n != "after",
                paired: false,
            })
            .to_vec()
    };
    let changes = svc.shared.coalesce_moves(chain());
    assert_eq!(changes.len(), 2);
    assert_eq!(changes[0].path, Path::new(r"C:\before"));
    svc.shared
        .overlay
        .lock()
        .record(PathBuf::from(r"C:\temporary"), Some(file(1)));
    assert_eq!(svc.shared.coalesce_moves(chain()).len(), 3);
}

#[test]
fn index_delta_replays_changes_and_only_commits_whole_frames() {
    let (dir, cache, _tmp) = temp_cache("deltas");
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\", Vec::new());
    let svc = cached(&cache, &fs);
    let put = |name: &str, value| {
        svc.shared
            .overlay
            .lock()
            .record(Path::new(r"C:\").join(name), value);
        svc.save_changes();
    };
    put("one", Some(file(1)));
    let base = fs::read(dir.join("index.checkpoint")).unwrap();
    put("two", Some(file(2)));
    let log = dir.join("index.delta");
    let prefix = fs::read(&log).unwrap();
    put("one", None);
    let complete = fs::read(&log).unwrap();
    assert!(complete.starts_with(&prefix) && complete.len() > prefix.len());
    assert_eq!(base, fs::read(dir.join("index.checkpoint")).unwrap());
    drop(svc);
    let svc = cached(&cache, &fs);
    assert!(found(&svc, "one").is_empty());
    assert_eq!(found(&svc, "two"), [r"C:\two"]);
    drop(svc);
    fs::write(&log, &complete[..complete.len() - 1]).unwrap();
    let svc = cached(&cache, &fs);
    assert_eq!(found(&svc, "one"), [r"C:\one"]);
    assert_eq!(found(&svc, "two"), [r"C:\two"]);
    svc.shared
        .overlay
        .lock()
        .record(PathBuf::from(r"C:\three"), Some(file(3)));
    svc.save_changes();
    assert!(!log.exists(), "torn log compacted before further appends");
    drop(svc);
    let svc = cached(&cache, &fs);
    assert_eq!(found(&svc, "three"), [r"C:\three"]);
}

#[test]
fn index_excluding_one_child_keeps_other_siblings_in_either_order() {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\", Vec::new());
    let excluded = PathBuf::from(r"C:\excluded");
    let kept = PathBuf::from(r"C:\kept");
    let svc = IndexService::start(
        Arc::clone(&fs) as Arc<dyn Fs>,
        IndexOptions {
            excluded: vec![excluded.clone()],
            hide_excluded: true,
            ..opts(None)
        },
        || {},
    );
    wait("index", || ready(&svc));
    for paths in [[excluded.clone(), kept.clone()], [kept.clone(), excluded]] {
        let events = svc
            .shared
            .filter_changes(paths.into_iter().map(|p| (p, false)), false);
        assert_eq!(events, vec![(kept.clone(), false)]);
    }
}

#[test]
fn index_legacy_checkpoint_is_loaded_and_upgraded_on_the_next_change() {
    let (dir, cache, _tmp) = temp_cache("legacy");
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\", Vec::new());
    let svc = cached(&cache, &fs);
    let built = crate::index::unix_secs(svc.shared.index.read().as_ref().unwrap().built_at());
    drop(svc);
    let mut bytes = CHECKPOINT_MAGIC.to_vec();
    bytes.extend_from_slice(&built.to_le_bytes());
    bytes.extend_from_slice(&1_u32.to_le_bytes());
    bytes.extend_from_slice(&[0; 17]);
    let mut old = Overlay::default();
    old.record(PathBuf::from(r"C:\previous"), Some(file(1)));
    old.write_to(&mut bytes).unwrap();
    bytes.extend_from_slice(&0_u32.to_le_bytes());
    let path = dir.join("index.checkpoint");
    fs::write(&path, bytes).unwrap();
    let svc = cached(&cache, &fs);
    assert_eq!(found(&svc, "previous"), [r"C:\previous"]);
    svc.shared
        .overlay
        .lock()
        .record(PathBuf::from(r"C:\current"), Some(file(2)));
    svc.save_changes();
    assert!(fs::read(&path).unwrap().starts_with(b"IRISDL01"));
    drop(svc);
    let svc = cached(&cache, &fs);
    assert_eq!(found(&svc, "current"), [r"C:\current"]);
    assert_eq!(found(&svc, "previous"), [r"C:\previous"]);
}

#[test]
fn index_delta_failure_does_not_advance_position() {
    let (dir, cache, _tmp) = temp_cache("failed-append");
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\", Vec::new());
    let svc = cached(&cache, &fs);
    svc.shared
        .overlay
        .lock()
        .record(PathBuf::from(r"C:\one"), Some(file(1)));
    svc.save_changes();
    let log = dir.join("index.delta");
    fs::create_dir(&log).unwrap();
    let before = svc.checkpoint_writes();
    svc.shared
        .overlay
        .lock()
        .record(PathBuf::from(r"C:\two"), Some(file(2)));
    svc.save_changes();
    assert_eq!(before, svc.checkpoint_writes());
    assert!(!svc.checkpoint_is_current());
    fs::remove_dir(&log).unwrap();
    svc.save_changes();
    assert!(svc.checkpoint_is_current());
    drop(svc);
    let svc = cached(&cache, &fs);
    assert_eq!(found(&svc, "two"), [r"C:\two"]);
}

#[test]
fn index_sections_rank_before_limiting_without_walking_again() {
    let fs = FakeFs::new();
    let dir = |name: &str| Entry::new(name, EntryKind::Dir, 0, None, 0);
    let item = |name: &str| Entry::new(name, EntryKind::File, 5, None, 0);
    fs.insert_dir(r"C:\", vec![dir("work"), dir("workshop")]);
    fs.insert_dir(r"C:\work", vec![dir("child"), item("weekly.txt")]);
    fs.insert_dir(
        r"C:\work\child",
        (0..1010)
            .map(|i| item(&format!("weekly-{i}.txt")))
            .collect(),
    );
    fs.insert_dir(r"C:\workshop", vec![item("weekly-elsewhere.txt")]);
    let svc = IndexService::start(Arc::clone(&fs) as Arc<dyn Fs>, opts(None), || {});
    wait("ready", || ready(&svc));
    let calls = fs.read_dir_calls();
    let before = svc.searchable_version();
    {
        let mut changes = svc.shared.overlay.lock();
        changes.record(r"C:\work\child\weekly-0.txt".into(), None);
        changes.record(r"C:\work\child\weekly-new.txt".into(), Some(file(9)));
        changes.record(r"C:\work\weekly-direct.txt".into(), Some(file(9)));
    }
    assert_ne!(before, svc.searchable_version());
    for limit in [16, 1000, 1100] {
        let [other, below] = svc
            .search_sections(
                "weekly",
                Clock::default(),
                crate::index_query::NameMatch::Exact,
                limit,
                false,
                &AtomicBool::new(false),
                Some(Path::new(r"C:\work")),
            )
            .unwrap();
        assert_eq!((other.total, other.hits.len()), (1, 1));
        assert_eq!(
            other.hits[0].path,
            Path::new(r"C:\workshop\weekly-elsewhere.txt")
        );
        assert_eq!((below.total, below.hits.len()), (1010, 1010.min(limit)));
        assert!(below.hits.iter().all(
            |hit| hit.path.starts_with(r"C:\work\child") && !hit.path.ends_with("weekly-0.txt")
        ));
    }
    let [elsewhere, drive] = svc
        .search_sections(
            "weekly",
            Clock::default(),
            crate::index_query::NameMatch::Exact,
            1100,
            false,
            &AtomicBool::new(false),
            Some(Path::new(r"C:\")),
        )
        .unwrap();
    assert_eq!((elsewhere.total, drive.total), (0, 1013));
    assert_eq!(fs.read_dir_calls(), calls);
}

#[test]
fn index_sections_do_not_hide_same_names_outside_a_removed_subtree() {
    let fs = FakeFs::new();
    let entry = |name: &str| Entry::new(name, EntryKind::File, 1, None, 0);
    for dir in [r"C:\old\inner", r"C:\keep\inner", r"C:\other\inner"] {
        fs.insert_dir(dir, vec![entry("same.txt"), entry("second.txt")]);
    }
    let svc = IndexService::start(fs, opts(None), || {});
    wait("ready", || ready(&svc));
    {
        let mut overlay = svc.shared.overlay.lock();
        overlay.record(r"C:\old".into(), None);
        overlay.record(r"C:\keep\inner\same.txt".into(), Some(file(99)));
        overlay.record(r"C:\keep\inner\second.txt".into(), None);
    }
    let mut hits = svc.search("txt", Clock::default(), 8, false);
    hits.sort_by_key(|h| h.path.clone());
    assert_eq!(hits.len(), 3);
    assert_eq!(hits[0].size, 99);
    assert!(hits.iter().all(|hit| !hit.path.starts_with(r"C:\old")));
    assert_eq!(
        hits.iter()
            .filter(|h| h.path.starts_with(r"C:\other"))
            .count(),
        2
    );
}

#[test]
fn paired_move_reuses_children_beyond_walk_limit_and_survives_restart() {
    let (_, cache, _tmp) = temp_cache("paired-move");
    let fs = FakeFs::new();
    let root = Path::new(r"C:\");
    let old = root.join("old");
    let into = root.join("other");
    let new = into.join("new");
    let folder = |name| Entry::new(name, EntryKind::Dir, 0, None, 0);
    fs.insert_dir(root, vec![folder("old"), folder("other")]);
    fs.insert_dir(&into, vec![]);
    let files: Vec<_> = (0..=MOVED_IN_MAX)
        .map(|n| Entry::new(format!("payload{n}"), EntryKind::File, 7, None, 0))
        .collect();
    fs.insert_dir(&old, files.clone());
    let svc = cached(&cache, &fs);
    fs.remove(root, "old");
    fs.remove_dir(&old);
    fs.add_entry(&into, folder("new"));
    fs.insert_dir(&new, files);
    let before = fs.read_dir_calls();
    let batch = [(old, false), (new.clone(), true)];
    svc.shared.apply_paths(&batch, true).unwrap();
    assert_eq!(fs.read_dir_calls(), before);
    assert_eq!(
        svc.search("payload", Clock::default(), 100, false).len(),
        MOVED_IN_MAX + 1
    );
    assert_eq!(
        found(&svc, "payload10"),
        [new.join("payload10").display().to_string()]
    );
    svc.save_changes();
    drop(svc);
    let svc = cached(&cache, &fs);
    assert_eq!(
        found(&svc, "payload10"),
        [new.join("payload10").display().to_string()]
    );
    assert_eq!(fs.read_dir_calls(), before);
}

#[test]
fn removing_an_exclusion_without_a_watcher_only_reads_the_reinstated_folder() {
    let (_, cache, _tmp) = temp_cache("restore-scope");
    let fs = FakeFs::new();
    let games = PathBuf::from(r"C:\Games");
    fs.insert_dir(
        r"C:\",
        vec![
            Entry::new("Games", EntryKind::Dir, 0, None, 0),
            Entry::new("Work", EntryKind::Dir, 0, None, 0),
        ],
    );
    fs.insert_dir(
        &games,
        vec![Entry::new("level.dat", EntryKind::File, 2, None, 0)],
    );
    fs.insert_dir(
        r"C:\Work",
        vec![Entry::new("report.doc", EntryKind::File, 7, None, 0)],
    );
    let options = |excluded| IndexOptions {
        excluded,
        hide_excluded: true,
        refresh_after: Some(Duration::from_hours(24)),
        ..opts(Some(cache.clone()))
    };
    let initial = IndexService::start(Arc::clone(&fs) as Arc<dyn Fs>, options(vec![games]), || {});
    wait("initial", || ready(&initial));
    assert!(found(&initial, "level").is_empty());
    let reads = fs.read_dir_calls();
    let mut next = options(vec![]);
    next.update.realtime = false;
    let svc = IndexService::start_with_previous(
        Arc::clone(&fs) as Arc<dyn Fs>,
        next,
        Some(Arc::new(initial)),
        || {},
    );
    wait("restore", || ready(&svc) && svc.merges() > 0);
    assert_eq!(found(&svc, "level"), [r"C:\Games\level.dat"]);
    assert_eq!(found(&svc, "report"), [r"C:\Work\report.doc"]);
    assert_eq!(fs.read_dir_calls(), reads + 1);
}
