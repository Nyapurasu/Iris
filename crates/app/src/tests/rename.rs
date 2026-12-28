//! GPUI tests: renaming: the inline box, its checks and click to rename.

use super::*;

#[gpui::test]
fn inline_rename_inserts_space_without_opening_quick_look(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\r", vec![file("a.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    let (view, cx) = setup(cx, fs, Arc::clone(&shell), r"C:\r");
    wait_until(cx, &view, "load", loaded(r"C:\r"));
    cx.simulate_keystrokes("home f2");
    cx.simulate_input("new");
    cx.simulate_keystrokes("space");
    view.update(cx, |v, _| assert!(!v.quick_look.open));
    cx.simulate_input("name");
    cx.simulate_keystrokes("enter");
    wait_shell_in(cx, "rename", || !shell.ops().is_empty());
    assert_eq!(
        shell.ops(),
        [FileOp::Rename {
            path: PathBuf::from(r"C:\r\a.txt"),
            new_name: "new name.txt".into(),
        }]
    );
}

#[gpui::test]
fn regression_arke_hidden_extensions_strip_trailing_spaces_from_the_stem(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\r", vec![file("a.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    let (view, cx) = setup(cx, fs, Arc::clone(&shell), r"C:\r");
    wait_until(cx, &view, "load", loaded(r"C:\r"));
    view.update(cx, |v, _| v.display.show_extensions = false);
    cx.simulate_keystrokes("home f2");
    cx.simulate_input("summary   ");
    cx.simulate_keystrokes("enter");
    wait_shell_in(cx, "rename", || !shell.ops().is_empty());
    assert_eq!(
        shell.ops(),
        [FileOp::Rename {
            path: PathBuf::from(r"C:\r\a.txt"),
            new_name: "summary.txt".into(),
        }]
    );
}

