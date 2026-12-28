//! GPUI tests: file operations: copy, move, delete, undo and redo.

use super::*;

/// #845: with the menu open, Delete and Shift+Delete do nothing, as in File Explorer; the
/// menu's own D still deletes.
#[gpui::test]
#[cfg_attr(not(windows), ignore = "written with Windows paths")]
fn delete_does_nothing_while_the_menu_is_open(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\d", vec![file("a.txt", 1), file("b.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    let (view, cx) = setup(cx, Arc::clone(&fs), Arc::clone(&shell), r"C:\d");
    wait_until(cx, &view, "load", loaded(r"C:\d"));

    right_click(&view, cx, Some(0));
    cx.simulate_keystrokes("delete");
    cx.run_until_parked();
    cx.simulate_keystrokes("shift-delete");
    cx.run_until_parked();
    assert!(shell.ops().is_empty(), "{:?}", shell.ops());
    assert!(view.update(cx, |v, _| v.confirm_title().is_none()));
    assert!(view.update(cx, |v, _| v.context_menu.open.is_some()));

    cx.simulate_keystrokes("d");
    wait_shell_in(cx, "deleted with D", || !shell.ops().is_empty());
    assert_eq!(
        shell.ops(),
        [FileOp::Delete {
            paths: vec![PathBuf::from(r"C:\d\a.txt")],
            recycle: true,
        }]
    );
}

/// A paste right after a copy that isn't on the clipboard yet (slow for a server's files) waits
/// for it, instead of pasting what was copied before.
#[gpui::test]
#[cfg_attr(not(windows), ignore = "written with Windows paths")]
fn a_paste_waits_for_the_copy_before_it(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    let names = ["a.txt", "b.txt", "c.txt"];
    fs.insert_dir(r"C:\a", names.iter().map(|n| file(n, 1)).collect());
    fs.insert_dir(r"C:\b", vec![]);
    let shell = Arc::new(FakeShell::default());
    let (view, cx) = setup(cx, fs, Arc::clone(&shell), r"C:\a");
    wait_until(cx, &view, "load", loaded(r"C:\a"));

    cx.simulate_keystrokes("down ctrl-c");
    wait_shell("one on clipboard", || shell.clipboard().is_some());

    let (open, gate) = flume::bounded(0);
    *shell.clipboard_gate.lock() = Some(gate);
    cx.simulate_keystrokes("ctrl-a ctrl-c");
    view.update(cx, |v, cx| {
        v.navigate(PathBuf::from(r"C:\b"), NavKind::New, cx);
    });
    wait_until(cx, &view, "load b", loaded(r"C:\b"));
    cx.simulate_keystrokes("ctrl-v");
    cx.run_until_parked();
    assert_eq!(
        view.update(cx, |v, _| v.running.count()),
        0,
        "nothing is pasted before the copy is there"
    );
    assert!(shell.ops().is_empty());

    open.send(()).unwrap();
    wait_until(cx, &view, "paste done", |v| {
        v.running.count() == 0 && !shell.ops().is_empty()
    });
    assert_eq!(
        shell.ops(),
        [FileOp::Copy {
            sources: names.iter().map(|n| Path::new(r"C:\a").join(n)).collect(),
            dest: PathBuf::from(r"C:\b"),
        }]
    );
}

/// A folder isn't pasted into itself or a folder inside it, cut or copied, as a drop there isn't
/// offered: nothing is handed to the copy engine, the error says why, and what was cut is still
/// on the clipboard for another folder.
#[gpui::test]
#[cfg_attr(not(windows), ignore = "written with Windows paths")]
fn a_folder_is_not_pasted_into_itself(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\a", vec![dir("docs"), file("a.txt", 1)]);
    fs.insert_dir(r"C:\a\docs", vec![dir("in")]);
    fs.insert_dir(r"C:\a\docs\in", Vec::new());
    let shell = Arc::new(FakeShell::default());
    let (view, cx) = setup(cx, fs, Arc::clone(&shell), r"C:\a");
    wait_until(cx, &view, "load", loaded(r"C:\a"));
    let on_clipboard = |cut| ClipboardFiles {
        paths: [r"C:\a\a.txt", r"C:\a\docs"].map(PathBuf::from).to_vec(),
        cut,
    };
    for (cut, dest) in [(true, r"C:\a\docs\in"), (false, r"C:\a\docs")] {
        view.update(cx, |v, cx| {
            v.navigate(PathBuf::from(dest), NavKind::New, cx);
        });
        wait_until(cx, &view, dest, loaded(dest));
        *shell.clipboard.lock() = Some((on_clipboard(cut), 1));
        cx.simulate_keystrokes("ctrl-v");
        wait_until(cx, &view, "pasted or refused", |v| v.running.count() == 0);
        assert!(shell.ops().is_empty(), "{:?}", shell.ops());
        let error = view.update(cx, |v, _| v.error.take());
        let why = t!("fail.into_itself").into_owned();
        assert!(
            error
                .as_ref()
                .is_some_and(|e| e.contains("docs") && e.contains(&why)),
            "{error:?}"
        );
        assert_eq!(shell.clipboard(), Some(on_clipboard(cut)));
    }
}

/// Filtering drops the items it hides from the selection, so the selection bar counts only what's
/// on screen and Delete can never reach an item the user can't see.
#[gpui::test]
fn delete_after_filtering_never_hits_hidden_items(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    let dir_path = Path::new(r"C:\s");
    fs.insert_dir(
        dir_path,
        vec![
            file("alpha.txt", 1),
            file("beta.txt", 1),
            file("gamma.txt", 1),
        ],
    );
    let shell = Arc::new(FakeShell::default());
    let (view, cx) = setup(cx, fs, Arc::clone(&shell), r"C:\s");
    wait_until(cx, &view, "load", loaded(r"C:\s"));

    // beta selected, then a filter that hides it: nothing is selected any more and Delete does
    // nothing.
    cx.simulate_keystrokes("down down");
    assert_eq!(view.update(cx, |v, _| selected_names(v)), ["beta.txt"]);
    // FocusFilter opens the address dropdown in Iris. Exercise the list filter itself.
    view.update(cx, |v, cx| v.filter_list_for_test("gamma", cx));
    view.update(cx, |v, _| {
        assert_eq!(view_names(v), ["gamma.txt"]);
        assert!(v.selection.is_empty(), "hidden beta still selected");
        assert_eq!(v.selection.cursor(), None, "cursor still on hidden beta");
    });
    cx.dispatch_action(DeleteFiles);
    cx.run_until_parked();
    assert!(shell.ops().is_empty(), "deleted a hidden item");

    // Clearing the filter doesn't bring the dropped selection back.
    view.update(cx, |v, cx| v.filter_list_for_test("", cx));
    view.update(cx, |v, _| {
        assert_eq!(view_names(v).len(), 3);
        assert!(v.selection.is_empty());
    });

    // alpha and beta selected, filter keeps only alpha: Delete takes alpha alone.
    cx.simulate_keystrokes("home shift-down");
    assert_eq!(
        view.update(cx, |v, _| selected_names(v)),
        ["alpha.txt", "beta.txt"]
    );
    view.update(cx, |v, cx| v.filter_list_for_test("alp", cx));
    assert_eq!(view.update(cx, |v, _| v.selection.len()), 1);
    cx.dispatch_action(DeleteFiles);
    wait_until(cx, &view, "delete runs", |_| !shell.ops().is_empty());
    assert_eq!(
        shell.ops(),
        [FileOp::Delete {
            paths: vec![PathBuf::from(r"C:\s\alpha.txt")],
            recycle: true,
        }]
    );
}

