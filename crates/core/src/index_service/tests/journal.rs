//! Tests of following the change journal, across restarts and gaps.

use super::*;
use crate::index_service::journal::gap_wait;

fn timed(cache: &Path, journal: &Arc<FakeJournal>) -> IndexOptions {
    let mut options = journal_opts(cache, journal);
    options.update.realtime = false;
    options.update.schedule = ScanSchedule::Interval(Duration::from_hours(24));
    options
}

#[test]
fn scheduled_replay_commits_once_and_releases_the_reader() {
    let (_, cache, _tmp) = temp_cache("scheduled-replay");
    let fs = FakeFs::new();
    let root = Path::new(r"C:\");
    fs.insert_many(root, 1);
    let journal = FakeJournal::new(13);
    let start = || {
        IndexService::start(
            Arc::clone(&fs) as Arc<dyn Fs>,
            timed(&cache, &journal),
            || {},
        )
    };
    let first = start();
    wait("initial scheduled index", || ready(&first));
    assert_eq!(journal.list_calls(), 1);
    assert_eq!(journal.readers(), 0);
    drop(first);

    fs.remove(root, "file_000000.txt");
    journal.push(root.join("file_000000.txt"), false);
    fs.add_file(root, "offline.txt", 1);
    journal.push(root.join("offline.txt"), false);
    let svc = start();
    wait("startup replay checkpoint", || {
        ready(&svc) && svc.checkpoint_is_current()
    });
    assert_eq!(found(&svc, "offline.txt").len(), 1);
    assert!(found(&svc, "file_000000.txt").is_empty());
    assert_eq!(svc.rebuilds(), 0);
    assert_eq!(journal.readers(), 0);
    assert_eq!(fs.watcher_count(root), 0);
    assert!(!svc.status().live);

    fs.insert_dir(
        root.join("moved"),
        vec![Entry::new("later.txt", EntryKind::File, 1, None, 0)],
    );
    journal.push(root.join("moved"), true);
    assert!(found(&svc, "later.txt").is_empty());
    svc.shared.request_build(Rebuild::Planned);
    wait("scheduled replay", || {
        ready(&svc) && svc.checkpoint_is_current()
    });
    assert_eq!(found(&svc, "later.txt").len(), 1);
    assert_eq!(journal.readers(), 0);
    assert_eq!(journal.follow_calls(), 2);
    assert_eq!(journal.list_calls(), 1);
    drop(svc);

    // The original build position is gone. Only a committed checkpoint can resume here.
    journal.forget_all();
    let reopened = start();
    wait("reconnect", || ready(&reopened));
    assert_eq!(found(&reopened, "later.txt").len(), 1);
    assert_eq!(reopened.rebuilds(), 0);
    assert_eq!(journal.follow_calls(), 2);
    reopened.rebuild();
    wait("explicit full rebuild", || {
        ready(&reopened) && reopened.rebuilds() == 1
    });
    assert_eq!(journal.list_calls(), 2);
    assert_eq!(journal.readers(), 0);
}

#[test]
fn scheduled_replay_repairs_wrapped_and_replaced_journals() {
    let (_, cache, _tmp) = temp_cache("timed-gap");
    let fs = FakeFs::new();
    let root = Path::new(r"C:\");
    fs.insert_many(root, 1);
    let journal = FakeJournal::new(6);
    let svc = IndexService::start(
        Arc::clone(&fs) as Arc<dyn Fs>,
        timed(&cache, &journal),
        || {},
    );
    wait("initial index", || ready(&svc));
    fs.add_file(root, "wrapped.txt", 1);
    journal.push(root.join("wrapped.txt"), false);
    journal.forget_all();
    svc.shared.request_build(Rebuild::Planned);
    wait("repair wrapped journal", || {
        ready(&svc) && svc.rebuilds() == 2
    });
    assert_eq!(svc.last_rebuild(), Some(Rebuild::JournalGap));
    assert_eq!(found(&svc, "wrapped.txt").len(), 1);
    journal.recreate(7);
    svc.shared.request_build(Rebuild::Planned);
    wait("repair replaced journal", || {
        ready(&svc) && svc.rebuilds() == 3
    });
    assert_eq!(svc.last_rebuild(), Some(Rebuild::JournalMismatch));
    fs.add_file(root, "after.txt", 1);
    journal.push(root.join("after.txt"), false);
    svc.shared.request_build(Rebuild::Planned);
    wait("resume after repair", || {
        ready(&svc) && !found(&svc, "after.txt").is_empty()
    });
    assert_eq!(svc.rebuilds(), 3);
    assert_eq!(journal.readers(), 0);
}

#[test]
fn oversized_scheduled_replay_falls_back_without_retaining_a_reader() {
    let (_, cache, _tmp) = temp_cache("timed-backlog");
    let fs = FakeFs::new();
    fs.insert_many(r"C:\", 1);
    let journal = FakeJournal::new(6);
    let svc = IndexService::start(
        Arc::clone(&fs) as Arc<dyn Fs>,
        timed(&cache, &journal),
        || {},
    );
    wait("initial index", || ready(&svc));
    let before = svc.status().count.unwrap();
    let root = Path::new(r"C:\");
    for i in 0..=OVERLAY_MAX {
        let name = format!("file_{i:06}.txt");
        fs.add_file(root, &name, 1);
        journal.push(root.join(name), false);
    }
    svc.shared.request_build(Rebuild::Planned);
    wait("recover excessive backlog", || ready(&svc));
    assert_eq!(
        svc.last_rebuild(),
        Some(Rebuild::TooManyChanges(OVERLAY_MAX + 1))
    );
    // Count new files relative to the snapshot, which also contains root entries.
    assert_eq!(svc.status().count, Some(before + OVERLAY_MAX));
    assert_eq!(
        svc.search("file_", Clock::default(), OVERLAY_MAX + 2, false)
            .len(),
        OVERLAY_MAX + 1
    );
    assert_eq!(journal.readers(), 0);
}

#[test]
fn index_scheduled_replay_ignores_pruned_backlog_before_testing_for_overflow() {
    let (_, cache, _tmp) = temp_cache("ignored-backlog");
    let fs = FakeFs::new();
    let root = Path::new(r"C:\");
    fs.insert_dir(root, vec![Entry::new("cache", EntryKind::Dir, 0, None, 6)]);
    let journal = FakeJournal::new(2);
    let svc = IndexService::start(
        Arc::clone(&fs) as Arc<dyn Fs>,
        timed(&cache, &journal),
        || {},
    );
    wait("initial index", || ready(&svc));
    let builds = svc.rebuilds();
    for n in 0..=OVERLAY_MAX {
        journal.push(root.join(format!(r"cache\staging-{n}")), false);
    }
    fs.add_file(root, "kept.txt", 3);
    journal.push(root.join("kept.txt"), false);
    svc.shared.request_build(Rebuild::Planned);
    wait("healthy replay", || {
        ready(&svc) && found(&svc, "kept").len() == 1
    });
    assert_eq!(svc.rebuilds(), builds);
    assert!(found(&svc, "staging").is_empty());
}

#[test]
fn planned_update_keeps_a_healthy_live_reader() {
    let (_, cache, _tmp) = temp_cache("timed-live");
    let fs = FakeFs::new();
    fs.insert_many(r"C:\", 1);
    let journal = FakeJournal::new(6);
    let mut options = timed(&cache, &journal);
    options.update.realtime = true;
    let svc = IndexService::start(fs, options, || {});
    wait("live index", || ready(&svc) && svc.status().live);
    svc.shared.request_build(Rebuild::Planned);
    wait("scheduled check", || ready(&svc));
    assert_eq!(svc.rebuilds(), 1);
    assert_eq!(journal.readers(), 1);
    assert_eq!(journal.follow_calls(), 1);
}

#[test]
fn manual_policy_leaves_the_journal_alone_until_a_rebuild() {
    let (_, cache, _tmp) = temp_cache("manual-journal");
    let fs = FakeFs::new();
    fs.insert_many(r"C:\", 1);
    let journal = FakeJournal::new(6);
    let mut options = timed(&cache, &journal);
    options.update.schedule = ScanSchedule::Never;
    let svc = IndexService::start(fs, options, || {});
    wait("waiting for manual rebuild", || !svc.status().busy);
    assert!(svc.status().count.is_none());
    assert_eq!(journal.list_calls(), 0);
    svc.rebuild();
    wait("manual rebuild", || ready(&svc));
    assert_eq!(journal.list_calls(), 1);
    assert_eq!(journal.follow_calls(), 0);
}

#[test]
fn journal_catches_up_on_changes_made_while_closed() {
    let (_, cache, _tmp) = temp_cache("catchup");
    let me = Path::new(r"C:\Users\me");
    let fs = FakeFs::new();
    fs.insert_dir(
        me,
        vec![Entry::new("report.docx", EntryKind::File, 1, None, 0)],
    );
    let journal = FakeJournal::new(7);
    {
        let svc = IndexService::start(
            Arc::clone(&fs) as Arc<dyn Fs>,
            journal_opts(&cache, &journal),
            || {},
        );
        wait("first build", || ready(&svc));
        wait("journal caught up", || svc.status().live);
        assert_eq!(fs.watcher_count(Path::new(r"C:\")), 0, "journal, no watch");
    }
    // While Iris is closed: add one, delete one, move a folder in.
    fs.add_file(me, "new-report.md", 1);
    journal.push(me.join("new-report.md"), false);
    fs.remove(me, "report.docx");
    journal.push(me.join("report.docx"), false);
    fs.insert_dir(
        me.join("moved"),
        vec![Entry::new("inner-report.txt", EntryKind::File, 1, None, 0)],
    );
    journal.push(me.join("moved"), true);

    let calls = fs.read_dir_calls();
    let svc = IndexService::start(
        Arc::clone(&fs) as Arc<dyn Fs>,
        journal_opts(&cache, &journal),
        || {},
    );
    wait("offline changes replayed", || {
        let f = found(&svc, "report");
        f.iter().any(|p| p.ends_with("new-report.md"))
            && f.iter().any(|p| p.ends_with("inner-report.txt"))
            && !f.iter().any(|p| p.ends_with("report.docx"))
    });
    assert!(svc.status().live);
    assert_eq!(
        fs.read_dir_calls() - calls,
        1,
        "only the moved-in folder was listed, no rewalk"
    );

    // While running: the journal delivers live.
    fs.add_file(me, "live-report.txt", 1);
    journal.push(me.join("live-report.txt"), false);
    wait("live change", || found(&svc, "live-report").len() == 1);
    drop(svc);
}

#[test]
fn only_live_journal_changes_count_toward_folder_activity() {
    let (_, cache, _tmp) = temp_cache("folder-activity");
    let folder = Path::new(r"C:\work");
    let fs = FakeFs::new();
    fs.insert_dir(
        folder,
        vec![Entry::new("report.txt", EntryKind::File, 1, None, 0)],
    );
    let journal = FakeJournal::new(7);
    {
        let service = IndexService::start(
            Arc::<FakeFs>::clone(&fs),
            journal_opts(&cache, &journal),
            || {},
        );
        wait("built and following", || {
            ready(&service) && service.status().live
        });
    }
    let path = folder.join("report.txt");
    for _ in 0..201 {
        journal.push(&path, false);
    }
    let activity = Arc::new(FolderActivity::default());
    let mut opts = journal_opts(&cache, &journal);
    opts.folder_activity = Some(Arc::clone(&activity));
    let service = IndexService::start(fs, opts, || {});
    wait("backlog replayed", || service.status().live);
    assert!(activity.frequent().is_empty());
    for _ in 0..201 {
        journal.push(&path, false);
    }
    assert_eq!(activity.frequent(), [(folder.to_owned(), 201)]);
    assert_eq!(found(&service, "report"), [path.display().to_string()]);
}

#[test]
fn journal_gaps_trigger_a_rebuild() {
    let (_, cache, _tmp) = temp_cache("gap");
    let fs = FakeFs::new();
    fs.insert_dir(
        r"C:\a",
        vec![Entry::new("old-report.txt", EntryKind::File, 1, None, 0)],
    );
    let journal = FakeJournal::new(1);
    {
        let svc = IndexService::start(
            Arc::clone(&fs) as Arc<dyn Fs>,
            journal_opts(&cache, &journal),
            || {},
        );
        wait("first build", || ready(&svc));
    }
    // Journal recreated while closed (new ID): saved position doesn't connect, so rebuild.
    journal.recreate(2);
    fs.add_file(Path::new(r"C:\a"), "unlogged-report.txt", 1);
    let svc = IndexService::start(
        Arc::clone(&fs) as Arc<dyn Fs>,
        journal_opts(&cache, &journal),
        || {},
    );
    wait("found after rebuild", || found(&svc, "unlogged").len() == 1);
    wait("following new journal", || svc.status().live);

    // Journal cleared while running: rebuild too.
    let calls = journal.follow_calls();
    fs.add_file(Path::new(r"C:\a"), "second-report.txt", 1);
    journal.recreate(3);
    wait("second rebuild", || found(&svc, "second-report").len() == 1);
    wait("journal refollowed", || journal.follow_calls() > calls);
    drop(svc);
}

/// #343: the index service going away (stopped, updated) isn't a journal gap. Following
/// starts again from the last position, which still gets the changes made meanwhile, and
/// nothing is walked again.
#[test]
fn the_service_going_away_is_followed_again_not_rebuilt() {
    let (_, cache, _tmp) = temp_cache("refollow");
    let fs = FakeFs::new();
    let a = Path::new(r"C:\a");
    fs.insert_dir(
        a,
        vec![Entry::new("old-report.txt", EntryKind::File, 1, None, 0)],
    );
    let journal = FakeJournal::new(1);
    let svc = IndexService::start(
        Arc::clone(&fs) as Arc<dyn Fs>,
        journal_opts(&cache, &journal),
        || {},
    );
    wait("first build", || ready(&svc) && svc.status().live);
    let walked = fs.read_dir_calls();
    let calls = journal.follow_calls();
    let rebuilds = svc.rebuilds();

    journal.disconnect();
    // Changed while the service is away: still in the journal.
    fs.add_file(a, "meanwhile-report.txt", 1);
    journal.push(a.join("meanwhile-report.txt"), false);
    wait("followed again", || journal.follow_calls() > calls);
    wait("the change made meanwhile", || {
        found(&svc, "meanwhile-report").len() == 1
    });
    wait("live again", || svc.status().live);
    assert_eq!(fs.read_dir_calls(), walked, "nothing walked again");
    assert_eq!(svc.rebuilds(), rebuilds, "no rebuild");
    drop(svc);
}

/// Journal gaps that keep coming back wait longer each time, up to a limit.
#[test]
fn repeated_journal_gaps_wait_longer() {
    assert_eq!(gap_wait(0), GAP_FIRST_DELAY);
    assert_eq!(gap_wait(1), GAP_BACKOFF);
    assert_eq!(gap_wait(2), GAP_BACKOFF * 2);
    assert_eq!(gap_wait(3), GAP_BACKOFF * 4);
    assert_eq!(gap_wait(50), GAP_BACKOFF_MAX);
}
