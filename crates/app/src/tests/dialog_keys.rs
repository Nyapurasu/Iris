//! GPUI tests for the keys of the permanent-delete dialog (`explorer/confirm.rs`): Space presses
//! its button on the release, like a button in Windows, and the dialog owns the keyboard while it
//! is open, even over a rename in progress.

use super::*;

/// Releases `key`, which `simulate_keystrokes` (a press only) doesn't send.
pub(super) fn release(cx: &mut VisualTestContext, key: &'static str) {
    let keystroke = gpui::Keystroke::parse(key).unwrap();
    cx.update(|window, cx| {
        window.dispatch_event(
            gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke }),
            cx,
        );
    });
    cx.run_until_parked();
}

/// A folder of `a.txt` and `b.txt`, the cursor on `a.txt`.
fn folder(cx: &mut TestAppContext) -> (Entity<Explorer>, Arc<FakeShell>, &mut VisualTestContext) {
    let fs = FakeFs::new();
    let dir_path = Path::new(r"C:\d");
    fs.insert_dir(dir_path, vec![file("a.txt", 1), file("b.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    apply_to_fake_fs(&fs, &shell);
    let (view, cx) = setup(cx, Arc::clone(&fs), Arc::clone(&shell), r"C:\d");
    wait_until(cx, &view, "load", loaded(r"C:\d"));
    wait_watcher(&fs, dir_path);
    (view, shell, cx)
}

fn asking(view: &Entity<Explorer>, cx: &mut VisualTestContext) -> bool {
    view.update(cx, |v, _| v.confirm_title().is_some())
}

/// Shift+Delete cuts in the rename box (#2742), so the command itself asks over a rename.
fn ask_over_the_rename(view: &Entity<Explorer>, cx: &mut VisualTestContext) {
    cx.simulate_keystrokes("f2");
    assert!(view.update(cx, |v, _| v.renaming.is_some()), "renaming");
    cx.dispatch_action(crate::explorer::ops::DeletePermanently);
    cx.run_until_parked();
    assert!(asking(view, cx), "the dialog is open over the rename");
}

fn quick_look_open(view: &Entity<Explorer>, cx: &mut VisualTestContext) -> bool {
    view.update(cx, |v, _| v.quick_look.open)
}

fn purged_a() -> [FileOp; 1] {
    [FileOp::Delete {
        paths: vec![PathBuf::from(r"C:\d\a.txt")],
        recycle: false,
    }]
}

#[gpui::test]
fn delete_in_quick_look_only_recycles_the_previewed_item(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\d", vec![file("a.txt", 1), file("b.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    apply_to_fake_fs(&fs, &shell);
    let (workspace, cx) = setup_workspace_with(cx, Arc::clone(&fs), Arc::clone(&shell), r"C:\d");
    let view = workspace.update(cx, |workspace, _| workspace.active_view().clone());
    wait_until(cx, &view, "load", loaded(r"C:\d"));
    wait_watcher(&fs, Path::new(r"C:\d"));
    cx.simulate_keystrokes("down space down");
    assert_eq!(view.update(cx, |v, _| selected_names(v)), ["a.txt"]);
    assert_eq!(
        view.update(cx, |v, cx| {
            v.preview.read(cx).shown().unwrap().path.clone()
        }),
        PathBuf::from(r"C:\d\b.txt")
    );

    cx.simulate_keystrokes("delete delete");
    wait_until(cx, &view, "b recycled", |v| names(v) == ["a.txt"]);
    assert_eq!(
        shell.ops(),
        [FileOp::Delete {
            paths: vec![r"C:\d\b.txt".into()],
            recycle: true
        }]
    );
    assert!(quick_look_open(&view, cx));
    assert_eq!(
        view.update(cx, |v, cx| v.preview.read(cx).shown().unwrap().path.clone()),
        PathBuf::from(r"C:\d\a.txt")
    );
    release(cx, "delete");
    cx.simulate_keystrokes("delete");
    wait_until(cx, &view, "a recycled", |v| names(v).is_empty());
    assert_eq!(shell.ops().len(), 2);
    assert!(quick_look_open(&view, cx));
    assert!(cx.debug_bounds("quick-look-empty").is_some());
}

#[gpui::test]
fn cancelling_delete_keeps_the_current_quick_look(cx: &mut TestAppContext) {
    let (view, shell, cx) = folder(cx);
    cx.update(|_, cx| {
        crate::settings::SettingsStore::global(cx).update(cx, |store, cx| {
            store.update(|settings| settings.confirm_recycle = true, cx);
        });
    });
    cx.simulate_keystrokes("down space delete");
    assert!(asking(&view, cx));
    assert!(quick_look_open(&view, cx));
    cx.simulate_keystrokes("escape");
    assert!(!asking(&view, cx));
    assert!(quick_look_open(&view, cx));
    assert_eq!(
        view.update(cx, |v, cx| v.preview.read(cx).shown().unwrap().path.clone()),
        PathBuf::from(r"C:\d\a.txt")
    );
    assert!(shell.ops().is_empty());
}

#[gpui::test]
fn quick_look_picks_up_undo_and_its_notification_is_clickable(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    let dir = Path::new(r"C:\undo-look");
    fs.insert_dir(dir, vec![file("note.txt", 3)]);
    let shell = Arc::new(FakeShell::default());
    apply_to_fake_fs(&fs, &shell);
    *shell.on_undo.lock() = Some(Box::new({
        let fs = Arc::clone(&fs);
        move |undo| match undo {
            crate::shell::Undo::PutBack(items) => {
                for item in items {
                    // Exercise the refresh fallback when Windows hasn't sent a watch event.
                    fs.add_file(&item.parent, &item.name, 3);
                }
            }
            crate::shell::Undo::Remove(_) => panic!("expected an undo of recycle"),
        }
    }));
    let (workspace, cx) = setup_workspace_with(
        cx,
        Arc::clone(&fs),
        Arc::clone(&shell),
        dir.to_str().unwrap(),
    );
    let view = workspace.update(cx, |workspace, _| workspace.active_view().clone());
    wait_until(cx, &view, "load", loaded(dir.to_str().unwrap()));
    wait_watcher(&fs, dir);
    cx.simulate_keystrokes("down space");

    for undo_with_toast in [false, true] {
        if undo_with_toast {
            wait_watcher(&fs, dir);
            fs.add_file(dir, "z.txt", 1);
            fs.emit_changed(dir, &["z.txt"]);
            wait_until(cx, &view, "neighbor appeared", |v| {
                names(v) == ["note.txt", "z.txt"]
            });
        }
        cx.simulate_keystrokes("delete");
        release(cx, "delete");
        wait_until(cx, &view, "previewed file recycled", |v| {
            v.running.count() == 0 && !names(v).iter().any(|name| name == "note.txt")
        });
        if undo_with_toast {
            assert!(cx.debug_bounds("quick-look").is_some());
            click_drawn(cx, "toast-notice-action-0");
            wait_until(cx, &view, "restored file beside its neighbor", |v| {
                names(v) == ["note.txt", "z.txt"]
            });
            cx.simulate_keystrokes("up");
        } else {
            assert!(cx.debug_bounds("quick-look-empty").is_some());
            cx.simulate_keystrokes("ctrl-z");
            wait_until(cx, &view, "Ctrl+Z ran the undo", |_| {
                shell.undone.lock().len() == 1
            });
            wait_until(cx, &view, "Ctrl+Z relisted the folder", |v| {
                names(v) == ["note.txt"]
            });
        }
        assert!(
            quick_look_open(&view, cx),
            "undo via toast: {undo_with_toast}"
        );
        let description = if undo_with_toast {
            "arrow reaches the restored neighbor"
        } else {
            "empty preview picks up the restored file"
        };
        wait_until_app(cx, &view, description, |v, cx| {
            v.quick_look.open
                && names(v).first().is_some_and(|name| name == "note.txt")
                && v.preview
                    .read(cx)
                    .shown()
                    .is_some_and(|p| p.path == dir.join("note.txt"))
        });
    }
    assert_eq!(shell.undone.lock().len(), 2);
}

/// Space acts when it is released, not when it goes down (#564): held down, the dialog still asks;
/// a Space that went down before the dialog was there and is released in it does nothing.
#[gpui::test]
fn space_confirms_the_permanent_delete_on_release(cx: &mut TestAppContext) {
    let (view, shell, cx) = folder(cx);
    cx.simulate_keystrokes("down shift-delete");
    assert!(asking(&view, cx), "Shift+Delete asks first");

    // A release with no press in the dialog is not a press of its button.
    release(cx, "space");
    assert!(asking(&view, cx), "a release alone confirms nothing");
    assert!(shell.ops().is_empty());
    assert!(!view.update(cx, |v, _| v.confirm_pressed_for_test()));

    cx.simulate_keystrokes("space");
    cx.run_until_parked();
    assert!(asking(&view, cx), "still asking while Space is down");
    assert!(
        view.update(cx, |v, _| v.confirm_pressed_for_test()),
        "the button is drawn pressed while Space is down"
    );
    assert!(shell.ops().is_empty(), "nothing is deleted on the press");
    assert!(!quick_look_open(&view, cx));

    release(cx, "space");
    wait_until(cx, &view, "purged", |v| names(v) == ["b.txt"]);
    assert!(!asking(&view, cx));
    assert_eq!(shell.ops(), purged_a());
}

/// Enter still acts on the press, like a default button.
#[gpui::test]
fn enter_still_confirms_on_the_press(cx: &mut TestAppContext) {
    let (view, shell, cx) = folder(cx);
    cx.simulate_keystrokes("down shift-delete enter");
    wait_until(cx, &view, "purged", |v| names(v) == ["b.txt"]);
    assert_eq!(shell.ops(), purged_a());
}

/// The dialog opened over a rename in progress takes Space and Enter, and Quick Look behind it
/// hears neither (#565). Ending the rename used to give the focus back to the list.
#[gpui::test]
fn the_dialog_over_a_rename_owns_space(cx: &mut TestAppContext) {
    let (view, shell, cx) = folder(cx);
    cx.simulate_keystrokes("down");
    ask_over_the_rename(&view, cx);

    cx.simulate_keystrokes("space");
    cx.run_until_parked();
    assert!(
        !quick_look_open(&view, cx),
        "Space went to the dialog, not to Quick Look"
    );
    assert!(asking(&view, cx));
    release(cx, "space");
    wait_until(cx, &view, "purged", |v| names(v) == ["b.txt"]);
    assert_eq!(shell.ops(), purged_a());
    assert!(!quick_look_open(&view, cx));
}

/// The same for Enter, and Esc cancels, with Quick Look closed throughout.
#[gpui::test]
fn the_dialog_over_a_rename_owns_enter_and_escape(cx: &mut TestAppContext) {
    let (view, shell, cx) = folder(cx);
    cx.simulate_keystrokes("down");
    ask_over_the_rename(&view, cx);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(!asking(&view, cx), "Esc cancels the dialog");
    assert!(shell.ops().is_empty());
    assert!(!quick_look_open(&view, cx));

    ask_over_the_rename(&view, cx);
    cx.simulate_keystrokes("enter");
    wait_until(cx, &view, "purged", |v| names(v) == ["b.txt"]);
    assert_eq!(shell.ops(), purged_a());
    assert!(!quick_look_open(&view, cx));
}

/// Y confirms the permanent delete and N cancels it, like the access keys of Explorer's dialog
/// (#603).
#[gpui::test]
fn y_confirms_and_n_cancels_the_permanent_delete(cx: &mut TestAppContext) {
    let (view, shell, cx) = folder(cx);
    cx.simulate_keystrokes("down shift-delete n");
    cx.run_until_parked();
    assert!(shell.ops().is_empty(), "N deletes nothing");
    wait_until(cx, &view, "closed", |v| v.confirm_title().is_none());

    cx.simulate_keystrokes("shift-delete y");
    wait_until(cx, &view, "purged", |v| names(v) == ["b.txt"]);
    assert_eq!(shell.ops(), purged_a());
}