#[gpui::test]
fn copy_cut_paste_through_clipboard(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(
        r"C:\a",
        vec![file("a.txt", 1), file("b.txt", 1), file("c.txt", 1)],
    );
    fs.insert_dir(r"C:\b", vec![]);
    let shell = Arc::new(FakeShell::default());
    let (view, cx) = setup(cx, fs, Arc::clone(&shell), r"C:\a");
    wait_until(cx, &view, "load", loaded(r"C:\a"));

    cx.simulate_keystrokes("down shift-down ctrl-c");
    wait_shell("put on clipboard", || shell.clipboard().is_some());
    assert_eq!(
        shell.clipboard(),
        Some(ClipboardFiles {
            paths: vec![PathBuf::from(r"C:\a\a.txt"), PathBuf::from(r"C:\a\b.txt")],
            cut: false,
        })
    );
    // Copying to the clipboard is quiet: nothing to look at, so no toast.
    cx.run_until_parked();
    assert_eq!(view.update(cx, |v, _| v.notice.text.clone()), None);

    view.update(cx, |v, cx| {
        v.navigate(PathBuf::from(r"C:\b"), NavKind::New, cx);
    });
    wait_until(cx, &view, "load b", loaded(r"C:\b"));
    cx.simulate_keystrokes("ctrl-v");
    wait_until(cx, &view, "paste done", |v| {
        v.running.count() == 0 && !shell.ops().is_empty()
    });
    assert_eq!(
        shell.ops(),
        [FileOp::Copy {
            sources: vec![PathBuf::from(r"C:\a\a.txt"), PathBuf::from(r"C:\a\b.txt")],
            dest: PathBuf::from(r"C:\b"),
        }]
    );
    // Pasted items get selected once the watcher reports them.
    view.update(cx, |v, _| {
        assert!(v.selection.contains("a.txt") && v.selection.contains("b.txt"));
    });

    // Cut: sources drawn translucent; clipboard cleared after paste.
    cx.simulate_keystrokes("alt-left");
    wait_until(cx, &view, "back to a", loaded(r"C:\a"));
    cx.simulate_keystrokes("end ctrl-x");
    wait_shell("cut", || shell.clipboard().is_some_and(|c| c.cut));
    // The clipboard is written on its own thread; the faded marks follow once it reports back.
    let names: Vec<Arc<str>> = ["b.txt", "c.txt"].map(Arc::from).to_vec();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        cx.run_until_parked();
        if view.update(cx, |v, cx| v.cut_flags(&names, cx)) == [false, true] {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for the cut marks"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    cx.simulate_keystrokes("alt-right");
    wait_until(cx, &view, "to b", loaded(r"C:\b"));
    cx.simulate_keystrokes("ctrl-v");
    wait_until(cx, &view, "move done", |_| shell.ops().len() == 2);
    wait_shell("clipboard cleared", || shell.clipboard().is_none());
    assert_eq!(
        shell.ops()[1],
        FileOp::Move {
            sources: vec![PathBuf::from(r"C:\a\c.txt")],
            dest: PathBuf::from(r"C:\b"),
        }
    );
}

#[gpui::test]
fn delete_recycles_and_selects_next(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    let dir_path = Path::new(r"C:\d");
    fs.insert_dir(
        dir_path,
        vec![file("a.txt", 1), file("b.txt", 1), file("c.txt", 1)],
    );
    let shell = Arc::new(FakeShell::default());
    apply_to_fake_fs(&fs, &shell);
    let (view, cx) = setup(cx, Arc::clone(&fs), Arc::clone(&shell), r"C:\d");
    wait_until(cx, &view, "load", loaded(r"C:\d"));
    wait_watcher(&fs, dir_path);

    cx.simulate_keystrokes("down down delete");
    wait_until(cx, &view, "next item selected after delete", |v| {
        names(v) == ["a.txt", "c.txt"] && selected_name(v).as_deref() == Some("c.txt")
    });
    assert_eq!(
        shell.ops(),
        [FileOp::Delete {
            paths: vec![PathBuf::from(r"C:\d\b.txt")],
            recycle: true,
        }]
    );
    // Permanent delete always asks; Esc does nothing.
    cx.simulate_keystrokes("shift-delete");
    view.update(cx, |v, _| {
        assert_eq!(
            v.confirm_title().as_deref(),
            Some(&*t!("recycle.confirm_purge_title"))
        );
    });
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(shell.ops().len(), 1);
    view.update(cx, |v, _| assert_eq!(names(v), ["a.txt", "c.txt"]));
    cx.simulate_keystrokes("shift-delete enter");
    wait_until(cx, &view, "permanent delete", |v| names(v) == ["a.txt"]);
    assert!(matches!(
        shell.ops()[1],
        FileOp::Delete { recycle: false, .. }
    ));
}

/// A delete where one item is open in another program: the rest go, the toast names the file and
/// the program, only what went can be undone, and Retry (toast and operation center) tries just
/// the failed item again.
#[gpui::test]
fn failed_delete_names_the_program_and_retries_only_what_failed(cx: &mut TestAppContext) {
    use crate::shell::{Holder, PutBack, Undo};
    let fs = FakeFs::new();
    let dir_path = Path::new(r"C:\fd");
    fs.insert_dir(
        dir_path,
        vec![file("a.txt", 1), file("c.txt", 1), file("locked.docx", 1)],
    );
    let shell = Arc::new(FakeShell::default());
    apply_to_fake_fs(&fs, &shell);
    let locked = PathBuf::from(r"C:\fd\locked.docx");
    shell.fail_delete.lock().push((
        locked.clone(),
        FailReason::InUse,
        vec![Holder {
            app: "Microsoft Word".into(),
            pid: 4242,
        }],
    ));
    let (view, cx) = setup(cx, Arc::clone(&fs), Arc::clone(&shell), r"C:\fd");
    wait_until(cx, &view, "load", loaded(r"C:\fd"));
    wait_watcher(&fs, dir_path);

    cx.simulate_keystrokes("ctrl-a delete");
    wait_until(cx, &view, "partial delete", |v| {
        v.running.count() == 0 && v.error.is_some() && names(v) == ["locked.docx"]
    });
    let retry = FileOp::Delete {
        paths: vec![locked],
        recycle: true,
    };
    view.update(cx, |v, _| {
        let error = v.error.clone().unwrap();
        let reason = t!(
            "fail.in_use_by",
            name = "locked.docx",
            apps = t!("fail.app_pid", app = "Microsoft Word", pid = 4242)
        );
        assert!(error.contains(&*reason), "{error}");
        assert!(error.contains(&*t!("fail.hint_close")), "{error}");
        assert_eq!(
            v.error_action,
            Some(crate::explorer::ErrorAction::RetryOp(Box::new(
                retry.clone()
            )))
        );
        // The failed item stays selected, so it can be acted on again.
        assert_eq!(selected_names(v), ["locked.docx"]);
    });
    let job = cx.update(|_, cx| {
        let job = crate::op_center::OpCenter::jobs(cx).last().unwrap();
        (
            matches!(job.state, crate::op_center::JobState::Failed(_)),
            job.retry.clone(),
            job.undo.is_some(),
        )
    });
    assert_eq!(
        job,
        (true, Some(retry.clone()), true),
        "failed, retry, undo"
    );

    // Closed in Word: Retry deletes it.
    shell.fail_delete.lock().clear();
    cx.update(|window, cx| view.update(cx, |v, cx| v.run_error_action(window, cx)));
    wait_until(cx, &view, "retried", |v| {
        v.running.count() == 0 && names(v).is_empty()
    });
    assert_eq!(shell.ops().last(), Some(&retry));
    view.update(cx, |v, _| {
        assert_eq!(v.error, None);
        assert_eq!(v.notice.text.as_deref(), Some(&*tn!("notice.recycled", 1)));
    });

    // Undo goes back one step at a time: the retried file, then exactly the two that went the
    // first time (not the one that failed).
    cx.simulate_keystrokes("ctrl-z");
    wait_until(cx, &view, "undo retry", |_| shell.undone.lock().len() == 1);
    cx.simulate_keystrokes("ctrl-z");
    wait_until(cx, &view, "undo first", |_| shell.undone.lock().len() == 2);
    let put_back = |name: &str| PutBack {
        now: format!(r"C:\$Recycle.Bin\{name}"),
        parent: PathBuf::from(r"C:\fd"),
        name: name.into(),
    };
    assert_eq!(
        *shell.undone.lock(),
        [
            Undo::PutBack(vec![put_back("locked.docx")]),
            Undo::PutBack(vec![put_back("a.txt"), put_back("c.txt")]),
        ]
    );
}

/// While a confirmation is open, nothing behind it can be clicked: a click on another file
/// neither selects it nor closes the dialog's question about the first one (#368).
#[gpui::test]
fn a_confirmation_blocks_the_list_behind_it(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\cv", vec![file("a.txt", 1), file("b.txt", 1)]);
    let (view, cx) = setup(cx, Arc::clone(&fs), Arc::default(), r"C:\cv");
    wait_until(cx, &view, "load", loaded(r"C:\cv"));
    cx.run_until_parked();
    let b = cx.debug_bounds("name:b.txt").expect("b.txt is drawn");
    cx.simulate_keystrokes("home shift-delete");
    cx.run_until_parked();
    assert!(view.update(cx, |v, _| v.confirm_title().is_some()), "asks");
    // A click outside the dialog cancels it, and that is all it does.
    cx.simulate_click(b.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    view.update(cx, |v, _| {
        assert!(v.confirm_title().is_none(), "cancelled");
        assert_eq!(selected_names(v), ["a.txt"], "the list behind never saw it");
    });
}

/// Items on a drive without a Recycle Bin are never deleted silently: Iris asks like a
/// permanent delete and says why. (Items on other drives still go to the Recycle Bin; see
/// `split_by_recycle_bin` in `explorer/ops.rs`.)
#[gpui::test]
fn deleting_where_there_is_no_recycle_bin_asks_first(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    let dir_path = Path::new(r"C:\nb");
    fs.insert_dir(dir_path, vec![file("a.txt", 1), file("b.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    apply_to_fake_fs(&fs, &shell);
    shell.no_bin.lock().push(PathBuf::from(r"C:\"));
    let (view, cx) = setup(cx, Arc::clone(&fs), Arc::clone(&shell), r"C:\nb");
    wait_until(cx, &view, "load", loaded(r"C:\nb"));
    wait_watcher(&fs, dir_path);

    cx.simulate_keystrokes("ctrl-a delete");
    cx.run_until_parked();
    assert!(shell.ops().is_empty(), "nothing happens before confirming");
    view.update(cx, |v, _| {
        assert_eq!(
            v.confirm_title().as_deref(),
            Some(&*t!("recycle.confirm_purge_title"))
        );
        let body = v.confirm_body().unwrap();
        assert!(
            body.contains(&*t!("confirm.no_bin_many", count = "2")),
            "{body}"
        );
        assert!(!body.contains(&*tn!("confirm.no_bin_others", 1)), "{body}");
    });
    cx.simulate_keystrokes("y");
    wait_until(cx, &view, "both deleted", |v| {
        v.running.count() == 0 && names(v).is_empty()
    });
    let mut ops = shell.ops();
    for op in &mut ops {
        if let FileOp::Delete { paths, .. } = op {
            paths.sort();
        }
    }
    assert_eq!(
        ops,
        [FileOp::Delete {
            paths: vec![PathBuf::from(r"C:\nb\a.txt"), PathBuf::from(r"C:\nb\b.txt"),],
            recycle: false,
        }]
    );
}

/// The subfolder search doesn't watch for changes: a hit deleted from the results leaves them
/// at once and stays out while the query is refined.
#[gpui::test]
fn deleting_a_search_hit_removes_it_from_the_results(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\sr", vec![dir("docs"), file("report_a.txt", 1)]);
    fs.insert_dir(r"C:\sr\docs", vec![file("report_b.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    apply_to_fake_fs(&fs, &shell);
    let (view, cx) = setup(cx, Arc::clone(&fs), Arc::clone(&shell), r"C:\sr");
    wait_until(cx, &view, "load", loaded(r"C:\sr"));
    super::search::enable_fake_index(fs, cx);
    cx.dispatch_action(FocusSearch);
    cx.simulate_input("report");
    cx.simulate_keystrokes("enter");
    wait_until(cx, &view, "search results", |v| final_hits(v).len() == 2);
    let first = view.update(cx, |v, _| final_hits(v)[0].clone());
    view.update(cx, |v, cx| v.select_index(0, cx));
    cx.dispatch_action(DeleteFiles);
    wait_until(cx, &view, "hit removed", |v| {
        v.running.count() == 0 && final_hits(v).len() == 1
    });
    assert_eq!(
        shell.ops(),
        [FileOp::Delete {
            paths: vec![Path::new(r"C:\sr").join(&first)],
            recycle: true,
        }]
    );
    let left = view.update(cx, |v, _| final_hits(v));
    assert!(!left.contains(&first), "{left:?}");
    // Refining the query reuses the walk; the deleted hit doesn't come back.
    cx.dispatch_action(FocusSearch);
    cx.simulate_input("report_");
    cx.simulate_keystrokes("enter");
    wait_until(cx, &view, "requery", |v| final_hits(v).len() == 1);
    assert_eq!(view.update(cx, |v, _| final_hits(v)), left);
}

#[gpui::test]
fn ctrl_z_undoes_the_last_file_op_but_not_in_text_boxes(cx: &mut TestAppContext) {
    use crate::shell::{PutBack, Undo};
    let fs = FakeFs::new();
    let dir_path = Path::new(r"C:\u");
    fs.insert_dir(dir_path, vec![file("a.txt", 1), file("b.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    apply_to_fake_fs(&fs, &shell);
    let (view, cx) = setup(cx, Arc::clone(&fs), Arc::clone(&shell), r"C:\u");
    wait_until(cx, &view, "load", loaded(r"C:\u"));
    wait_watcher(&fs, dir_path);

    cx.simulate_keystrokes("down down delete");
    wait_until(cx, &view, "delete", |v| {
        names(v) == ["a.txt"] && v.running.count() == 0
    });

    // Ctrl+Z in the filter box belongs to the input and doesn't undo file operations.
    cx.simulate_keystrokes("ctrl-f ctrl-z");
    cx.run_until_parked();
    assert!(shell.undone.lock().is_empty());

    cx.simulate_keystrokes("escape ctrl-z");
    wait_until(cx, &view, "undo", |v| {
        v.running.count() == 0 && !shell.undone.lock().is_empty()
    });
    assert_eq!(
        *shell.undone.lock(),
        [Undo::PutBack(vec![PutBack {
            now: r"C:\$Recycle.Bin\b.txt".into(),
            parent: PathBuf::from(r"C:\u"),
            name: "b.txt".into(),
        }])]
    );
    // A finished undo says nothing: it is in the operation center.
    view.update(cx, |v, _| assert_eq!(v.notice.text, None));
    // Undo is listed in the progress center too.
    let undo = t!("op.undo");
    let jobs = finished_jobs(cx);
    assert!(
        jobs.iter()
            .any(|(title, done)| title.contains(&*undo) && title.contains("b.txt") && *done),
        "{jobs:?}"
    );

    // Nothing left to undo.
    cx.simulate_keystrokes("ctrl-z");
    cx.run_until_parked();
    assert_eq!(shell.undone.lock().len(), 1);
    view.update(cx, |v, _| {
        assert_eq!(v.notice.text.as_deref(), Some(&*t!("undo.nothing")));
    });
}

/// Recycling says where the items went, with an Undo that undoes exactly that operation even
/// after something newer happened. The progress center says the same and offers Undo too.
#[gpui::test]
fn recycling_offers_undo_on_the_notice_and_in_the_progress_center(cx: &mut TestAppContext) {
    use crate::shell::{PutBack, Undo};
    let fs = FakeFs::new();
    let dir_path = Path::new(r"C:\rb");
    fs.insert_dir(dir_path, vec![file("a.txt", 1), file("b.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    apply_to_fake_fs(&fs, &shell);
    let (view, cx) = setup(cx, Arc::clone(&fs), Arc::clone(&shell), r"C:\rb");
    wait_until(cx, &view, "load", loaded(r"C:\rb"));
    wait_watcher(&fs, dir_path);

    cx.simulate_keystrokes("down down delete");
    wait_until(cx, &view, "recycle", |v| {
        names(v) == ["a.txt"] && v.running.count() == 0 && v.notice.text.is_some()
    });
    let undo_id = view.update(cx, |v, _| {
        assert_eq!(v.notice.text.as_deref(), Some(&*tn!("notice.recycled", 1)));
        let (text, id) = v.notice.undo.clone().expect("the notice offers Undo");
        assert_eq!(Some(text), v.notice.text.clone());
        id
    });
    // Listed as moved to the Recycle Bin, not deleted, with the same undo.
    let job = cx.update(|_, cx| {
        crate::op_center::OpCenter::jobs(cx)
            .iter()
            .map(|j| (j.title(), j.undo))
            .next_back()
            .unwrap()
    });
    assert_eq!(
        job,
        (
            t!("ops.recycle_one", name = "b.txt").into_owned(),
            Some(undo_id)
        )
    );

    // Something newer happens: the notice's Undo still puts back the recycled file.
    cx.simulate_keystrokes("f2");
    cx.simulate_input("c");
    cx.simulate_keystrokes("enter");
    wait_shell("rename", || shell.ops().len() == 2);
    wait_until(cx, &view, "rename recorded", |v| v.running.count() == 0);
    view.update(cx, |v, cx| v.undo_op(undo_id, cx));
    wait_until(cx, &view, "undo", |v| {
        v.running.count() == 0 && v.notice.text.as_deref() != Some(&*tn!("notice.recycled", 1))
    });
    assert_eq!(
        *shell.undone.lock(),
        [Undo::PutBack(vec![PutBack {
            now: r"C:\$Recycle.Bin\b.txt".into(),
            parent: PathBuf::from(r"C:\rb"),
            name: "b.txt".into(),
        }])]
    );
    // Undone: no longer offered, and Ctrl+Z now undoes the rename.
    assert!(!cx.update(|_, cx| crate::explorer::UndoHistory::has(cx, undo_id)));
    assert_eq!(
        cx.update(|_, cx| crate::explorer::UndoHistory::last(cx).map(|e| e.verb)),
        Some("op.rename")
    );
}

/// Ctrl+D recycles like Delete, as in File Explorer.
#[gpui::test]
fn ctrl_d_recycles_like_delete(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    let dir_path = Path::new(r"C:\k");
    fs.insert_dir(dir_path, vec![file("a.txt", 1), file("b.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    apply_to_fake_fs(&fs, &shell);
    let (view, cx) = setup(cx, Arc::clone(&fs), Arc::clone(&shell), r"C:\k");
    wait_until(cx, &view, "load", loaded(r"C:\k"));
    wait_watcher(&fs, dir_path);
    cx.simulate_keystrokes("down ctrl-d");
    wait_until(cx, &view, "recycled", |v| names(v) == ["b.txt"]);
}

#[gpui::test]
fn asks_before_recycling_and_before_changing_extensions(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    let dir_path = Path::new(r"C:\k");
    fs.insert_dir(dir_path, vec![file("a.txt", 1), file("report.docx", 1)]);
    let shell = Arc::new(FakeShell::default());
    apply_to_fake_fs(&fs, &shell);
    let (view, cx) = setup(cx, Arc::clone(&fs), Arc::clone(&shell), r"C:\k");
    wait_until(cx, &view, "load", loaded(r"C:\k"));
    wait_watcher(&fs, dir_path);

    // Default: recycling doesn't ask.
    cx.update(|_, cx| {
        crate::settings::SettingsStore::global(cx)
            .update(cx, |s, cx| s.update(|st| st.confirm_recycle = true, cx));
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("down delete");
    view.update(cx, |v, _| {
        assert_eq!(
            v.confirm_title().as_deref(),
            Some(&*t!("confirm.recycle_title"))
        );
    });
    assert!(shell.ops().is_empty(), "nothing deleted before confirming");
    cx.simulate_keystrokes("enter");
    wait_until(cx, &view, "deleted after confirming", |v| {
        names(v) == ["report.docx"]
    });
    assert!(view.update(cx, |v, _| v.confirm_title().is_none()));

    // Changing the extension asks first; Esc keeps it.
    // F2 selects only the stem; select all before typing to change the extension.
    cx.simulate_keystrokes("home f2 ctrl-a");
    cx.simulate_input("report.pdf");
    cx.simulate_keystrokes("enter");
    view.update(cx, |v, _| {
        assert_eq!(
            v.confirm_title().as_deref(),
            Some(&*t!("confirm.ext_title"))
        );
    });
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(shell.ops().len(), 1, "cancelled: nothing renamed");
    // Changing only the stem doesn't ask.
    cx.simulate_keystrokes("f2 ctrl-a");
    cx.simulate_input("new-report.docx");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(view.update(cx, |v, _| v.confirm_title().is_none()));
    // The rename is sent from a background thread; wait for it to be recorded.
    wait_shell("rename", || {
        shell.ops().last().is_some_and(
            |op| matches!(op, FileOp::Rename { new_name, .. } if new_name == "new-report.docx"),
        )
    });
}

/// Sidebar disk capacity is refreshed after file operations. Network drives are skipped.
#[gpui::test]
fn disk_space_updates_after_file_operations(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\d", vec![file("a.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    apply_to_fake_fs(&fs, &shell);
    shell.extra_places.lock().extend([
        Place {
            label: "Local Disk (C:)".into(),
            path: PathBuf::from(r"C:\"),
            kind: PlaceKind::Drive {
                remote: false,
                locked: false,
                space: Some((10, 100)),
            },
        },
        Place {
            label: "Network Drive (X:)".into(),
            path: PathBuf::from(r"X:\"),
            kind: PlaceKind::Drive {
                remote: true,
                locked: false,
                space: None,
            },
        },
    ]);
    let (view, cx) = setup(cx, fs, Arc::clone(&shell), r"C:\d");
    wait_until(cx, &view, "load", |v| {
        loaded(r"C:\d")(v) && v.places.len() > 2
    });
    shell.disk_free.lock().extend([
        (PathBuf::from(r"C:\"), (60, 100)),
        (PathBuf::from(r"X:\"), (1, 2)),
    ]);
    right_click(&view, cx, None);
    run_command(&view, cx, MenuCommand::NewFolder);
    let space = |v: &Explorer, root: &str| {
        v.places
            .iter()
            .find(|p| p.path == Path::new(root))
            .map(|p| p.kind)
    };
    wait_until(cx, &view, "disk space updated", |v| {
        space(v, r"C:\")
            == Some(PlaceKind::Drive {
                remote: false,
                locked: false,
                space: Some((60, 100)),
            })
    });
    assert_eq!(
        view.update(cx, |v, _| space(v, r"X:\")),
        Some(PlaceKind::Drive {
            remote: true,
            locked: false,
            space: None
        }),
        "network drives are not queried"
    );
}

/// Extraction writes to a real disk, so the FakeFs folder here is a real temp folder under %TEMP%.
#[gpui::test]
fn extract_zip_from_context_menu(cx: &mut TestAppContext) {
    use std::io::Write as _;
    let tmp_dir = tempfile::tempdir().unwrap();
    let sandbox = tmp_dir.path().to_path_buf();
    let zip_path = sandbox.join("album.zip");
    {
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&zip_path).unwrap());
        let opts = zip::write::SimpleFileOptions::default();
        zip.start_file("2026/photo.txt", opts).unwrap();
        zip.write_all(b"one").unwrap();
        zip.start_file("readme.txt", opts).unwrap();
        zip.write_all(b"two").unwrap();
        zip.finish().unwrap();
    }
    let fs = FakeFs::new();
    let dir_str = sandbox.to_string_lossy().into_owned();
    fs.insert_dir(&sandbox, vec![file("album.zip", 100)]);
    let (view, cx) = setup(cx, fs, Arc::default(), &dir_str);
    let sb = sandbox.clone();
    wait_until(cx, &view, "load", move |v| {
        v.current_path() == Some(sb.as_path()) && v.model.as_ref().is_some_and(|m| m.complete)
    });

    right_click(&view, cx, Some(0));
    run_command(&view, cx, MenuCommand::ExtractToFolder);
    wait_until(cx, &view, "extract done", |v| {
        v.archives.jobs.is_empty() && v.selection.contains("album")
    });
    // A clean extraction says nothing; it is in the operation center.
    assert_eq!(view.update(cx, |v, _| v.notice.text.clone()), None);
    // The progress center has a finished extraction.
    let jobs = finished_jobs(cx);
    assert!(
        jobs.iter()
            .any(|(title, done)| title.contains(&*t!("op.extract"))
                && title.contains("album.zip")
                && *done),
        "{jobs:?}"
    );
    assert_eq!(
        std::fs::read_to_string(sandbox.join("album").join("2026").join("photo.txt")).unwrap(),
        "one"
    );
    assert!(
        view.update(cx, |v, _| v.selection.contains("album")),
        "extracted folder should be selected"
    );

    // Extract here again, skip a conflicting file and commit the other item.
    std::fs::write(sandbox.join("readme.txt"), "user").unwrap();
    let skipped = before_mark(&t!("extract.skipped_existing_other", count = MARK));
    right_click(&view, cx, Some(0));
    run_command(&view, cx, MenuCommand::ExtractHere);
    wait_until(cx, &view, "asks before replacing", |v| {
        v.conflict_rows().is_some()
    });
    assert_eq!(
        std::fs::read_to_string(sandbox.join("readme.txt")).unwrap(),
        "user"
    );
    cx.simulate_keystrokes("ctrl-3 enter");
    wait_until(cx, &view, "extract here", |v| {
        v.archives.jobs.is_empty()
            && v.notice
                .text
                .as_deref()
                .is_some_and(|n| n.contains(skipped.as_str()))
    });
    assert_eq!(
        std::fs::read_to_string(sandbox.join("2026/photo.txt")).unwrap(),
        "one"
    );
    assert_eq!(
        std::fs::read_to_string(sandbox.join("readme.txt")).unwrap(),
        "user"
    );
}

#[test]
fn shortcut_names_follow_windows_and_never_overwrite() {
    let label = |name: &str| format!("{name} - Shortcut");
    let first = crate::shell::shortcut_path_named(
        Path::new(r"C:\x\notes.txt"),
        Path::new(r"C:\d"),
        label,
        |_| false,
    );
    assert_eq!(first, PathBuf::from(r"C:\d\notes.txt - Shortcut.lnk"));
    let second = crate::shell::shortcut_path_named(
        Path::new(r"C:\x\notes.txt"),
        Path::new(r"C:\d"),
        label,
        |p| p == first,
    );
    assert!(second.to_string_lossy().ends_with(" (2).lnk"), "{second:?}");
    let drive =
        crate::shell::shortcut_path_named(Path::new(r"D:\"), Path::new(r"C:\d"), label, |_| false);
    assert!(
        drive
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("D "),
        "{drive:?}"
    );
}

/// "Move to new folder": creates a uniquely named folder, moves the selection into it, then starts
/// renaming it.
#[gpui::test]
fn move_to_new_folder_uses_the_directory_actually_created_after_a_collision(
    cx: &mut TestAppContext,
) {
    let fs = FakeFs::new();
    let parent = Path::new(r"C:\move-late");
    fs.insert_dir(parent, vec![file("a.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    let first = t!("ops.new_folder_name").into_owned();
    let second = format!("{first} (2)");
    shell.occupied.lock().push(parent.join(&first));
    apply_to_fake_fs(&fs, &shell);
    let (view, cx) = setup(cx, Arc::clone(&fs), Arc::clone(&shell), r"C:\move-late");
    wait_until(cx, &view, "load", loaded(r"C:\move-late"));
    wait_watcher(&fs, parent);
    right_click(&view, cx, Some(0));
    run_command(&view, cx, MenuCommand::MoveToNewFolder);
    wait_until(cx, &view, "editing actual destination", |v| {
        v.renaming.as_ref().is_some_and(|r| *r.name == second)
    });
    assert_eq!(
        shell.ops(),
        [
            FileOp::NewFolder {
                parent: parent.to_owned(),
                name: first
            },
            FileOp::NewFolder {
                parent: parent.to_owned(),
                name: second.clone()
            },
            FileOp::Move {
                sources: vec![parent.join("a.txt")],
                dest: parent.join(second)
            },
        ]
    );
}

#[gpui::test]
fn move_selection_into_a_new_folder(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    let dir_path = Path::new(r"C:\m");
    let new_folder = t!("ops.new_folder_name").into_owned();
    let second = format!("{new_folder} (2)");
    fs.insert_dir(
        dir_path,
        vec![dir(&new_folder), file("a.txt", 1), file("b.txt", 1)],
    );
    let shell = Arc::new(FakeShell::default());
    apply_to_fake_fs(&fs, &shell);
    let (view, cx) = setup(cx, Arc::clone(&fs), Arc::clone(&shell), r"C:\m");
    wait_until(cx, &view, "load", loaded(r"C:\m"));
    wait_watcher(&fs, dir_path);
    // New folder, a.txt, b.txt: select a and b.
    cx.simulate_keystrokes("down down shift-down");
    right_click(&view, cx, Some(2));
    run_command(&view, cx, MenuCommand::MoveToNewFolder);
    wait_until(cx, &view, "new folder appears in rename mode", |v| {
        v.renaming
            .as_ref()
            .is_some_and(|r| &*r.name == second.as_str())
    });
    assert_eq!(
        shell.ops(),
        [
            FileOp::NewFolder {
                parent: PathBuf::from(r"C:\m"),
                name: second.clone(),
            },
            FileOp::Move {
                sources: vec![PathBuf::from(r"C:\m\a.txt"), PathBuf::from(r"C:\m\b.txt")],
                dest: dir_path.join(&second),
            },
        ]
    );
}

/// Ctrl+Y and Ctrl+Shift+Z redo what Ctrl+Z undid, the progress center offers Redo on the undo,
/// and a new operation clears what could be redone.
#[gpui::test]
fn ctrl_y_redoes_the_last_undo_until_something_new_happens(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    let dir_path = Path::new(r"C:\redo");
    fs.insert_dir(dir_path, vec![file("a.txt", 1), file("b.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    apply_to_fake_fs(&fs, &shell);
    let (view, cx) = setup(cx, Arc::clone(&fs), Arc::clone(&shell), r"C:\redo");
    wait_until(cx, &view, "load", loaded(r"C:\redo"));
    wait_watcher(&fs, dir_path);
    let recycle_b = FileOp::Delete {
        paths: vec![PathBuf::from(r"C:\redo\b.txt")],
        recycle: true,
    };

    // Nothing undone yet: nothing to redo.
    cx.simulate_keystrokes("ctrl-y");
    cx.run_until_parked();
    view.update(cx, |v, _| {
        assert_eq!(v.notice.text.as_deref(), Some(&*t!("redo.nothing")));
    });

    cx.simulate_keystrokes("down down delete");
    wait_until(cx, &view, "recycle", |v| {
        v.running.count() == 0 && names(v) == ["a.txt"]
    });
    cx.simulate_keystrokes("ctrl-z");
    wait_shell("undo", || shell.undone.lock().len() == 1);
    wait_until(cx, &view, "undo done", |v| v.running.count() == 0);
    // The finished undo offers Redo in the progress center.
    let redo_offered = cx.update(|_, cx| {
        crate::op_center::OpCenter::jobs(cx)
            .last()
            .and_then(|j| j.redo)
            .is_some_and(|id| crate::explorer::RedoStack::has(cx, id))
    });
    assert!(redo_offered);

    // Ctrl+Y recycles b.txt again (only what the original operation did).
    cx.simulate_keystrokes("ctrl-y");
    wait_shell("redo", || shell.ops().len() == 2);
    wait_until(cx, &view, "redo done", |v| v.running.count() == 0);
    assert_eq!(shell.ops(), [recycle_b.clone(), recycle_b]);
    // A finished redo says nothing: it is in the operation center.
    view.update(cx, |v, _| assert_eq!(v.notice.text, None));
    // The redo is itself undoable, and Ctrl+Shift+Z redoes again after that.
    cx.simulate_keystrokes("ctrl-z");
    wait_shell("second undo", || shell.undone.lock().len() == 2);
    wait_until(cx, &view, "second undo done", |v| v.running.count() == 0);
    cx.simulate_keystrokes("ctrl-shift-z");
    wait_shell("second redo", || shell.ops().len() == 3);
    wait_until(cx, &view, "second redo done", |v| v.running.count() == 0);

    // Undo once more, then do something new: the redo is gone.
    cx.simulate_keystrokes("ctrl-z");
    wait_shell("third undo", || shell.undone.lock().len() == 3);
    wait_until(cx, &view, "third undo done", |v| v.running.count() == 0);
    assert!(cx.update(|_, cx| crate::explorer::RedoStack::last(cx).is_some()));
    cx.simulate_keystrokes("ctrl-shift-n");
    wait_shell("new file", || shell.ops().len() == 4);
    wait_until(cx, &view, "new file done", |v| v.running.count() == 0);
    assert!(cx.update(|_, cx| crate::explorer::RedoStack::last(cx).is_none()));
}

/// A rename undone and redone renames again; a cancelled move redoes only what it reached.
#[test]
fn redo_replays_what_the_operation_actually_did() {
    use crate::shell::{PutBack, Undo, redo_of};
    let rename = FileOp::Rename {
        path: PathBuf::from(r"C:\a\old.txt"),
        new_name: "new.txt".into(),
    };
    let undo = Undo::PutBack(vec![PutBack {
        now: r"C:\a\new.txt".into(),
        parent: PathBuf::from(r"C:\a"),
        name: "old.txt".into(),
    }]);
    assert_eq!(redo_of(&rename, &undo), Some(rename.clone()));

    let moved = FileOp::Move {
        sources: vec![PathBuf::from(r"C:\a\1"), PathBuf::from(r"C:\a\2")],
        dest: PathBuf::from(r"D:\b"),
    };
    let reached_one = Undo::PutBack(vec![PutBack {
        now: r"D:\b\1".into(),
        parent: PathBuf::from(r"C:\a"),
        name: "1".into(),
    }]);
    assert_eq!(
        redo_of(&moved, &reached_one),
        Some(FileOp::Move {
            sources: vec![PathBuf::from(r"C:\a\1")],
            dest: PathBuf::from(r"D:\b"),
        })
    );
    let purge = FileOp::Delete {
        paths: vec![PathBuf::from(r"C:\a\1")],
        recycle: false,
    };
    assert_eq!(
        redo_of(&purge, &reached_one),
        None,
        "permanent deletes can't be redone"
    );

    let copy = FileOp::Copy {
        sources: vec![PathBuf::from(r"C:\a\x"), PathBuf::from(r"C:\a\y")],
        dest: PathBuf::from(r"E:\"),
    };
    let copied_x = Undo::Remove(vec![PathBuf::from(r"E:\x")]);
    assert_eq!(
        redo_of(&copy, &copied_x),
        Some(FileOp::Copy {
            sources: vec![PathBuf::from(r"C:\a\x")],
            dest: PathBuf::from(r"E:\"),
        })
    );
}

/// Recycling 20,000 files, then copying them: what redoes each is worked out at once when it ends,
/// on the UI thread. It once compared every item with every other one, and held the UI thread for
/// 8 s at the end of such a recycle (an ARM PC, 12-18).
#[test]
#[cfg_attr(not(windows), ignore = "written with Windows paths")]
fn redoing_20000_items_is_worked_out_at_once() {
    use crate::shell::{PutBack, Undo, redo_of};
    const COUNT: usize = 20_000;
    let name = |i: usize| format!("note {i:05}.txt");
    let paths: Vec<PathBuf> = (0..COUNT)
        .map(|i| PathBuf::from(r"C:\a").join(name(i)))
        .collect();
    let recycle = FileOp::Delete {
        paths: paths.clone(),
        recycle: true,
    };
    // The last one wasn't reached (cancelled).
    let put_back = Undo::PutBack(
        (0..COUNT - 1)
            .map(|i| PutBack {
                now: format!(r"C:\$Recycle.Bin\S-1\$R{i:06}.txt"),
                parent: PathBuf::from(r"C:\a"),
                name: name(i),
            })
            .collect(),
    );
    let copy = FileOp::Copy {
        sources: paths.clone(),
        dest: PathBuf::from(r"D:\b"),
    };
    let made = Undo::Remove(
        (0..COUNT - 1)
            .map(|i| PathBuf::from(r"D:\b").join(name(i)))
            .collect(),
    );
    let started = Instant::now();
    let redo_recycle = redo_of(&recycle, &put_back);
    let redo_copy = redo_of(&copy, &made);
    let took = started.elapsed();
    let reached = paths[..COUNT - 1].to_vec();
    assert_eq!(
        redo_recycle,
        Some(FileOp::Delete {
            paths: reached.clone(),
            recycle: true,
        })
    );
    assert_eq!(
        redo_copy,
        Some(FileOp::Copy {
            sources: reached,
            dest: PathBuf::from(r"D:\b"),
        })
    );
    assert!(took < Duration::from_secs(1), "took {took:?}");
}

/// A WSL folder sends no change notifications (#804): Iris's own delete, rename and new folder
/// still show at once, because the list is read again when the operation finishes.
#[gpui::test]
fn operations_in_a_wsl_folder_update_the_list_without_events(cx: &mut TestAppContext) {
    let wsl = r"\\wsl.localhost\Ubuntu\home";
    let fs = FakeFs::new();
    fs.insert_dir(wsl, vec![dir("old"), dir("gone"), file("a.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    {
        // Changes the folder but sends no watch event, like the 9P share.
        let fs = Arc::clone(&fs);
        *shell.on_op.lock() = Some(Box::new(move |op| {
            let parent = Path::new(wsl);
            match op {
                FileOp::Delete { paths, .. } => {
                    for p in paths {
                        fs.remove(parent, p.file_name().unwrap().to_str().unwrap());
                    }
                }
                FileOp::Rename { path, new_name } => {
                    fs.remove(parent, path.file_name().unwrap().to_str().unwrap());
                    fs.add_entry(
                        parent,
                        Entry::new(new_name.as_str(), EntryKind::Dir, 0, None, 0),
                    );
                }
                FileOp::NewFolder { name, .. } => fs.add_entry(
                    parent,
                    Entry::new(name.as_str(), EntryKind::Dir, 0, None, 0),
                ),
                _ => {}
            }
        }));
    }
    let (view, cx) = setup(cx, Arc::clone(&fs), Arc::clone(&shell), wsl);
    wait_until(cx, &view, "load", loaded(wsl));

    view.update(cx, |v, cx| {
        v.run_op(
            FileOp::Delete {
                paths: vec![PathBuf::from(format!(r"{wsl}\gone"))],
                recycle: false,
            },
            crate::explorer::ops::OpFollowUp::default(),
            cx,
        );
    });
    wait_until(cx, &view, "permanent delete shows", |v| {
        !names(v).contains(&"gone".to_string())
    });

    view.update(cx, |v, cx| {
        v.run_op(
            FileOp::Rename {
                path: PathBuf::from(format!(r"{wsl}\old")),
                new_name: "new".into(),
            },
            crate::explorer::ops::OpFollowUp::default(),
            cx,
        );
    });
    wait_until(cx, &view, "rename shows", |v| {
        let n = names(v);
        n.contains(&"new".to_string()) && !n.contains(&"old".to_string())
    });

    view.update(cx, |v, cx| {
        v.run_op(
            FileOp::NewFolder {
                parent: PathBuf::from(wsl),
                name: "fresh".into(),
            },
            crate::explorer::ops::OpFollowUp::default(),
            cx,
        );
    });
    wait_until(cx, &view, "new folder shows", |v| {
        names(v).contains(&"fresh".to_string())
    });
}

/// Where change notifications work, a finished operation does not read the folder again: the
/// watcher shows the result (no extra work on local disks).
#[gpui::test]
fn operations_in_a_local_folder_do_not_relist(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    let here = Path::new(r"C:\w");
    fs.insert_dir(here, vec![file("a.txt", 1), file("b.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    apply_to_fake_fs(&fs, &shell);
    let (view, cx) = setup(cx, Arc::clone(&fs), Arc::clone(&shell), r"C:\w");
    wait_until(cx, &view, "load", loaded(r"C:\w"));
    wait_watcher(&fs, here);
    let reads = fs.read_dir_calls();

    view.update(cx, |v, cx| {
        v.run_op(
            FileOp::Delete {
                paths: vec![PathBuf::from(r"C:\w\b.txt")],
                recycle: false,
            },
            crate::explorer::ops::OpFollowUp::default(),
            cx,
        );
    });
    wait_until(cx, &view, "delete shows", |v| names(v) == ["a.txt"]);
    assert_eq!(fs.read_dir_calls(), reads, "the watcher did it, no relist");
}

#[gpui::test]
fn undo_of_clipboard_text_refuses_a_same_size_replacement(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path();
    let shown = folder.to_string_lossy();
    let fs = FakeFs::new();
    fs.insert_dir(folder, vec![]);
    let shell = Arc::new(FakeShell::default());
    *shell.clipboard_payload.lock() = Some(b"old".to_vec());
    let (view, cx) = setup(cx, fs, Arc::clone(&shell), &shown);
    wait_until(cx, &view, "load", loaded(&shown));
    let path = folder.join("Clipboard.txt");
    for replaced in [false, true] {
        cx.simulate_keystrokes("ctrl-v");
        wait_until(cx, &view, "paste", |v| v.running.count() == 0);
        assert_eq!(std::fs::read(&path).unwrap(), b"old");
        if replaced {
            std::fs::rename(&path, folder.join("original")).unwrap();
            std::fs::write(&path, b"new").unwrap();
        }
        cx.simulate_keystrokes("ctrl-z");
        wait_until(cx, &view, "undo", |v| v.running.count() == 0);
        assert_eq!(shell.undone.lock().len(), 1);
        if replaced {
            assert_eq!(std::fs::read(&path).unwrap(), b"new");
        } else {
            // FakeShell records rather than performing the recycle.
            std::fs::remove_file(&path).unwrap();
        }
    }
}

#[gpui::test]
fn undo_regular_paste_recycles_only_untouched_files(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let shown = dir.path().to_string_lossy();
    let fs = FakeFs::new();
    fs.insert_dir(dir.path(), vec![]);
    let shell = Arc::new(FakeShell::default());
    *shell.on_op.lock() = Some(Box::new(|op| {
        if let FileOp::Copy { sources, dest } = op {
            for source in sources {
                std::fs::copy(source, dest.join(source.file_name().unwrap())).unwrap();
            }
        }
    }));
    let source = tempfile::tempdir().unwrap();
    let (view, cx) = setup(cx, fs, Arc::clone(&shell), &shown);
    wait_until(cx, &view, "load", loaded(&shown));
    for leaf in ["one.txt", "two.txt"] {
        let src = source.path().join(leaf);
        std::fs::write(&src, b"original").unwrap();
        *shell.clipboard.lock() = Some((
            ClipboardFiles {
                paths: vec![src],
                cut: false,
            },
            42,
        ));
        cx.simulate_keystrokes("ctrl-v");
        wait_until(cx, &view, "copy", |v| v.running.count() == 0);
        let copied = dir.path().join(leaf);
        assert_eq!(std::fs::read(&copied).unwrap(), b"original");
        if leaf == "two.txt" {
            std::fs::write(&copied, b"edited").unwrap();
        }
        cx.simulate_keystrokes("ctrl-z");
        wait_until(cx, &view, "undo", |v| v.running.count() == 0);
        assert_eq!(
            *shell.undone.lock(),
            [crate::shell::Undo::Remove(vec![dir.path().join("one.txt")])]
        );
    }
}

/// File Explorer's settings name shortcuts (#2736): no suffix, or a template of one's own.
#[test]
fn shortcut_names_follow_explorers_settings() {
    let usual = |name: &str| format!("{name} - Shortcut");
    let label = |link: Option<&[u8]>, template: Option<&str>| {
        crate::shell::shortcut_label("notes.txt", link, template, usual)
    };
    assert_eq!(label(None, None), "notes.txt - Shortcut");
    // Explorer's own count of the shortcuts made, not the setting turned off.
    assert_eq!(label(Some(&[0x1e, 0, 0, 0]), None), "notes.txt - Shortcut");
    assert_eq!(label(Some(&[0, 0, 0, 0]), None), "notes.txt");
    assert_eq!(label(None, Some("\"%s.lnk\"")), "notes.txt");
    assert_eq!(
        label(Some(&[0, 0, 0, 0]), Some("Link to %s.LNK")),
        "Link to notes.txt"
    );
    for unusable in ["", "%s", "shortcut.lnk", r"a\%s.lnk", "%s %d.lnk"] {
        assert_eq!(
            label(None, Some(unusable)),
            "notes.txt - Shortcut",
            "{unusable:?}"
        );
    }
}