#[gpui::test]
fn inline_rename_validates_names(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    let dir_path = Path::new(r"C:\r");
    fs.insert_dir(dir_path, vec![file("report.docx", 1), file("a.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    apply_to_fake_fs(&fs, &shell);
    let (view, cx) = setup(cx, Arc::clone(&fs), Arc::clone(&shell), r"C:\r");
    wait_until(cx, &view, "load", loaded(r"C:\r"));
    wait_watcher(&fs, dir_path);

    cx.simulate_keystrokes("end f2");
    let renaming = |v: &Explorer| v.renaming.as_ref().map(|r| r.name.to_string());
    assert_eq!(
        view.update(cx, |v, _| renaming(v)).as_deref(),
        Some("report.docx")
    );

    // A bad character is flagged under the box as soon as it's typed, not in a toast.
    let problem = |v: &Explorer| v.renaming.as_ref().and_then(|r| r.problem);
    cx.simulate_input("a|b");
    view.update(cx, |v, _| {
        assert_eq!(problem(v), Some(NameError::BadChars));
        assert!(v.error.is_none(), "no toast");
    });
    // Enter is blocked: still editing, message still there, nothing sent.
    cx.simulate_keystrokes("enter");
    view.update(cx, |v, _| {
        assert!(v.renaming.is_some());
        assert_eq!(problem(v), Some(NameError::BadChars));
        assert!(v.error.is_none(), "no toast");
    });
    assert!(shell.ops().is_empty());
    // Fixing it clears the message.
    cx.simulate_keystrokes("backspace backspace");
    view.update(cx, |v, _| assert_eq!(problem(v), None));
    // A trailing period is normal halfway through typing, so it only counts on Enter.
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("draft.");
    view.update(cx, |v, _| assert_eq!(problem(v), None));
    cx.simulate_keystrokes("enter");
    view.update(cx, |v, _| {
        assert!(v.renaming.is_some());
        assert_eq!(problem(v), Some(NameError::Trailing));
    });
    assert!(shell.ops().is_empty());

    // Only the stem is selected by default, so typing replaces the stem and keeps the extension.
    cx.simulate_keystrokes("escape");
    assert!(view.update(cx, |v, _| v.renaming.is_none()));
    cx.simulate_keystrokes("f2");
    cx.simulate_input("summary");
    cx.simulate_keystrokes("enter");
    wait_until(cx, &view, "rename done", |v| {
        names(v).contains(&"summary.docx".to_string())
            && selected_name(v).as_deref() == Some("summary.docx")
    });
    assert_eq!(
        shell.ops(),
        [FileOp::Rename {
            path: PathBuf::from(r"C:\r\report.docx"),
            new_name: "summary.docx".into(),
        }]
    );
}

/// #2837: with everything selected before any item was gone to, F2 opens the box on the first one
/// and Enter renames them all.
#[gpui::test]
#[cfg_attr(not(windows), ignore = "written with Windows paths")]
fn everything_selected_first_thing_is_renamed(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    let dir_path = Path::new(r"C:\r");
    fs.insert_dir(
        dir_path,
        vec![file("a.jpg", 1), file("b.jpg", 1), file("c.jpg", 1)],
    );
    let shell = Arc::new(FakeShell::default());
    apply_to_fake_fs(&fs, &shell);
    let (view, cx) = setup(cx, Arc::clone(&fs), Arc::clone(&shell), r"C:\r");
    wait_until(cx, &view, "load", loaded(r"C:\r"));
    wait_watcher(&fs, dir_path);

    cx.simulate_keystrokes("ctrl-a");
    view.update(cx, |v, _| {
        assert_eq!(v.cursor, None, "no item was gone to");
        assert_eq!(v.selection.len(), 3);
    });
    cx.simulate_keystrokes("f2");
    view.update(cx, |v, _| {
        let renaming = v.renaming.as_ref().expect("the box is open");
        assert_eq!(&*renaming.name, "a.jpg");
        assert_eq!(renaming.batch.len(), 3);
    });
    cx.simulate_input("trip");
    cx.simulate_keystrokes("enter");
    wait_until(cx, &view, "all renamed", |v| {
        let mut names = names(v);
        names.sort();
        names == ["trip (1).jpg", "trip (2).jpg", "trip (3).jpg"]
    });
}

/// #2742: Shift+Delete in the rename box cuts what is selected; with nothing selected it does
/// nothing. Neither asks to delete the file.
#[gpui::test]
#[cfg_attr(not(windows), ignore = "written with Windows paths")]
fn shift_delete_in_the_rename_box_cuts(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    let dir_path = Path::new(r"C:\r");
    fs.insert_dir(dir_path, vec![file("report.docx", 1)]);
    let shell = Arc::new(FakeShell::default());
    let (view, cx) = setup(cx, Arc::clone(&fs), Arc::clone(&shell), r"C:\r");
    wait_until(cx, &view, "load", loaded(r"C:\r"));
    let typed = |cx: &mut VisualTestContext| {
        view.update(cx, |v, cx| {
            assert_eq!(v.confirm_title(), None, "asks nothing");
            let rename = v.renaming.as_ref().expect("still renaming");
            rename.input.read(cx).committed_text()
        })
    };

    cx.simulate_keystrokes("home f2 shift-delete");
    assert_eq!(typed(cx), ".docx", "the stem was selected");
    assert_eq!(
        cx.update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text()))
            .as_deref(),
        Some("report")
    );
    cx.simulate_keystrokes("shift-delete");
    assert_eq!(typed(cx), ".docx");
    cx.simulate_keystrokes("shift-insert");
    assert_eq!(typed(cx), "report.docx");
    assert!(shell.ops().is_empty());
}

/// Tab in the rename box commits and renames the next item, Shift+Tab the previous one, in the
/// order shown (#310).
#[gpui::test]
fn tab_in_the_rename_box_moves_to_the_next_item(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    let dir_path = Path::new(r"C:\r");
    fs.insert_dir(
        dir_path,
        vec![file("a.txt", 1), file("b.txt", 1), file("c.txt", 1)],
    );
    let shell = Arc::new(FakeShell::default());
    apply_to_fake_fs(&fs, &shell);
    let (view, cx) = setup(cx, Arc::clone(&fs), Arc::clone(&shell), r"C:\r");
    wait_until(cx, &view, "load", loaded(r"C:\r"));
    wait_watcher(&fs, dir_path);
    let renaming = |v: &Explorer| v.renaming.as_ref().map(|r| r.name.to_string());

    // Tab commits "a2" and goes on to b.txt, which is the one selected.
    cx.simulate_keystrokes("home f2");
    assert_eq!(
        view.update(cx, |v, _| renaming(v)).as_deref(),
        Some("a.txt")
    );
    cx.simulate_input("a2");
    cx.simulate_keystrokes("tab");
    view.update(cx, |v, _| {
        assert_eq!(renaming(v).as_deref(), Some("b.txt"));
        assert_eq!(selected_name(v).as_deref(), Some("b.txt"));
    });
    wait_until(cx, &view, "a renamed", |v| {
        names(v).contains(&"a2.txt".to_string())
    });
    // The renamed row doesn't take the selection back when the rename is done.
    view.update(cx, |v, _| {
        assert_eq!(renaming(v).as_deref(), Some("b.txt"));
        assert_eq!(selected_name(v).as_deref(), Some("b.txt"));
    });

    // A name the box refuses keeps it on this item, with the reason under it.
    cx.simulate_input("x|y");
    cx.simulate_keystrokes("tab");
    view.update(cx, |v, _| {
        assert_eq!(renaming(v).as_deref(), Some("b.txt"));
        assert!(v.renaming.as_ref().is_some_and(|r| r.problem.is_some()));
    });
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("b2.txt");
    cx.simulate_keystrokes("tab");
    assert_eq!(
        view.update(cx, |v, _| renaming(v)).as_deref(),
        Some("c.txt")
    );
    wait_until(cx, &view, "b renamed", |v| {
        names(v).contains(&"b2.txt".to_string())
    });

    // At the last item Tab only commits.
    cx.simulate_input("c2");
    cx.simulate_keystrokes("tab");
    assert!(view.update(cx, |v, _| v.renaming.is_none()));
    wait_until(cx, &view, "c renamed", |v| {
        names(v).contains(&"c2.txt".to_string())
    });
    assert_eq!(
        shell.ops(),
        [
            FileOp::Rename {
                path: PathBuf::from(r"C:\r\a.txt"),
                new_name: "a2.txt".into(),
            },
            FileOp::Rename {
                path: PathBuf::from(r"C:\r\b.txt"),
                new_name: "b2.txt".into(),
            },
            FileOp::Rename {
                path: PathBuf::from(r"C:\r\c.txt"),
                new_name: "c2.txt".into(),
            },
        ]
    );

    // Shift+Tab goes back through the list as shown now (a2, b2, c2), and at the first
    // item it only commits. Nothing is typed, so no more renames.
    cx.simulate_keystrokes("end f2");
    assert_eq!(
        view.update(cx, |v, _| renaming(v)).as_deref(),
        Some("c2.txt")
    );
    cx.simulate_keystrokes("shift-tab");
    assert_eq!(
        view.update(cx, |v, _| renaming(v)).as_deref(),
        Some("b2.txt")
    );
    cx.simulate_keystrokes("shift-tab shift-tab");
    assert!(view.update(cx, |v, _| v.renaming.is_none()));
    assert_eq!(shell.ops().len(), 3);
}

/// What the rename box says while typing versus on Enter.
#[test]
fn rename_problems_while_typing_and_on_enter() {
    use crate::explorer::{commit_problem, typing_problem};
    // Typing: only what more typing can't fix.
    assert_eq!(typing_problem("a:b"), Some(NameError::BadChars));
    assert_eq!(typing_problem("what?"), Some(NameError::BadChars));
    assert_eq!(typing_problem(&"x".repeat(256)), Some(NameError::TooLong));
    assert_eq!(typing_problem("report."), None, "the extension comes next");
    assert_eq!(typing_problem("my "), None, "the next word comes next");
    assert_eq!(typing_problem("con"), None, "could become \"console\"");
    assert_eq!(typing_problem(""), None);
    // Enter: everything, except what commit drops (outer spaces) or treats as cancel (empty).
    assert_eq!(commit_problem("report."), Some(NameError::Trailing));
    assert_eq!(commit_problem("con"), Some(NameError::Reserved));
    assert_eq!(commit_problem("a:b"), Some(NameError::BadChars));
    assert_eq!(commit_problem("  notes.txt  "), None);
    assert_eq!(commit_problem("   "), None);
    // Shown as the localized message.
    assert_eq!(
        NameError::BadChars.to_string(),
        iris_core::path::validate_file_name("a?")
            .unwrap_err()
            .to_string()
    );
}

#[gpui::test]
fn fast_create_switch_routes_folders_and_empty_shell_documents(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    let dir = Path::new(r"C:\create");
    fs.insert_dir(dir, vec![]);
    let shell = Arc::new(FakeShell {
        new_menu_items: vec![crate::shell::ShellNewItem {
            label: "Text".into(),
            default_stem: "Draft".into(),
            extension: ".txt".into(),
            action: crate::shell::ShellNewAction::NullFile,
            icon: None,
        }],
        ..FakeShell::default()
    });
    apply_to_fake_fs(&fs, &shell);
    let (view, cx) = setup(cx, Arc::clone(&fs), Arc::clone(&shell), r"C:\create");
    wait_until(cx, &view, "load", loaded(r"C:\create"));
    wait_watcher(&fs, dir);
    for (fast, document) in [(false, true), (false, false), (true, false)] {
        cx.update(|_, cx| {
            crate::settings::SettingsStore::global(cx)
                .update(cx, |s, cx| s.update(|st| st.fast_create = fast, cx));
        });
        if document {
            cx.update(|window, cx| {
                view.update(cx, |v, cx| {
                    v.open_context_menu(gpui::point(gpui::px(300.), gpui::px(200.)), window, cx);
                });
            });
            cx.run_until_parked();
            cx.update(|window, cx| {
                view.update(cx, |v, cx| {
                    v.run_menu_command(crate::explorer::MenuCommand::ShellNew(0), window, cx);
                });
            });
        } else {
            cx.simulate_keystrokes("ctrl-shift-n");
        }
        wait_until(cx, &view, "rename after create", |v| v.renaming.is_some());
        if document {
            assert!(
                matches!(shell.ops().as_slice(), [FileOp::NewFile { name, .. }] if name == "Draft.txt")
            );
        }
        cx.simulate_keystrokes("escape");
    }
    assert_eq!(*shell.windows_creates.lock(), [true, true, false]);
}

#[gpui::test]
fn new_folder_gets_unique_name_and_starts_rename(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    let dir_path = Path::new(r"C:\n");
    let new_folder = t!("ops.new_folder_name").into_owned();
    let second = format!("{new_folder} (2)");
    fs.insert_dir(dir_path, vec![dir(&new_folder), file("a.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    apply_to_fake_fs(&fs, &shell);
    let (view, cx) = setup(cx, Arc::clone(&fs), Arc::clone(&shell), r"C:\n");
    wait_until(cx, &view, "load", loaded(r"C:\n"));
    wait_watcher(&fs, dir_path);

    cx.simulate_keystrokes("ctrl-shift-n");
    wait_until(cx, &view, "new folder appears in rename mode", |v| {
        v.renaming
            .as_ref()
            .is_some_and(|r| &*r.name == second.as_str())
    });
    assert_eq!(
        shell.ops(),
        [FileOp::NewFolder {
            parent: PathBuf::from(r"C:\n"),
            name: second.clone(),
        }]
    );
}

/// No watcher event or fallback timer should be needed to edit a confirmed folder (#1130).
#[gpui::test]
fn a_new_folder_shows_without_a_change_notice(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    let dir_path = Path::new(r"C:\quiet");
    fs.insert_dir(dir_path, vec![file("a.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    // The folder is made, and the watch hears nothing of it.
    let made = Arc::clone(&fs);
    *shell.on_op.lock() = Some(Box::new(move |op| {
        if let FileOp::NewFolder { parent, name } = op {
            made.add_entry(
                parent,
                Entry::new(name.as_str(), EntryKind::Dir, 0, None, 0),
            );
        }
    }));
    let (view, cx) = setup(cx, Arc::clone(&fs), Arc::clone(&shell), r"C:\quiet");
    wait_until(cx, &view, "load", loaded(r"C:\quiet"));
    wait_watcher(&fs, dir_path);
    let reads = fs.read_dir_calls();
    cx.simulate_keystrokes("ctrl-shift-n");
    let name = t!("ops.new_folder_name").into_owned();
    wait_until(cx, &view, "the new folder shows, in rename mode", |v| {
        v.renaming.as_ref().is_some_and(|r| *r.name == *name)
    });
    assert_eq!(fs.read_dir_calls(), reads, "no relist before editing");
    cx.simulate_input("draft");
    // A late notification supplies real metadata without duplicating the row
    // or restarting an edit that is already in progress.
    let stamp = std::time::SystemTime::UNIX_EPOCH;
    fs.remove(dir_path, &name);
    fs.add_entry(
        dir_path,
        Entry::new(name.as_str(), EntryKind::Dir, 0, Some(stamp), 0),
    );
    fs.emit_changed(dir_path, &[&name]);
    wait_until(cx, &view, "watch metadata", |v| {
        v.model
            .as_ref()
            .unwrap()
            .entries
            .iter()
            .any(|e| *e.name == name && e.modified == Some(stamp))
    });
    assert_eq!(
        view.update(cx, |v, _| names(v))
            .iter()
            .filter(|n| **n == name)
            .count(),
        1
    );
    assert_eq!(renaming(&view, cx).as_deref(), Some(name.as_str()));
    cx.simulate_keystrokes("enter");
    wait_shell_in(cx, "saved draft", || shell.ops().len() == 2);
    assert_eq!(
        shell.ops()[1],
        FileOp::Rename {
            path: dir_path.join(&name),
            new_name: "draft".to_owned(),
        }
    );
}

#[gpui::test]
fn late_create_conflicts_advance_both_names_and_edit_the_actual_item(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    let parent = Path::new(r"C:\late-create");
    fs.insert_dir(parent, vec![file("other.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    let folder = t!("ops.new_folder_name").into_owned();
    let file = t!("ops.new_text_file_name").into_owned();
    *shell.occupied.lock() = vec![
        parent.join(&folder),
        parent.join(format!("{folder} (2)")),
        parent.join(format!("{file}.txt")),
        parent.join(format!("{file} (2).txt")),
    ];
    apply_to_fake_fs(&fs, &shell);
    let (view, cx) = setup(cx, fs, Arc::clone(&shell), r"C:\late-create");
    wait_until(cx, &view, "listing", loaded(r"C:\late-create"));
    cx.simulate_keystrokes("ctrl-shift-n");
    let third = format!("{folder} (3)");
    wait_until(cx, &view, "third folder", |v| {
        v.renaming.as_ref().is_some_and(|r| *r.name == third)
    });
    cx.simulate_keystrokes("escape");
    right_click(&view, cx, None);
    run_command(&view, cx, MenuCommand::NewTextFile);
    let third_file = format!("{file} (3).txt");
    wait_until(cx, &view, "third file", |v| {
        v.renaming.as_ref().is_some_and(|r| *r.name == third_file)
    });
    assert_eq!(shell.ops().len(), 6);
    assert_eq!(
        view.update(cx, |v, _| selected_name(v)),
        Some(third_file.clone())
    );
    cx.simulate_input("final");
    cx.simulate_keystrokes("enter");
    wait_shell_in(cx, "renaming the actual file", || shell.ops().len() == 7);
    assert_eq!(
        shell.ops()[6],
        FileOp::Rename {
            path: parent.join(third_file),
            new_name: "final.txt".into()
        }
    );
}

#[gpui::test]
fn new_text_file_can_be_named_without_a_watch_event(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    let parent = Path::new(r"C:\quiet");
    fs.insert_dir(parent, vec![file("a.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    let made = Arc::clone(&fs);
    *shell.on_op.lock() = Some(Box::new(move |op| {
        if let FileOp::NewFile { parent, name } = op {
            made.add_file(parent, name, 0);
        }
    }));
    let (view, cx) = setup(cx, fs, Arc::clone(&shell), r"C:\quiet");
    wait_until(cx, &view, "load", loaded(r"C:\quiet"));
    right_click(&view, cx, None);
    run_command(&view, cx, MenuCommand::NewTextFile);
    let name = format!("{}.txt", t!("ops.new_text_file_name"));
    wait_until(cx, &view, "editing the new file", |v| {
        v.renaming.as_ref().is_some_and(|r| *r.name == name)
    });
    cx.simulate_input("draft");
    cx.simulate_keystrokes("enter");
    wait_shell_in(cx, "renamed", || shell.ops().len() == 2);
    assert_eq!(
        shell.ops()[1],
        FileOp::Rename {
            path: parent.join(name),
            new_name: "draft.txt".into()
        }
    );
}

/// A slow create must not start editing a namesake in a different directory.
#[gpui::test]
fn new_folder_finishing_after_navigation_leaves_the_other_folder_alone(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    let name = t!("ops.new_folder_name").into_owned();
    fs.insert_dir(r"C:\before", vec![file("one.txt", 1)]);
    fs.insert_dir(r"C:\after", vec![dir(&name)]);
    let shell = Arc::new(FakeShell::default());
    let (release, gate) = flume::bounded(1);
    *shell.on_op.lock() = Some(Box::new(move |_| {
        let _ = gate.recv();
    }));
    let (view, cx) = setup(cx, fs, Arc::clone(&shell), r"C:\before");
    wait_until(cx, &view, "first folder", loaded(r"C:\before"));
    cx.simulate_keystrokes("ctrl-shift-n");
    wait_shell_in(cx, "operation started", || !shell.ops().is_empty());
    assert_eq!(view.update(cx, |v, _| names(v)), ["one.txt"]);
    assert_eq!(renaming(&view, cx), None);
    view.update(cx, |v, cx| {
        v.navigate(PathBuf::from(r"C:\after"), NavKind::New, cx);
    });
    wait_until(cx, &view, "other folder", loaded(r"C:\after"));
    release.send(()).unwrap();
    wait_until(cx, &view, "operation completed", |v| v.running.count() == 0);
    assert_eq!(view.update(cx, |v, _| names(v)), [name]);
    assert_eq!(renaming(&view, cx), None);
}

/// Multi-item rename: items keep their extensions and are sent as one operation. A folder, a
/// .jpg and a .png can all take the name, so none is numbered, as in File Explorer (#1173); the
/// numbering itself is `ops::batch_names`'s test.
#[gpui::test]
fn renaming_several_items_names_them_all(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    let dir_path = Path::new(r"C:b");
    fs.insert_dir(
        dir_path,
        vec![
            dir("album"),
            file("a.jpg", 1),
            file("b.png", 1),
            file("z.txt", 1),
        ],
    );
    let shell = Arc::new(FakeShell::default());
    apply_to_fake_fs(&fs, &shell);
    let (view, cx) = setup(cx, Arc::clone(&fs), Arc::clone(&shell), r"C:b");
    wait_until(cx, &view, "load", loaded(r"C:b"));
    wait_watcher(&fs, dir_path);
    // Album, a.jpg, b.png: select the first three with the cursor on b.png.
    cx.simulate_keystrokes("down shift-down shift-down f2 ctrl-a");
    cx.simulate_input("trip.jpg");
    cx.simulate_keystrokes("enter");
    wait_shell("batch rename", || !shell.ops().is_empty());
    let b = PathBuf::from(r"C:b");
    assert_eq!(
        shell.ops(),
        [FileOp::RenameMany {
            items: vec![
                (b.join("album"), "trip".into()),
                (b.join("a.jpg"), "trip.jpg".into()),
                (b.join("b.png"), "trip.png".into()),
            ],
        }]
    );
}

fn assert_batch_columns_align(cx: &mut VisualTestContext) {
    for (col, (head, first, second)) in [
        ("br-heading-0", "br-cell-0-0", "br-cell-1-0"),
        ("br-heading-1", "br-cell-0-1", "br-cell-1-1"),
        ("br-heading-2", "br-cell-0-2", "br-cell-1-2"),
        ("br-heading-3", "br-cell-0-3", "br-cell-1-3"),
        ("br-heading-4", "br-cell-0-4", "br-cell-1-4"),
        ("br-heading-5", "br-cell-0-5", "br-cell-1-5"),
    ]
    .into_iter()
    .enumerate()
    {
        let header = cx.debug_bounds(head).unwrap();
        for row in [first, second] {
            let cell = cx.debug_bounds(row).unwrap();
            assert_eq!(
                (header.left(), header.size.width),
                (cell.left(), cell.size.width),
                "column {col}"
            );
        }
    }
}

#[gpui::test]
fn batch_rename_rules_are_visible_from_multi_item_f2(cx: &mut TestAppContext) {
    let dir = Path::new(r"C:\rename-rules");
    let fs = FakeFs::new();
    fs.insert_dir(dir, vec![file("a.jpg", 1), file("b.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    let (view, cx) = setup(cx, fs, Arc::clone(&shell), dir.to_str().unwrap());
    wait_until(cx, &view, "load", loaded(dir.to_str().unwrap()));
    cx.simulate_resize(gpui::size(gpui::px(1360.), gpui::px(900.)));
    cx.simulate_keystrokes("home shift-end f2");
    click_drawn(cx, "br-open-rules");
    let rules = cx.debug_bounds("batch-rename-rules").unwrap();
    let preview = cx.debug_bounds("br-preview-pane").unwrap();
    assert!(rules.right() <= preview.left());
    assert_batch_columns_align(cx);
    for id in [
        "br-regex",
        "br-scope-ext",
        "br-case-words",
        "br-tok-cam",
        "br-tok-lens",
        "br-src-exif",
        "br-df-time",
    ] {
        let at = cx
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("missing {id}"))
            .center();
        assert!(rules.contains(&at), "{id} is outside the rules pane");
    }
    click_drawn(cx, "br-prefix");
    cx.simulate_input("Trip-");
    click_drawn(cx, "br-suffix");
    cx.simulate_input("-final");
    cx.simulate_resize(gpui::size(gpui::px(740.), gpui::px(540.)));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let rules = cx.debug_bounds("batch-rename-rules").unwrap();
    let preview = cx.debug_bounds("br-preview-pane").unwrap();
    assert!(rules.bottom() <= preview.top());
    assert_batch_columns_align(cx);
    cx.simulate_event(gpui::ScrollEvent {
        position: rules.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-900.))),
        modifiers: gpui::Modifiers::none(),
        touch_phase: gpui::TouchPhase::Moved,
        source: gpui::ScrollSource::Pointer,
    });
    cx.run_until_parked();
    assert!(rules.contains(&cx.debug_bounds("br-df-time").unwrap().center()));
    click_drawn(cx, "br-df-time");
    click_drawn(cx, "batch-rename-apply");
    wait_shell("rename with prefix and suffix", || !shell.ops().is_empty());
    assert_eq!(
        shell.ops(),
        [FileOp::RenameMany {
            items: vec![
                (dir.join("a.jpg"), "Trip-a-final.jpg".into()),
                (dir.join("b.txt"), "Trip-b-final.txt".into()),
            ]
        }]
    );
}

#[gpui::test]
fn batch_rename_can_filter_and_skip_a_conflict(cx: &mut TestAppContext) {
    let dir = Path::new(r"C:\batch");
    let fs = FakeFs::new();
    fs.insert_dir(
        dir,
        vec![
            file("archive-a.txt", 1),
            file("clip-a.txt", 1),
            file("clip-b.txt", 1),
        ],
    );
    let shell = Arc::new(FakeShell::default());
    let (view, cx) = setup(cx, fs, Arc::clone(&shell), dir.to_str().unwrap());
    wait_until(cx, &view, "load", loaded(dir.to_str().unwrap()));
    cx.simulate_keystrokes("end shift-up");
    right_click(&view, cx, Some(1));
    run_command(&view, cx, MenuCommand::BatchRename);
    cx.simulate_input("clip");
    cx.simulate_keystrokes("tab");
    cx.simulate_input("archive");
    cx.simulate_keystrokes("enter");
    assert!(shell.ops().is_empty());
    assert!(view.read_with(cx, |v, _| v.batch_rename.is_some()));

    click_drawn(cx, "br-preview-changes");
    assert!(cx.debug_bounds("br-preview-row-0").is_none());
    assert!(cx.debug_bounds("br-preview-row-1").is_some());
    click_drawn(cx, "br-preview-problems");
    assert!(cx.debug_bounds("br-preview-row-0").is_some());
    assert!(cx.debug_bounds("br-preview-row-1").is_none());
    click_drawn(cx, "br-include-0");
    assert!(cx.debug_bounds("br-preview-row-0").is_none());
    click_drawn(cx, "br-preview-all");
    assert!(cx.debug_bounds("br-preview-row-0").is_some());

    click_drawn(cx, "batch-rename-apply");
    wait_shell("rename the included file", || !shell.ops().is_empty());
    assert_eq!(
        shell.ops(),
        [FileOp::RenameMany {
            items: vec![(dir.join("clip-b.txt"), "archive-b.txt".into())],
        }]
    );
}

#[gpui::test]
fn sequential_batch_rename_accepts_a_typed_start_and_skips_numbering_excluded_items(
    cx: &mut TestAppContext,
) {
    let dir = Path::new(r"C:\batch");
    let fs = FakeFs::new();
    fs.insert_dir(
        dir,
        vec![file("a.jpg", 1), file("b.png", 1), file("c.webp", 1)],
    );
    let shell = Arc::new(FakeShell::default());
    let (view, cx) = setup(cx, fs, Arc::clone(&shell), dir.to_str().unwrap());
    wait_until(cx, &view, "load", loaded(dir.to_str().unwrap()));
    cx.simulate_resize(gpui::size(gpui::px(740.), gpui::px(540.)));
    cx.simulate_keystrokes("ctrl-a");
    right_click(&view, cx, Some(1));
    run_command(&view, cx, MenuCommand::BatchRename);
    click_drawn(cx, "br-mode-seq");
    cx.simulate_input("Trip");
    click_drawn(cx, "br-include-1");
    click_drawn(cx, "br-start-input");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("abc");
    cx.simulate_keystrokes("enter");
    assert!(shell.ops().is_empty());
    assert!(view.read_with(cx, |v, _| v.batch_rename.is_some()));
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("25");
    click_drawn(cx, "batch-rename-apply");
    wait_shell("sequential rename", || !shell.ops().is_empty());
    assert_eq!(
        shell.ops(),
        [FileOp::RenameMany {
            items: vec![
                (dir.join("a.jpg"), "Trip_025.jpg".into()),
                (dir.join("c.webp"), "Trip_026.webp".into()),
            ],
        }]
    );
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "exercises one interaction with shared fixtures"
)]
fn batch_rename_saved_template_reuses_counter_at_caret(cx: &mut TestAppContext) {
    let dir = Path::new(r"C:\templates");
    let fs = FakeFs::new();
    fs.insert_dir(dir, vec![file("a.jpg", 1), file("b.png", 1)]);
    let shell = Arc::new(FakeShell::default());
    let (view, cx) = setup(cx, fs, Arc::clone(&shell), dir.to_str().unwrap());
    wait_until(cx, &view, "load", loaded(dir.to_str().unwrap()));
    cx.simulate_resize(gpui::size(gpui::px(1360.), gpui::px(900.)));
    cx.simulate_keystrokes("home shift-end");
    right_click(&view, cx, Some(0));
    run_command(&view, cx, MenuCommand::BatchRename);
    click_drawn(cx, "br-mode-seq");
    cx.simulate_input("集-章");
    cx.simulate_keystrokes("left");
    click_drawn(cx, "br-insert-sequence");
    click_drawn(cx, "br-start-input");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("12");
    click_drawn(cx, "br-presets");
    cx.simulate_input("出版");
    click_drawn(cx, "br-save-preset");
    cx.update(|_, cx| {
        use crate::settings::{Settings, SettingsStore};
        let store = SettingsStore::global(cx);
        let json = serde_json::to_string(&store.read(cx).settings).unwrap();
        let restored: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(
            restored.batch_rename_templates,
            store.read(cx).settings.batch_rename_templates
        );
        assert!(restored.batch_rename_templates.contains_key("出版"));
    });
    click_drawn(cx, "batch-rename-cancel");
    right_click(&view, cx, Some(0));
    run_command(&view, cx, MenuCommand::BatchRename);
    click_drawn(cx, "br-presets");
    click_drawn(cx, "br-load-preset-0");
    // Removing the loaded template keeps its rules in the editor and leaves other presets intact.
    click_drawn(cx, "br-presets");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("B");
    click_drawn(cx, "br-save-preset");
    let chip = cx.debug_bounds("br-load-preset-1").unwrap();
    let cross = cx.debug_bounds("br-delete-preset-1").unwrap();
    assert!(cross.center().x >= chip.center().x && cross.center().y < chip.center().y);
    click_drawn(cx, "br-delete-preset-1");
    assert!(view.update(cx, |v, _| v.confirm_title().unwrap().contains("出版")));
    assert!(
        cx.debug_bounds("confirm-cancel").is_some(),
        "confirmation must be drawn"
    );
    screen::connect(cx);
    let screen = screen::Screen::read(cx);
    let focused = screen.focused().expect("confirmation owns focus");
    assert!(
        focused.json()["element_id"]
            .as_str()
            .is_some_and(|id| id.contains("confirm-cancel")),
        "focus: {:?}",
        focused.json()
    );
    // Enter on the initial Cancel button is safe. Escape also returns to the template editor.
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(view.update(cx, |v, _| v.confirm_title().is_none()));
    click_drawn(cx, "br-delete-preset-1");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(view.update(cx, |v, _| v.batch_rename.is_some()
        && v.confirm_title().is_none()));
    click_drawn(cx, "br-delete-preset-1");
    click_drawn(cx, "confirm-ok");
    cx.update(|_, cx| {
        use crate::settings::{Settings, SettingsStore};
        let json = serde_json::to_string(&SettingsStore::global(cx).read(cx).settings).unwrap();
        let restored: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(
            restored
                .batch_rename_templates
                .into_keys()
                .collect::<Vec<_>>(),
            ["B"]
        );
    });
    click_drawn(cx, "br-delete-preset-0");
    click_drawn(cx, "confirm-ok");
    cx.update(|_, cx| {
        assert!(
            crate::settings::SettingsStore::global(cx)
                .read(cx)
                .settings
                .batch_rename_templates
                .is_empty()
        );
    });
    assert!(shell.ops().is_empty());
    click_drawn(cx, "batch-rename-apply");
    wait_shell("apply restored naming template", || !shell.ops().is_empty());
    assert_eq!(
        shell.ops(),
        [FileOp::RenameMany {
            items: vec![
                (dir.join("a.jpg"), "集-012章.jpg".into()),
                (dir.join("b.png"), "集-013章.png".into()),
            ]
        }]
    );
}

/// Files and folders in a folder of the fake file system, read off the UI thread.
fn listed(fs: &Arc<FakeFs>, dir: &'static str) -> Vec<String> {
    use iris_core::Fs as _;
    let fs = Arc::clone(fs);
    std::thread::spawn(move || {
        fs.read_dir(Path::new(dir))
            .unwrap()
            .map(|entry| entry.unwrap().name.to_string())
            .collect()
    })
    .join()
    .unwrap()
}

/// A copy of a folder goes on writing under the name it made the folder with: renamed meanwhile,
/// there were two folders with half of the files each. The rename is refused, saying why, and the
/// copy ends with one folder holding everything. Nothing else has to wait for the copy.
#[gpui::test]
#[cfg_attr(not(windows), ignore = "written with Windows paths")]
fn a_folder_still_being_copied_into_is_not_renamed(cx: &mut TestAppContext) {
    use crate::explorer::ops::OpFollowUp;
    const DEST: &str = r"C:\into";
    let fs = FakeFs::new();
    let dest = Path::new(DEST);
    fs.insert_dir(r"C:\from\Photos", vec![file("a.jpg", 1), file("b.jpg", 1)]);
    fs.insert_dir(dest, vec![dir("Other")]);
    let shell = Arc::new(FakeShell::default());
    {
        let fs = Arc::clone(&fs);
        let rename = move |fs: &FakeFs, path: &Path, new: &str| {
            let old = path.file_name().unwrap().to_str().unwrap();
            fs.remove(dest, old);
            fs.add_entry(dest, dir(new));
            fs.emit_changed(dest, &[old, new]);
        };
        *shell.on_op.lock() = Some(Box::new(move |op| match op {
            // The rest of the files, under the old name whatever the folder is called by now.
            FileOp::Copy { .. } => {
                fs.add_entry(dest, dir("Photos"));
                fs.insert_dir(r"C:\into\Photos", vec![file("b.jpg", 1)]);
                fs.emit_changed(dest, &["Photos"]);
            }
            FileOp::Rename { path, new_name } => rename(&fs, path, new_name),
            FileOp::RenameMany { items } => {
                for (path, new_name) in items {
                    rename(&fs, path, new_name);
                }
            }
            _ => {}
        }));
    }
    let (go_on, gate) = flume::bounded(0);
    *shell.op_gate.lock() = Some(gate);
    let (view, cx) = setup(cx, Arc::clone(&fs), Arc::clone(&shell), DEST);
    wait_until(cx, &view, "load", loaded(DEST));
    wait_watcher(&fs, dest);

    // The copy has made the folder and the first file in it.
    view.update(cx, |v, cx| {
        let sources = vec![PathBuf::from(r"C:\from\Photos")];
        v.run_transfer(sources, dest.to_path_buf(), false, cx);
    });
    wait_shell_in(cx, "the copy runs", || !shell.settled.lock().is_empty());
    fs.insert_dir(r"C:\into\Photos", vec![file("a.jpg", 1)]);
    fs.emit_changed(dest, &["Photos"]);
    wait_until(cx, &view, "the new folder shows", |v| {
        names(v) == ["Other", "Photos"]
    });

    let answered = |v: &Explorer| v.renaming.is_none() && v.running.count() == 1;
    cx.simulate_keystrokes("end f2");
    cx.simulate_input("Trip");
    cx.simulate_keystrokes("enter");
    wait_until(cx, &view, "the rename is answered", answered);
    assert!(
        shell.ops().is_empty(),
        "renamed while the copy still writes into it: {:?}",
        shell.ops()
    );
    let busy = t!("fail.transfer_busy").into_owned();
    let error = view.update(cx, |v, _| v.error.take());
    assert!(
        error.as_ref().is_some_and(|e| e.contains(&busy)),
        "{error:?}"
    );

    // Several at once: the folder stays, the one the copy has nothing to do with is renamed.
    let photos = (dest.join("Photos"), "Trip (1)".to_owned());
    let other = (dest.join("Other"), "Trip (2)".to_owned());
    view.update(cx, |v, cx| {
        let items = vec![photos, other.clone()];
        v.run_op(FileOp::RenameMany { items }, OpFollowUp::default(), cx);
    });
    wait_until(cx, &view, "the renames are answered", answered);
    assert_eq!(shell.ops(), [FileOp::RenameMany { items: vec![other] }]);
    let error = view.update(cx, |v, _| v.error.take());
    assert!(
        error.as_ref().is_some_and(|e| e.contains(&busy)),
        "{error:?}"
    );

    go_on.send(()).unwrap();
    wait_until(cx, &view, "one folder", |v| {
        v.running.count() == 0 && names(v) == ["Photos", "Trip (2)"]
    });
    assert_eq!(listed(&fs, r"C:\into\Photos"), ["a.jpg", "b.jpg"]);

    // Copied: now it can be renamed.
    view.update(cx, |v, cx| {
        let op = FileOp::Rename {
            path: dest.join("Photos"),
            new_name: "Trip".into(),
        };
        v.run_op(op, OpFollowUp::default(), cx);
    });
    wait_until(cx, &view, "renamed", |v| names(v) == ["Trip", "Trip (2)"]);
}

/// #89: a slow second click on the name of the only selected item renames it once the
/// double-click time has passed, like Explorer. Not a double-click, a click beside the name, a
/// key in between, or the click that selects.
#[gpui::test]
fn slow_second_click_on_the_name_renames(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, px};
    let shell = Arc::new(FakeShell::default());
    let (view, cx) = click_rename_setup(cx, Arc::clone(&shell));
    let renaming = |cx: &mut VisualTestContext| renaming(&view, cx);
    let wait = past_double_click_time;
    let a = name_at(cx, "name:a.txt");

    cx.simulate_click(a, Modifiers::none());
    wait(cx);
    assert_eq!(renaming(cx), None, "the click that selects doesn't rename");
    cx.simulate_click(a, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(renaming(cx), None, "not right away");
    // The wait is the system's double-click time, not a guess of ours.
    let time = crate::platform::sys::double_click_time();
    cx.executor()
        .advance_clock(time.saturating_sub(Duration::from_millis(50)));
    cx.run_until_parked();
    assert_eq!(renaming(cx), None, "not before the double-click time");
    wait(cx);
    assert_eq!(renaming(cx).as_deref(), Some("a.txt"));
    cx.simulate_keystrokes("escape");
    assert_eq!(renaming(cx), None);

    // A double-click opens instead.
    cx.simulate_click(a, Modifiers::none());
    cx.simulate_event(MouseDownEvent {
        position: a,
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: 2,
        first_mouse: false,
    });
    cx.simulate_event(MouseUpEvent {
        position: a,
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: 2,
    });
    wait(cx);
    assert_eq!(renaming(cx), None, "double-click");
    let deadline = Instant::now() + Duration::from_secs(20);
    while shell.opened.lock().is_empty() {
        assert!(
            Instant::now() < deadline,
            "the double-click didn't open the file"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        shell.opened.lock().as_slice(),
        [PathBuf::from(r"C:\r\a.txt")]
    );

    // A key between the click and the wait.
    cx.simulate_click(a, Modifiers::none());
    cx.simulate_keystrokes("a");
    wait(cx);
    assert_eq!(renaming(cx), None, "a key in between");

    // Beside the name, in the same (selected) row.
    cx.simulate_click(gpui::point(a.x + px(420.), a.y), Modifiers::none());
    wait(cx);
    assert_eq!(renaming(cx), None, "beside the name");
    assert_eq!(
        view.update(cx, |v, _| selected_names(v)),
        ["a.txt"],
        "still selected"
    );

    // Another item: the first click on it only selects it.
    let report = name_at(cx, "name:report.docx");
    cx.simulate_click(report, Modifiers::none());
    wait(cx);
    assert_eq!(renaming(cx), None, "selecting another item");
    cx.simulate_click(report, Modifiers::none());
    wait(cx);
    assert_eq!(renaming(cx).as_deref(), Some("report.docx"));
}

/// #89: a click on the selected item's name with Ctrl, Shift or Alt, a drag that starts there, or
/// a click on another item before the wait ends doesn't rename.
#[gpui::test]
fn click_to_rename_skips_modifiers_drags_and_other_items(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton, point, px};
    let (view, cx) = click_rename_setup(cx, Arc::default());
    let renaming = |cx: &mut VisualTestContext| renaming(&view, cx);
    let selected = |cx: &mut VisualTestContext| view.update(cx, |v, _| selected_names(v));
    let a = name_at(cx, "name:a.txt");
    let report = name_at(cx, "name:report.docx");
    // Through the other item: a click on `a` while it's selected would be the slow second click.
    let select_a = |cx: &mut VisualTestContext| {
        cx.simulate_click(report, Modifiers::none());
        cx.simulate_click(a, Modifiers::none());
        past_double_click_time(cx);
        assert_eq!(selected(cx), ["a.txt"]);
        assert_eq!(renaming(cx), None);
    };

    for (modifiers, what) in [
        (Modifiers::control(), "ctrl"),
        (Modifiers::shift(), "shift"),
        (Modifiers::alt(), "alt"),
    ] {
        select_a(cx);
        cx.simulate_click(a, modifiers);
        past_double_click_time(cx);
        assert_eq!(renaming(cx), None, "{what}");
    }

    // Dragged a little along its own name and dropped there.
    select_a(cx);
    cx.simulate_mouse_down(a, MouseButton::Left, Modifiers::none());
    let along = point(a.x + px(12.), a.y);
    cx.simulate_mouse_move(along, Some(MouseButton::Left), Modifiers::none());
    cx.simulate_mouse_up(along, MouseButton::Left, Modifiers::none());
    past_double_click_time(cx);
    assert_eq!(renaming(cx), None, "drag");
    assert_eq!(selected(cx), ["a.txt"]);
    assert_eq!(
        view.update(cx, |v, _| view_names(v)).len(),
        2,
        "the drag moved nothing"
    );

    // The slow second click, then another item before the wait ends.
    select_a(cx);
    cx.simulate_click(a, Modifiers::none());
    cx.simulate_click(report, Modifiers::none());
    past_double_click_time(cx);
    assert_eq!(renaming(cx), None, "another item clicked meanwhile");
    assert_eq!(selected(cx), ["report.docx"]);
}

/// #89: works on the name in the Icons and column views too; on a tile, only the name (not the
/// icon above it) does.
#[gpui::test]
fn click_to_rename_in_icons_and_column_views(cx: &mut TestAppContext) {
    use gpui::{Modifiers, point, px};
    let (view, cx) = click_rename_setup(cx, Arc::default());
    for what in ["icons", "columns"] {
        if what == "icons" {
            cx.dispatch_action(crate::explorer::ViewIcons);
        } else {
            cx.dispatch_action(crate::explorer::ViewColumns);
        }
        cx.run_until_parked();
        let a = name_at(cx, "name:a.txt");
        // `a` may still be selected from the last view: select the other item first.
        let other = name_at(cx, "name:report.docx");
        cx.simulate_click(other, Modifiers::none());
        cx.simulate_click(a, Modifiers::none());
        past_double_click_time(cx);
        assert_eq!(renaming(&view, cx), None, "{what}: the click that selects");
        if what == "icons" {
            let icon = point(a.x, a.y - px(24.));
            cx.simulate_click(icon, Modifiers::none());
            past_double_click_time(cx);
            assert_eq!(renaming(&view, cx), None, "the tile's icon");
            assert_eq!(view.update(cx, |v, _| selected_names(v)), ["a.txt"]);
        }
        cx.simulate_click(a, Modifiers::none());
        past_double_click_time(cx);
        assert_eq!(renaming(&view, cx).as_deref(), Some("a.txt"), "{what}");
        cx.simulate_keystrokes("escape");
        assert_eq!(renaming(&view, cx), None);
    }
}

/// A name longer than any folder can hold (256 characters pasted into the box, #645) is cut to
/// the 255 that fit as it goes in, as in File Explorer's rename box, so the rename goes ahead.
/// In a folder whose path is past `MAX_PATH`, the rename and an open are handed the whole path,
/// nothing of it cut: the file opens with its extension.
#[gpui::test]
fn a_name_past_the_limit_is_cut_to_fit_and_long_paths_stay_whole(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    let deep = format!(r"C:\deep\{}\{}", "x".repeat(200), "y".repeat(100));
    assert!(iris_core::path::over_max_path(Path::new(&deep)));
    fs.insert_dir(
        Path::new(&deep),
        vec![dir("New folder"), file("abcdefg.docx", 1)],
    );
    let shell = Arc::new(FakeShell::default());
    let (view, cx) = setup(cx, Arc::clone(&fs), Arc::clone(&shell), &deep);
    wait_until(cx, &view, "load", loaded(&deep));

    cx.simulate_keystrokes("home f2");
    cx.simulate_input(&"a".repeat(iris_core::path::NAME_MAX + 1));
    let longest = "a".repeat(iris_core::path::NAME_MAX);
    view.update(cx, |v, cx| {
        let renaming = v.renaming.as_ref().expect("renaming");
        assert_eq!(renaming.input.read(cx).text(), longest);
        assert_eq!(renaming.problem, None, "nothing left to fix");
    });
    cx.simulate_keystrokes("enter");
    wait_until(cx, &view, "committed", |v| v.renaming.is_none());
    wait_shell_in(cx, "the rename ran", || !shell.ops().is_empty());
    assert_eq!(
        shell.ops(),
        [FileOp::Rename {
            path: PathBuf::from(&deep).join("New folder"),
            new_name: longest,
        }]
    );

    let doc = PathBuf::from(&deep).join("abcdefg.docx");
    cx.simulate_keystrokes("end enter");
    wait_shell_in(cx, "opened by its whole path", || {
        shell.opened.lock().contains(&doc)
    });
}

#[gpui::test]
fn undo_new_folder_checks_identity_and_contents_before_recycling(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path();
    let fs = FakeFs::new();
    fs.insert_dir(path, vec![]);
    let shell = Arc::new(FakeShell::default());
    apply_to_fake_fs(&fs, &shell);
    let folder = t!("ops.new_folder_name").into_owned();
    let (view, cx) = setup(cx, fs, Arc::clone(&shell), &path.to_string_lossy());
    wait_until(cx, &view, "loaded", loaded(&path.to_string_lossy()));
    for (index, leaf) in [folder.clone(), format!("{folder} (2)")]
        .into_iter()
        .enumerate()
    {
        let made = path.join(&leaf);
        *shell.creation_stamp.lock() = crate::platform::sys::create_for_test(&made, true).unwrap();
        assert!(shell.creation_stamp.lock().is_some());
        cx.simulate_keystrokes("ctrl-shift-n");
        wait_until(cx, &view, "renaming", |v| {
            v.renaming.as_ref().is_some_and(|r| *r.name == leaf)
        });
        cx.simulate_keystrokes("escape");
        if index == 1 {
            std::fs::write(made.join("keep"), b"safe").unwrap();
        }
        cx.simulate_keystrokes("ctrl-z");
        wait_until(cx, &view, "undo", |v| v.running.count() == 0);
        assert_eq!(shell.undone.lock().len(), 1);
        if index == 1 {
            cx.simulate_keystrokes("ctrl-z");
            assert_eq!(shell.undone.lock().len(), 1);
            assert_eq!(std::fs::read(made.join("keep")).unwrap(), b"safe");
        }
    }
}

#[gpui::test]
fn a_known_sibling_conflict_keeps_rename_open(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\r", vec![file("a.txt", 1), file("b.txt", 2)]);
    let shell = Arc::new(FakeShell::default());
    let (view, cx) = setup(cx, fs, Arc::clone(&shell), r"C:\r");
    wait_until(cx, &view, "load", loaded(r"C:\r"));
    view.update(cx, |v, _| v.display.show_extensions = true);
    cx.simulate_keystrokes("home f2 ctrl-a");
    cx.simulate_input("B.txt");
    cx.simulate_keystrokes("enter");
    view.update(cx, |v, _| {
        assert_eq!(
            v.renaming.as_ref().and_then(|r| r.problem),
            Some(iris_core::path::NameError::Occupied)
        );
    });
    assert!(shell.ops().is_empty());
}
