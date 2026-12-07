//! Tests of the index service: shared helpers here, the tests by topic in the modules below.

use super::*;
use crate::entry::{Entry, EntryKind};
use crate::fake::FakeFs;
use crate::index_query::Clock;
use crate::journal::FakeJournal;

mod build;
mod cache;
mod changes;
mod checkpoint;
mod folders;
mod journal;
mod search;

fn wait(what: &str, ok: impl Fn() -> bool) {
    let start = Instant::now();
    while !ok() {
        assert!(start.elapsed() < Duration::from_secs(5), "timeout: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn opts(cache: Option<PathBuf>) -> IndexOptions {
    IndexOptions {
        spelling: crate::Transliteration::new(Some(crate::SearchSpelling::Pinyin), false, false),
        roots: vec![PathBuf::from(r"C:\")],
        cache,
        threads: 2,
        thread_init: Arc::new(|| {}),
        refresh_after: Some(Duration::ZERO),
        journal: None,
        can_build: Arc::new(|| true),
        skip_build_dirs: false,
        passive: false,
        excluded: Vec::new(),
        max_items: None,
        incremental: false,
        update: UpdatePolicy::default(),
        auto_exclude: None,
        hide_excluded: false,
    }
}

fn found(svc: &IndexService, query: &str) -> Vec<String> {
    svc.search(query, Clock::default(), 10, false)
        .iter()
        .map(|h| h.path.display().to_string())
        .collect()
}

fn ready(svc: &IndexService) -> bool {
    let s = svc.status();
    s.count.is_some() && s.scanning.is_none()
}

fn share_opts(cache: Option<PathBuf>) -> IndexOptions {
    IndexOptions {
        spelling: crate::Transliteration::new(Some(crate::SearchSpelling::Pinyin), false, false),
        roots: vec![PathBuf::from(r"\\nas\s")],
        incremental: true,
        refresh_after: Some(Duration::from_hours(1)),
        ..opts(cache)
    }
}

fn share_fs() -> Arc<FakeFs> {
    let fs = FakeFs::new();
    let then = Some(std::time::UNIX_EPOCH + Duration::from_secs(1_000));
    fs.insert_dir(
        r"\\nas\s",
        vec![Entry::new("docs", EntryKind::Dir, 0, then, 0)],
    );
    fs.insert_dir(
        r"\\nas\s\docs",
        vec![Entry::new("plan.txt", EntryKind::File, 1, None, 0)],
    );
    fs
}

fn journal_opts(cache: &Path, journal: &Arc<FakeJournal>) -> IndexOptions {
    let mut o = opts(Some(cache.to_path_buf()));
    // With a journal the saved index's age doesn't matter.
    o.refresh_after = Some(Duration::ZERO);
    o.journal = Some(Arc::clone(journal) as Arc<dyn Journal>);
    o
}

/// A folder of its own and the index file in it; the folder goes when the last is dropped.
fn temp_cache(tag: &str) -> (PathBuf, PathBuf, tempfile::TempDir) {
    let tmp = tempfile::Builder::new()
        .prefix(&format!("arke-journal-{tag}-"))
        .tempdir()
        .unwrap();
    let dir = tmp.path().to_path_buf();
    let cache = dir.join("index.bin");
    (dir, cache, tmp)
}

#[test]
fn changing_to_manual_releases_listener_with_outstanding_query_handles() {
    let fs = FakeFs::new();
    let root = Path::new(r"C:\");
    fs.insert_many(root, 1);
    let mut options = opts(None);
    options.refresh_after = Some(Duration::from_hours(24));
    options.auto_exclude = Some(AutoExclusion::default());
    let realtime = Arc::new(IndexService::start(
        Arc::clone(&fs) as Arc<dyn Fs>,
        options,
        || {},
    ));
    wait("real-time watcher", || {
        ready(&realtime) && fs.watcher_count(root) == 1
    });

    realtime.stop();
    wait("change tracker released", || {
        realtime.shared.hot_folders.lock().is_none()
    });
    let mut options = opts(None);
    options.update.realtime = false;
    let manual = IndexService::start_with_previous(
        Arc::clone(&fs) as Arc<dyn Fs>,
        options,
        Some(realtime),
        || {},
    );
    wait("manual snapshot and released watcher", || {
        ready(&manual) && fs.watcher_count(root) == 0
    });
    assert_eq!(manual.rebuilds(), 0);
    fs.insert_many(root, 2);
    assert!(found(&manual, "file_000001.txt").is_empty());
    manual.rebuild();
    wait("manual rebuild", || {
        !found(&manual, "file_000001.txt").is_empty()
    });
    assert_eq!(fs.watcher_count(root), 0);
}

#[test]
fn scheduled_mode_builds_without_listening_and_refreshes_when_due() {
    let fs = FakeFs::new();
    let root = Path::new(r"C:\");
    fs.insert_many(root, 1);
    let mut options = opts(None);
    options.update.realtime = false;
    options.update.schedule = ScanSchedule::Interval(Duration::from_secs(1));
    let service = IndexService::start(Arc::clone(&fs) as Arc<dyn Fs>, options, || {});
    wait("scheduled snapshot", || ready(&service));
    fs.insert_many(root, 2);
    wait("scheduled refresh", || {
        !found(&service, "file_000001.txt").is_empty()
    });
    assert!(service.rebuilds() >= 2);
    assert_eq!(fs.watcher_count(root), 0);
}

#[test]
fn applying_exclusion_hides_folder_and_descendants_and_restores_incrementally() {
    let fs = FakeFs::new();
    let root = Path::new(r"C:\");
    let folder = Path::new(r"C:\Projects");
    fs.insert_dir(
        root,
        vec![
            Entry::new("Projects", EntryKind::Dir, 0, None, 0),
            Entry::new("Projects-old", EntryKind::Dir, 0, None, 0),
        ],
    );
    fs.insert_dir(
        folder,
        vec![Entry::new("private.txt", EntryKind::File, 1, None, 0)],
    );
    fs.insert_dir(r"C:\Projects-old", vec![]);
    let options = || IndexOptions {
        refresh_after: Some(Duration::from_hours(24)),
        hide_excluded: true,
        ..opts(None)
    };
    let index = Arc::new(IndexService::start(
        Arc::clone(&fs) as Arc<dyn Fs>,
        options(),
        || {},
    ));
    wait("initial index", || ready(&index));
    assert_eq!(found(&index, "private.txt").len(), 1);
    index.stop();

    let excluded = Arc::new(IndexService::start_with_previous(
        Arc::clone(&fs) as Arc<dyn Fs>,
        IndexOptions {
            excluded: vec![PathBuf::from(r"c:\PROJECTS")],
            ..options()
        },
        Some(index),
        || {},
    ));
    wait("exclusion snapshot", || ready(&excluded));
    assert_eq!(found(&excluded, "projects"), [r"C:\Projects-old"]);
    assert!(found(&excluded, "private.txt").is_empty());
    assert_eq!(excluded.rebuilds(), 0);
    excluded.stop();

    let restored = IndexService::start_with_previous(fs, options(), Some(excluded), || {});
    wait("restored and committed subdirectory", || {
        restored.merges() > 0 && found(&restored, "private.txt").len() == 1
    });
    assert_eq!(restored.rebuilds(), 0);
}
