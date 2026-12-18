//! GPUI tests: the context menu: its items, Open with and shell commands.

use super::*;

#[cfg(feature = "plugins")]
#[gpui::test]
fn plugin_context_menu_sends_context_only_when_invoked(cx: &mut TestAppContext) {
    use crate::plugins::context_menu::tests::{install_context_command, take_commands};
    use crate::settings::SettingsStore;

    let fs = FakeFs::new();
    fs.insert_dir(r"C:\work", vec![file("file.txt", 1)]);
    let (view, cx) = setup(cx, fs, Arc::new(FakeShell::default()), r"C:\work");
    wait_until(cx, &view, "load", loaded(r"C:\work"));
    let window_id = cx.update(|window, cx| {
        install_context_command(cx);
        window.window_handle().window_id().as_u64()
    });
    right_click(&view, cx, Some(0));
    assert!(take_commands().is_empty());
    super::popup_menus::highlight_row(cx, &t!("plugins.title"));
    cx.simulate_keystrokes("right");
    assert_eq!(
        view.update(cx, |v, _| v
            .context_menu
            .open
            .as_ref()
            .unwrap()
            .labels_at(1)),
        ["Test plugin — Inspect"]
    );
    assert!(take_commands().is_empty());
    cx.simulate_keystrokes("enter");
    assert_eq!(
        take_commands(),
        [serde_json::json!({
            "id": "inspect",
            "source": "context_menu",
            "context": {
                "window_id": window_id,
                "directory": r"C:\work",
                "selection": [{"path": r"C:\work\file.txt", "directory": false}],
            }
        })]
    );

    right_click(&view, cx, None);
    run_command(&view, cx, MenuCommand::Plugin(0));
    assert_eq!(
        take_commands()[0]["context"]["selection"],
        serde_json::json!([])
    );
    right_click(&view, cx, Some(0));
    cx.update(|_, cx| {
        SettingsStore::global(cx).update(cx, |store, cx| {
            store.update(
                |settings| {
                    settings
                        .plugins
                        .entries
                        .get_mut("org.arke.test")
                        .unwrap()
                        .enabled = false;
                },
                cx,
            );
        });
    });
    run_command(&view, cx, MenuCommand::Plugin(0));
    assert!(
        take_commands().is_empty(),
        "an open menu cannot invoke a disabled plugin"
    );
}

#[cfg(feature = "plugins")]
#[gpui::test]
fn plugin_toolbar_dispatches_only_after_a_command_is_chosen(cx: &mut TestAppContext) {
    use crate::plugins::context_menu::tests::{install_context_command, take_commands};

    let fs = FakeFs::new();
    fs.insert_dir(r"C:\work", vec![file("file.txt", 1)]);
    let (view, cx) = setup(cx, fs, Arc::new(FakeShell::default()), r"C:\work");
    wait_until(cx, &view, "load", loaded(r"C:\work"));
    assert!(cx.debug_bounds("plugin-toolbar").is_none());
    cx.update(|_, cx| install_context_command(cx));
    cx.run_until_parked();
    let button = cx.debug_bounds("plugin-toolbar").unwrap();
    cx.simulate_click(button.center(), gpui::Modifiers::none());
    assert_eq!(menu_labels(&view, cx).unwrap(), ["Test plugin — Inspect"]);
    assert!(take_commands().is_empty());
    run_command(&view, cx, MenuCommand::ToolbarPlugin(0));
    let events = take_commands();
    assert_eq!(events[0]["source"], "toolbar");
    assert_eq!(events[0]["context"]["directory"], r"C:\work");
    assert_eq!(events[0]["context"]["selection"], serde_json::json!([]));
}

#[cfg(feature = "plugins")]
#[gpui::test]
fn plugin_confirmation_uses_an_arke_dialog_and_requires_one_user_invocation(
    cx: &mut TestAppContext,
) {
    use iris_plugin_api as api;
    use serde_json::json;

    use crate::plugins::context_menu::tests::{
        install_confirmation_command, install_context_command, request, revoke_confirmation,
        take_commands, take_events,
    };

    let fs = FakeFs::new();
    fs.insert_dir(r"C:\work", vec![file("file.txt", 1)]);
    let (workspace, cx) = setup_workspace(cx, fs, r"C:\work");
    let view = workspace.update(cx, |workspace, _| workspace.active_view().clone());
    wait_until(cx, &view, "folder", loaded(r"C:\work"));
    let show = |id, invocation, cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            request(json!({
                "id":id, "op":"show_confirmation", "invocation":invocation,
                "title":"Apply changes?", "body":"Change the selected item.", "confirm_label":"Apply"
            }), cx);
        });
        cx.run_until_parked();
    };
    cx.update(|_, cx| install_context_command(cx));
    show(1, 0, cx);
    assert_eq!(
        take_events(api::RESPONSE),
        [json!({"id":1, "error":"permission_denied"})]
    );
    cx.update(|_, cx| install_confirmation_command(cx));
    show(2, 0, cx);
    assert_eq!(
        take_events(api::RESPONSE),
        [json!({"id":2, "error":"invalid_ui_invocation"})]
    );

    for (id, keys, confirmed) in [
        (3, "enter", false),
        (4, "tab enter", true),
        (5, "escape", false),
    ] {
        right_click(&view, cx, Some(0));
        run_command(&view, cx, MenuCommand::Plugin(0));
        let events = take_commands();
        let invocation = events[0]["ui_invocation"].as_u64().unwrap();
        show(id, invocation, cx);
        assert!(cx.debug_bounds("plugin-confirmation").is_some());
        assert!(take_events(api::RESPONSE).is_empty());
        cx.simulate_keystrokes(keys);
        cx.run_until_parked();
        assert_eq!(
            take_events(api::RESPONSE),
            [json!({"id":id, "result":{"confirmed":confirmed}})]
        );
        assert!(cx.debug_bounds("plugin-confirmation").is_none());
        show(9, invocation, cx);
        assert_eq!(
            take_events(api::RESPONSE),
            [json!({"id":9, "error":"invalid_ui_invocation"})]
        );
    }
    right_click(&view, cx, Some(0));
    run_command(&view, cx, MenuCommand::Plugin(0));
    let invocation = take_commands()[0]["ui_invocation"].as_u64().unwrap();
    show(10, invocation, cx);
    assert!(cx.debug_bounds("plugin-confirmation").is_some());
    cx.update(|_, cx| revoke_confirmation(cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds("plugin-confirmation").is_none());
    assert!(take_events(api::RESPONSE).is_empty());
}

#[cfg(feature = "plugins")]
#[gpui::test]
fn plugin_text_prompt_returns_only_submitted_text(cx: &mut TestAppContext) {
    use iris_plugin_api as api;
    use serde_json::json;

    use crate::plugins::context_menu::tests::{
        install_prompt_and_notification, request, take_commands, take_events,
    };
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\work", vec![file("file.txt", 1)]);
    let (workspace, cx) = setup_workspace(cx, fs, r"C:\work");
    let view = workspace.update(cx, |workspace, _| workspace.active_view().clone());
    wait_until(cx, &view, "folder", loaded(r"C:\work"));
    cx.update(|_, cx| install_prompt_and_notification(cx));
    for (id, key, text) in [(1, "escape", json!(null)), (2, "enter", json!("a b"))] {
        right_click(&view, cx, Some(0));
        run_command(&view, cx, MenuCommand::Plugin(0));
        let invocation = take_commands()[0]["ui_invocation"].as_u64().unwrap();
        cx.update(|_, cx| {
            request(
                json!({
                    "id": id, "op": "prompt_text", "invocation": invocation, "title": "Filter name",
                    "body": "Name the rule.", "initial_value": "old", "max_length": 3
                }),
                cx,
            );
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("plugin-text-field").is_some());
        cx.simulate_input("toolong");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert!(cx.debug_bounds("plugin-text-field").is_some());
        assert!(take_events(api::RESPONSE).is_empty());
        cx.simulate_keystrokes("ctrl-a");
        cx.simulate_input("a b");
        assert!(take_events(api::RESPONSE).is_empty());
        cx.simulate_keystrokes(key);
        cx.run_until_parked();
        assert_eq!(
            take_events(api::RESPONSE),
            [json!({"id": id, "result": {"text": text}})]
        );
        assert!(cx.debug_bounds("plugin-text-field").is_none());
    }
}

#[cfg(feature = "plugins")]
#[gpui::test]
fn plugin_notification_is_non_modal_and_expires_without_queuing(cx: &mut TestAppContext) {
    use iris_plugin_api as api;
    use serde_json::json;

    use crate::plugins::context_menu::tests::{
        install_context_command, install_prompt_and_notification, request, take_events,
    };
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\work", vec![file("file.txt", 1)]);
    let (workspace, cx) = setup_workspace(cx, fs, r"C:\work");
    let view = workspace.update(cx, |workspace, _| workspace.active_view().clone());
    wait_until(cx, &view, "folder", loaded(r"C:\work"));
    let show = |id, cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            request(
                json!({"id": id, "op": "show_notification", "message": "Index ready."}),
                cx,
            );
        });
        cx.run_until_parked();
    };
    cx.update(|_, cx| install_context_command(cx));
    show(1, cx);
    assert_eq!(
        take_events(api::RESPONSE),
        [json!({"id": 1, "error": "permission_denied"})]
    );
    cx.update(|_, cx| install_prompt_and_notification(cx));
    let focus = cx.update(|window, cx| window.focused(cx));
    show(2, cx);
    assert_eq!(
        take_events(api::RESPONSE),
        [json!({"id": 2, "result": {"accepted": true}})]
    );
    assert!(cx.debug_bounds("plugin-notification").is_some());
    assert_eq!(focus, cx.update(|window, cx| window.focused(cx)));
    show(3, cx);
    assert_eq!(
        take_events(api::RESPONSE),
        [json!({"id": 3, "error": "notification_rate_limited"})]
    );
    cx.executor().advance_clock(Duration::from_secs(6));
    cx.run_until_parked();
    assert!(cx.debug_bounds("plugin-notification").is_none());
    cx.executor().advance_clock(Duration::from_secs(5));
    show(4, cx);
    assert_eq!(
        take_events(api::RESPONSE),
        [json!({"id": 4, "result": {"accepted": true}})]
    );
    assert!(cx.debug_bounds("plugin-notification").is_some());
}

#[cfg(feature = "plugins")]
#[gpui::test]
fn plugin_rename_runs_once_through_the_shell_for_the_selected_file(cx: &mut TestAppContext) {
    use iris_plugin_api as api;
    use serde_json::json;

    use crate::plugins::context_menu::tests::{
        install_file_command, request, take_commands, take_events,
    };
    use crate::plugins::file_operations::Kind;

    let fs = FakeFs::new();
    fs.insert_dir(r"C:\work", vec![file("file.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    let (workspace, cx) = setup_workspace_with(cx, fs, Arc::clone(&shell), r"C:\work");
    let view = workspace.update(cx, |workspace, _| workspace.active_view().clone());
    wait_until(cx, &view, "load", loaded(r"C:\work"));
    cx.update(|_, cx| install_file_command(Some(Kind::Rename), cx));
    right_click(&view, cx, Some(0));
    run_command(&view, cx, MenuCommand::Plugin(0));
    let events = take_commands();
    let invocation = events[0]["file_operation"]["invocation"].as_u64().unwrap();
    let operation_id = &events[0]["file_operation"]["operation_id"];
    assert_eq!(events[0]["file_operation"]["kind"], "rename");
    cx.update(|_, cx| {
        for id in 1..=2 {
            request(json!({
                "id": id, "op": "file_operation", "invocation": invocation, "new_name": "renamed.txt"
            }), cx);
        }
    });
    let expected = FileOp::Rename {
        path: r"C:\work\file.txt".into(),
        new_name: "renamed.txt".into(),
    };
    wait_until(cx, &view, "plugin rename completed", |view| {
        view.running.count() == 0 && !shell.ops().is_empty()
    });
    assert_eq!(shell.ops(), [expected]);
    let replies = take_events(api::RESPONSE);
    assert!(replies.contains(&json!({
        "id": 1, "result": {"status": "done", "undo_available": true, "operation_id": operation_id},
    })));
    assert!(
        replies
            .iter()
            .any(|reply| reply["id"] == 2 && reply["result"]["operation_id"] == *operation_id)
    );
}

#[cfg(feature = "plugins")]
#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "exercise one transform from the menu through cancellation and receipts"
)]
fn plugin_transform_reads_one_selection_and_commits_new_files(cx: &mut TestAppContext) {
    use std::cell::{Cell, RefCell};

    use iris_plugin_api as api;
    use serde_json::{Value, json};

    use crate::plugins::context_menu::tests::{
        install_transform_command, request, take_commands, take_events,
    };

    let temp = tempfile::tempdir().unwrap();
    let input = temp.path().join("input");
    let output = temp.path().join("output");
    std::fs::create_dir(&input).unwrap();
    std::fs::create_dir(&output).unwrap();
    let source = input.join("message.txt");
    std::fs::write(&source, b"hello\r\n").unwrap();
    let input_path = input.to_str().unwrap();
    let fs = FakeFs::new();
    fs.insert_dir(input_path, vec![file("message.txt", 7)]);
    let (workspace, cx) = setup_workspace(cx, fs, input_path);
    let view = workspace.update(cx, |workspace, _| workspace.active_view().clone());
    wait_until(cx, &view, "source folder", |explorer| {
        explorer.current_path().is_some_and(|path| path == input)
            && explorer.view().is_some_and(|entries| !entries.is_empty())
    });
    cx.update(|_, cx| install_transform_command(cx));
    right_click(&view, cx, Some(0));
    run_command(&view, cx, MenuCommand::Plugin(0));
    let commands = take_commands();
    let invocation = commands[0]["file_transform"]["invocation"]
        .as_u64()
        .unwrap();

    let wait_reply = |id, cx: &mut VisualTestContext| {
        let found = RefCell::new(None);
        wait_until(cx, &view, "transform reply", |_| {
            *found.borrow_mut() = take_events(api::RESPONSE)
                .into_iter()
                .find(|reply| reply["id"] == id);
            found.borrow().is_some()
        });
        found.into_inner().unwrap()
    };
    cx.update(|_, cx| {
        request(
            json!({
                "id": 1, "op": "file_transform_begin", "invocation": invocation,
            }),
            cx,
        );
    });
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|options| {
        assert!(options.directories && !options.files && !options.multiple);
        Some(vec![output.clone()])
    });
    let started = wait_reply(1, cx);
    let session = started["result"]["session"].as_u64().unwrap();
    assert_eq!(started["result"]["sources"][0]["name"], "message.txt");
    let sequence = Cell::new(1_u64);
    let run = |mut payload: Value, cx: &mut VisualTestContext| {
        let id = sequence.get() + 1;
        sequence.set(id);
        payload["id"] = json!(id);
        payload["session"] = json!(session);
        if payload.get("op").is_none() {
            payload["op"] = json!("file_transform");
        }
        cx.update(|_, cx| request(payload, cx));
        wait_reply(id, cx)
    };
    let read = run(
        json!({"action":"read","source":0,"offset":0,"length":7}),
        cx,
    );
    assert_eq!(read["result"]["hex"], "68656c6c6f0d0a");
    let outside = run(
        json!({"action":"read","source":1,"offset":0,"length":1}),
        cx,
    );
    assert_eq!(outside["error"], "invalid_transform_source");
    let escaped = run(
        json!({"action":"output","source":0,"name":"../out.txt"}),
        cx,
    );
    assert_eq!(escaped["error"], "invalid_transform_name");

    let create = |name, cx: &mut VisualTestContext| {
        let reply = run(json!({"action":"output","source":0,"name":name}), cx);
        reply["result"]["operation_id"].as_str().unwrap().to_owned()
    };
    let first = create("converted.txt", cx);
    let write = |token: &str, hex: &str, cx: &mut VisualTestContext| {
        run(
            json!({"action":"write","operation_id":token,"offset":0,"hex":hex}),
            cx,
        )
    };
    assert_eq!(write(&first, "48454c4c4f0a", cx)["result"]["offset"], 6);
    assert!(!output.join("converted.txt").exists());
    let commit = |token: &str, size: u64, cx: &mut VisualTestContext| {
        run(
            json!({"action":"commit","operation_id":token,"size":size}),
            cx,
        )
    };
    assert_eq!(commit(&first, 5, cx)["error"], "invalid_transform_size");
    assert_eq!(commit(&first, 6, cx)["result"]["status"], "done");
    assert_eq!(
        std::fs::read(output.join("converted.txt")).unwrap(),
        b"HELLO\n"
    );
    assert_eq!(std::fs::read(&source).unwrap(), b"hello\r\n");
    assert_eq!(
        run(
            json!({"op":"file_operation_status","operation_id":first}),
            cx
        )["result"]["status"],
        "done"
    );

    let collision = create("contested.txt", cx);
    assert_eq!(write(&first, "ff", cx)["error"], "invalid_transform_output");
    assert_eq!(write(&collision, "ff", cx)["result"]["offset"], 1);
    std::fs::write(output.join("contested.txt"), b"created while staging").unwrap();
    assert_eq!(
        commit(&collision, 1, cx)["result"]["status"],
        "destination_exists"
    );
    assert_eq!(
        std::fs::read(output.join("converted.txt")).unwrap(),
        b"HELLO\n"
    );
    assert_eq!(
        std::fs::read(output.join("contested.txt")).unwrap(),
        b"created while staging"
    );

    let abandoned = create("abandoned.txt", cx);
    assert_eq!(write(&abandoned, "ff", cx)["result"]["offset"], 1);
    assert_eq!(
        run(json!({"op":"file_transform_close"}), cx)["result"]["closing"],
        true
    );
    wait_until(cx, &view, "discarded staging", |_| {
        std::fs::read_dir(&output).unwrap().count() == 2
    });
}

#[cfg(feature = "plugins")]
fn click_plugin_popup(view: &Entity<Explorer>, cx: &mut VisualTestContext, level: usize) {
    cx.run_until_parked();
    let (popup, at) = view.update(cx, |explorer, _| {
        let menu = explorer.context_menu.open.as_ref().unwrap();
        let popup = menu.popup_for_test(level).unwrap().0;
        assert_eq!(menu.labels_at(level).len(), 1);
        (popup, menu.panel_for_test(level).0.unwrap().center())
    });
    let mut popup_cx = gpui::VisualTestContext::from_window(popup, &cx.cx);
    popup_cx.simulate_mouse_down(at, gpui::MouseButton::Left, gpui::Modifiers::none());
    popup_cx.simulate_mouse_up(at, gpui::MouseButton::Left, gpui::Modifiers::none());
    cx.run_until_parked();
    assert!(!cx.update(|_, cx| cx.windows().contains(&popup)));
}

#[cfg(feature = "plugins")]
#[gpui::test]
fn clicking_rename_in_the_native_context_submenu_opens_the_form(cx: &mut TestAppContext) {
    use crate::plugins::context_menu::tests::install_rename_form_command;
    use crate::plugins::settings_page::PluginSettingsWindow;

    let fs = FakeFs::new();
    fs.insert_dir(r"C:\work", vec![file("a.txt", 1)]);
    let (workspace, cx) = setup_workspace(cx, fs, r"C:\work");
    let view = workspace.update(cx, |workspace, _| workspace.active_view().clone());
    wait_until(cx, &view, "folder", loaded(r"C:\work"));
    cx.update(|_, cx| install_rename_form_command(cx));
    right_click(&view, cx, Some(0));
    super::popup_menus::highlight_row(cx, &t!("plugins.title"));
    cx.simulate_keystrokes("right");
    click_plugin_popup(&view, cx, 1);
    assert!(cx.update(|_, cx| {
        cx.windows()
            .into_iter()
            .any(|window| window.downcast::<PluginSettingsWindow>().is_some())
    }));
}

#[cfg(feature = "plugins")]
#[gpui::test]
fn plugin_rename_form_previews_latest_rule_and_applies_from_one_window(cx: &mut TestAppContext) {
    use crate::plugins::context_menu::tests::{
        install_rename_form_command, request, take_commands,
    };
    use crate::plugins::settings_page::PluginSettingsWindow;
    use serde_json::json;

    let fs = FakeFs::new();
    fs.insert_dir(r"C:\work", vec![file("a.txt", 1), file("b.txt", 2)]);
    let shell = Arc::new(FakeShell::default());
    let (workspace, cx) = setup_workspace_with(cx, fs, Arc::clone(&shell), r"C:\work");
    let view = workspace.update(cx, |workspace, _| workspace.active_view().clone());
    wait_until(cx, &view, "folder", loaded(r"C:\work"));
    cx.update(|_, cx| install_rename_form_command(cx));
    view.update(cx, |explorer, cx| {
        explorer.select_in_folder(
            Path::new(r"C:\work"),
            vec![Arc::from("a.txt"), Arc::from("b.txt")],
            cx,
        )
    });
    cx.run_until_parked();
    let button = cx.debug_bounds("plugin-toolbar").unwrap();
    cx.simulate_click(button.center(), gpui::Modifiers::none());
    click_plugin_popup(&view, cx, 0);
    let form = cx.update(|_, cx| {
        cx.windows()
            .into_iter()
            .find_map(|window| window.downcast::<PluginSettingsWindow>())
            .unwrap()
    });
    let mut dialog = gpui::VisualTestContext::from_window(form.into(), cx);
    let settle = |dialog: &mut gpui::VisualTestContext| {
        dialog.run_until_parked();
        dialog.update(|window, _| window.refresh());
        dialog.run_until_parked();
    };
    let advance = |dialog: &mut gpui::VisualTestContext| {
        dialog.executor().advance_clock(Duration::from_millis(200));
        settle(dialog);
    };
    settle(&mut dialog);
    assert!(dialog.debug_bounds("plugin-input-template").is_some());
    assert!(dialog.debug_bounds("plugin-rename-preview").is_some());
    assert!(dialog.debug_bounds("plugin-form-submit-disabled").is_some());
    advance(&mut dialog);
    let previous = take_commands().pop().unwrap();
    assert!(previous.get("file_operation").is_none());
    let field = dialog.debug_bounds("plugin-field-template").unwrap();
    dialog.simulate_click(field.center(), gpui::Modifiers::none());
    dialog.simulate_keystrokes("ctrl-a");
    let insert = dialog.debug_bounds("plugin-insert-template-0").unwrap();
    dialog.simulate_click(insert.center(), gpui::Modifiers::none());
    dialog.simulate_keystrokes("home");
    dialog.simulate_input("new_");
    settle(&mut dialog);
    advance(&mut dialog);
    let latest = take_commands().pop().unwrap();
    assert_eq!(latest["form_values"]["template"], "new_{name}");
    let respond =
        |dialog: &mut gpui::VisualTestContext, event: &serde_json::Value, names: [&str; 2]| {
            dialog.update(|_, cx| {
                request(
                    json!({
                        "id": 7, "op": "rename_form_preview",
                        "window_id": event["rename_preview"]["window_id"],
                        "revision": event["rename_preview"]["revision"],
                        "rows": [{"name": names[0]}, {"name": names[1]}]
                    }),
                    cx,
                );
            });
            settle(dialog);
        };
    respond(&mut dialog, &previous, ["old_a.txt", "old_b.txt"]);
    assert!(dialog.debug_bounds("plugin-form-submit-disabled").is_some());
    respond(&mut dialog, &latest, ["new_a.txt", "new_b.txt"]);
    assert!(shell.ops().is_empty());
    let rename = dialog.debug_bounds("plugin-form-submit").unwrap();
    dialog.simulate_click(rename.center(), gpui::Modifiers::none());
    dialog.run_until_parked();
    wait_until(cx, &view, "batch form rename", |view| {
        view.running.count() == 0 && !shell.ops().is_empty()
    });
    assert_eq!(
        shell.ops(),
        [FileOp::RenameMany {
            items: vec![
                (r"C:\work\a.txt".into(), "new_a.txt".into()),
                (r"C:\work\b.txt".into(), "new_b.txt".into()),
            ],
        }]
    );
}

#[cfg(feature = "plugins")]
#[gpui::test]
fn plugin_batch_rename_reports_items_in_selection_order(cx: &mut TestAppContext) {
    use iris_plugin_api as api;
    use serde_json::json;

    use crate::plugins::context_menu::tests::{
        install_batch_command, request, take_commands, take_events,
    };
    use crate::plugins::file_operations::Kind;

    let fs = FakeFs::new();
    fs.insert_dir(r"C:\work", vec![file("a.txt", 1), file("b.txt", 2)]);
    let shell = Arc::new(FakeShell::default());
    let (workspace, cx) = setup_workspace_with(cx, fs, Arc::clone(&shell), r"C:\work");
    let view = workspace.update(cx, |workspace, _| workspace.active_view().clone());
    wait_until(cx, &view, "folder", loaded(r"C:\work"));
    cx.update(|_, cx| install_batch_command(Kind::Rename, cx));
    view.update(cx, |explorer, cx| {
        explorer.select_in_folder(
            Path::new(r"C:\work"),
            vec![Arc::from("a.txt"), Arc::from("b.txt")],
            cx,
        )
    });
    cx.run_until_parked();
    let button = cx.debug_bounds("plugin-toolbar").unwrap();
    cx.simulate_click(button.center(), gpui::Modifiers::none());
    run_command(&view, cx, MenuCommand::ToolbarPlugin(0));
    let events = take_commands();
    let event = &events[0];
    let invocation = event["file_operation"]["invocation"].as_u64().unwrap();
    let operation_id = &event["file_operation"]["operation_id"];
    assert_eq!(event["file_operation"]["batch"], true);
    assert_eq!(event["context"]["selection"].as_array().unwrap().len(), 2);
    cx.update(|_, cx| {
        request(
            json!({
                "id": 1, "op": "file_operation", "invocation": invocation,
                "new_names": ["first.txt", "second.txt"]
            }),
            cx,
        );
    });
    wait_until(cx, &view, "batch rename", |view| {
        view.running.count() == 0 && !shell.ops().is_empty()
    });
    assert_eq!(
        shell.ops(),
        [FileOp::RenameMany {
            items: vec![
                (r"C:\work\a.txt".into(), "first.txt".into()),
                (r"C:\work\b.txt".into(), "second.txt".into())
            ],
        }]
    );
    assert_eq!(
        take_events(api::RESPONSE),
        [json!({
            "id": 1, "result": {
                "status": "done", "operation_id": operation_id, "undo_available": true, "items": [
                    {"source":r"C:\work\a.txt", "destination":r"C:\work\first.txt", "status":"done"},
                    {"source":r"C:\work\b.txt", "destination":r"C:\work\second.txt", "status":"done"}
                ]
            }
        })]
    );
}

#[cfg(feature = "plugins")]
#[gpui::test]
fn plugin_views_render_in_arke_and_follow_workspace_lifetimes(cx: &mut TestAppContext) {
    use iris_plugin_api as api;
    use serde_json::{Value, json};

    use crate::plugins::context_menu::tests::{
        install_view_command, request, revoke_views, take_commands, take_events,
    };
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\work", vec![file("a.txt", 1)]);
    let (workspace, cx) = setup_workspace(cx, fs, r"C:\work");
    let view = workspace.update(cx, |workspace, _| workspace.active_view().clone());
    wait_until(cx, &view, "folder", loaded(r"C:\work"));
    cx.update(|_, cx| install_view_command(cx));
    let call = |payload: Value, cx: &mut VisualTestContext| {
        cx.update(|_, cx| request(payload, cx));
        cx.run_until_parked();
        take_events(api::RESPONSE).remove(0)
    };
    let open = |title, placement, cx: &mut VisualTestContext| {
        right_click(&view, cx, Some(0));
        run_command(&view, cx, MenuCommand::Plugin(0));
        let invocation = take_commands()[0]["ui_invocation"].as_u64().unwrap();
        call(
            json!({
                "id": 1, "op": "open_view", "invocation": invocation, "title": title,
                "placement": placement, "rows": [{"kind":"text","text":"Current file"},
                    {"kind":"button","label":"Run","command":"inspect"}]
            }),
            cx,
        )["result"]
            .clone()
    };
    let side = open("Inspector", "sidebar", cx);
    assert!(cx.debug_bounds("plugin-sidebar-panels").is_some());
    let button = cx.debug_bounds("plugin-view-command").unwrap();
    cx.simulate_click(button.center(), gpui::Modifiers::none());
    assert_eq!(take_commands()[0]["view_id"], side["view_id"]);
    let tab = open("Report", "tab", cx);
    assert!(cx.debug_bounds("plugin-tab").is_some());
    let snapshot = workspace.update(cx, |workspace, cx| workspace.session_snapshot(cx));
    assert_eq!(cx.window_title().as_deref(), Some("Report - Iris"));
    assert_eq!(snapshot.tabs.len(), 1);
    assert_eq!(
        call(
            json!({
                "id": 2, "op": "update_view", "window_id": tab["window_id"], "view_id": tab["view_id"],
                "title": "Updated", "rows": [{"kind":"text","text":"Another file"}]
            }),
            cx
        )["result"]["updated"],
        true
    );
    assert_eq!(cx.window_title().as_deref(), Some("Updated - Iris"));
    cx.simulate_keystrokes("ctrl-w");
    cx.run_until_parked();
    assert!(cx.debug_bounds("plugin-tab").is_none());
    assert_eq!(
        call(
            json!({
                "id": 3, "op":"close_view", "window_id":tab["window_id"], "view_id":tab["view_id"]
            }),
            cx
        )["error"],
        "view_not_found"
    );
    assert_eq!(
        call(
            json!({
                "id": 4, "op":"close_view", "window_id":side["window_id"], "view_id":side["view_id"]
            }),
            cx
        )["result"]["closed"],
        true
    );
    assert!(cx.debug_bounds("plugin-sidebar-panels").is_none());
    let _ = open("Inspector again", "sidebar", cx);
    let _ = open("Report again", "tab", cx);
    cx.update(|_, cx| revoke_views(cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds("plugin-sidebar-panels").is_none());
    assert!(cx.debug_bounds("plugin-tab").is_none());
}

#[cfg(feature = "plugins")]
#[gpui::test]
fn plugin_transfers_are_bound_to_the_other_panes_folder(cx: &mut TestAppContext) {
    use iris_plugin_api as api;
    use serde_json::json;

    use crate::plugins::context_menu::tests::{
        install_file_command, request, take_commands, take_events,
    };
    use crate::plugins::file_operations::Kind;

    let fs = FakeFs::new();
    fs.insert_dir(r"C:\work", vec![file("file.txt", 1)]);
    for folder in [r"C:\out", r"C:\elsewhere"] {
        fs.insert_dir(folder, Vec::new());
    }
    let shell = Arc::new(FakeShell::default());
    let (workspace, cx) = setup_workspace_with(cx, fs, Arc::clone(&shell), r"C:\work");
    let left = workspace.update(cx, |workspace, _| workspace.active_view().clone());
    wait_until(cx, &left, "source folder", loaded(r"C:\work"));
    left.update(cx, |_, cx| cx.emit(ExplorerEvent::ToggleSplit));
    cx.run_until_parked();
    let right = workspace.update(cx, |workspace, _| workspace.pane_views()[1].clone());
    let navigate_peer = |folder: &'static str, cx: &mut VisualTestContext| {
        right.update(cx, |explorer, cx| {
            explorer.navigate(folder.into(), NavKind::New, cx);
        });
        wait_until(cx, &right, "destination folder", loaded(folder));
        cx.run_until_parked();
    };
    let invoke = |cx: &mut VisualTestContext| {
        right_click(&left, cx, Some(0));
        run_command(&left, cx, MenuCommand::Plugin(0));
        let events = take_commands();
        assert_eq!(events[0]["file_operation"]["destination"], r"C:\out");
        events[0]["file_operation"]["invocation"].as_u64().unwrap()
    };
    navigate_peer(r"C:\out", cx);
    cx.update(|_, cx| install_file_command(Some(Kind::Copy), cx));
    let stale = invoke(cx);
    navigate_peer(r"C:\elsewhere", cx);
    cx.update(|_, cx| {
        request(
            json!({"id": 1, "op": "file_operation", "invocation": stale}),
            cx,
        );
    });
    assert_eq!(
        take_events(api::RESPONSE),
        [json!({"id": 1, "error": "file_context_changed"})]
    );
    assert!(shell.ops().is_empty());
    navigate_peer(r"C:\out", cx);
    for (index, kind) in [Kind::Copy, Kind::Move].into_iter().enumerate() {
        cx.update(|_, cx| install_file_command(Some(kind), cx));
        let invocation = invoke(cx);
        cx.update(|_, cx| {
            request(
                json!({
                    "id": 2, "op": "file_operation", "invocation": invocation,
                    "destination": r"C:\elsewhere"
                }),
                cx,
            );
        });
        wait_until(cx, &left, "plugin transfer completed", |view| {
            view.running.count() == 0 && shell.ops().len() == index + 1
        });
        assert_eq!(take_events(api::RESPONSE)[0]["result"]["status"], "done");
    }
    assert_eq!(
        shell.ops(),
        [
            FileOp::Copy {
                sources: vec![r"C:\work\file.txt".into()],
                dest: r"C:\out".into()
            },
            FileOp::Move {
                sources: vec![r"C:\work\file.txt".into()],
                dest: r"C:\out".into()
            },
        ]
    );
}

/// Background menu: "New text document" picks a unique name (number before the extension) and
/// starts renaming. "Show more options" reads this folder's background menu.
#[gpui::test]
fn background_menu_new_text_file_and_more_options(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    let dir_path = Path::new(r"C:\t");
    let text_doc = t!("ops.new_text_file_name").into_owned();
    let second = format!("{text_doc} (2).txt");
    fs.insert_dir(dir_path, vec![file(&format!("{text_doc}.txt"), 0)]);
    let shell = Arc::new(FakeShell::default());
    apply_to_fake_fs(&fs, &shell);
    let (view, cx) = setup(cx, Arc::clone(&fs), Arc::clone(&shell), r"C:\t");
    wait_until(cx, &view, "load", loaded(r"C:\t"));
    wait_watcher(&fs, dir_path);

    right_click(&view, cx, None);
    let labels = menu_labels(&view, cx).unwrap();
    // New folder and New text document are in "New", at the top (#190).
    assert_eq!(labels[0], format!("{} ›", t!("menu.new")));
    super::popup_menus::highlight_row(cx, &t!("menu.new"));
    cx.simulate_keystrokes("right");
    assert_eq!(
        view.update(cx, |v, _| v
            .context_menu
            .open
            .as_ref()
            .map(|m| m.labels_at(1))),
        Some(vec![
            t!("menu.new_folder").into_owned(),
            t!("menu.new_text_file").into_owned()
        ])
    );
    assert_eq!(
        view.update(cx, |v, _| v
            .context_menu
            .open
            .as_ref()
            .and_then(|m| m.shortcut_at(1, 0))),
        Some("Ctrl+Shift+N"),
        "the shortcut stays on New folder"
    );
    cx.simulate_keystrokes("left");
    let more_options = format!("{} ›", t!("menu.more_options"));
    assert_eq!(labels.last(), Some(&more_options));
    wait_shell("background menu", || {
        !shell.background_menus.lock().is_empty()
    });
    assert_eq!(shell.background_menus.lock()[0], [PathBuf::from(r"C:\t")]);

    run_command(&view, cx, MenuCommand::NewTextFile);
    wait_until(cx, &view, "new file appears in rename mode", |v| {
        v.renaming
            .as_ref()
            .is_some_and(|r| &*r.name == second.as_str())
    });
    assert_eq!(
        shell.ops(),
        [FileOp::NewFile {
            parent: PathBuf::from(r"C:\t"),
            name: second.clone(),
        }]
    );
}

/// Shortcuts to folders open inside Iris; shortcuts to files go to the default app. The menu has
/// "Open file location" (select the target in its folder) and "Open with...".
#[gpui::test]
fn shortcuts_to_folders_open_inside_arke(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\s", vec![file("app.lnk", 1), file("Work.lnk", 1)]);
    fs.insert_dir(r"C:\target", vec![file("doc.txt", 1)]);
    fs.insert_dir(r"C:\apps", vec![file("a.exe", 1), file("tool.exe", 1)]);
    let shell = Arc::new(FakeShell::default());
    shell.shortcuts.lock().extend([
        (
            PathBuf::from(r"C:\s\Work.lnk"),
            PathBuf::from(r"C:\target"),
            true,
        ),
        (
            PathBuf::from(r"C:\s\app.lnk"),
            PathBuf::from(r"C:\apps\tool.exe"),
            false,
        ),
    ]);
    let (view, cx) = setup(cx, fs, Arc::clone(&shell), r"C:\s");
    wait_until(cx, &view, "load", loaded(r"C:\s"));

    right_click(&view, cx, Some(1));
    run_command(&view, cx, MenuCommand::Open);
    wait_until(cx, &view, "shortcut target folder", loaded(r"C:\target"));
    assert!(
        shell.opened.lock().is_empty(),
        "folder shortcuts should not go to Windows"
    );

    cx.simulate_keystrokes("alt-left");
    wait_until(cx, &view, "back", loaded(r"C:\s"));
    right_click(&view, cx, Some(0));
    let labels = menu_labels(&view, cx).unwrap();
    assert!(
        labels.contains(&t!("menu.open_file_location").into_owned()),
        "{labels:?}"
    );
    assert!(
        labels.contains(&t!("menu.choose_app").into_owned()),
        "{labels:?}"
    );
    run_command(&view, cx, MenuCommand::Open);
    wait_shell("file shortcut opened with the default app", || {
        !shell.opened.lock().is_empty()
    });
    assert_eq!(*shell.opened.lock(), [PathBuf::from(r"C:\s\app.lnk")]);

    right_click(&view, cx, Some(0));
    run_command(&view, cx, MenuCommand::OpenFileLocation);
    wait_until(cx, &view, "folder containing the target", |v| {
        loaded(r"C:\apps")(v) && selected_names(v) == ["tool.exe"]
    });
}

/// "Open with..." hands the one selected file to Windows' "Choose another app" dialog (the one
/// with "Always") off the UI thread. Folders and multi-selections don't offer it.
#[gpui::test]
fn open_with_opens_choose_another_app_for_one_file(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(
        r"C:\w",
        vec![dir("docs"), file("a.log", 1), file("b.log", 1)],
    );
    let shell = Arc::new(FakeShell::default());
    let (view, cx) = setup(cx, fs, Arc::clone(&shell), r"C:\w");
    wait_until(cx, &view, "load", loaded(r"C:\w"));
    // Order: docs, a.log, b.log.
    let choose = t!("menu.choose_app").into_owned();

    right_click(&view, cx, Some(1));
    let labels = menu_labels(&view, cx).expect("menu should be open");
    assert!(labels.contains(&choose), "{labels:?}");
    run_command(&view, cx, MenuCommand::ChooseApp);
    wait_shell("choose another app", || !shell.chose_app.lock().is_empty());
    assert_eq!(*shell.chose_app.lock(), [PathBuf::from(r"C:\w\a.log")]);
    assert!(
        shell.opened.lock().is_empty(),
        "the file should not also open with its current app"
    );

    cx.simulate_keystrokes("escape");
    right_click(&view, cx, Some(0));
    let labels = menu_labels(&view, cx).expect("menu should be open");
    assert!(!labels.contains(&choose), "folders: {labels:?}");

    cx.simulate_keystrokes("escape home down shift-down");
    right_click(&view, cx, Some(2));
    assert_eq!(
        view.update(cx, |v, _| selected_names(v)),
        ["a.log", "b.log"]
    );
    let labels = menu_labels(&view, cx).expect("menu should be open");
    assert!(!labels.contains(&choose), "several files: {labels:?}");
    assert_eq!(shell.chose_app.lock().len(), 1);
}

/// In cloud folders like OneDrive the menu offers "Always keep on this device" (checked when all
/// are kept, click again to undo) and "Free up space", run in the background. Not shown outside
/// cloud folders.
#[gpui::test]
fn cloud_folders_offer_keep_and_free_up_space(cx: &mut TestAppContext) {
    use crate::shell::CloudPin;
    const PINNED: u32 = 0x8_0000;
    let fs = FakeFs::new();
    fs.insert_dir(
        r"C:\od",
        vec![
            file("a.txt", 1),
            Entry::new("b.txt", EntryKind::File, 1, None, PINNED),
        ],
    );
    fs.insert_dir(r"C:\plain", vec![file("c.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    shell.extra_places.lock().push(Place {
        label: "OneDrive".into(),
        path: PathBuf::from(r"C:\od"),
        kind: PlaceKind::Cloud,
    });
    let (view, cx) = setup(cx, fs, Arc::clone(&shell), r"C:\od");
    wait_until(cx, &view, "load", |v| {
        loaded(r"C:\od")(v) && v.places.len() > 1
    });

    right_click(&view, cx, Some(0));
    let labels = menu_labels(&view, cx).unwrap();
    assert!(
        labels.contains(&t!("menu.keep_on_device").into_owned()),
        "{labels:?}"
    );
    assert!(
        labels.contains(&t!("menu.free_up_space").into_owned()),
        "{labels:?}"
    );
    run_command(&view, cx, MenuCommand::FreeUpSpace);
    wait_shell("free up space", || !shell.cloud_pins.lock().is_empty());
    assert_eq!(
        shell.cloud_pins.lock()[0],
        (vec![PathBuf::from(r"C:\od\a.txt")], CloudPin::Free)
    );

    // Already kept: checked, clicking again undoes it.
    right_click(&view, cx, Some(1));
    let checked = view.update(cx, |v, _| {
        v.context_menu.open.as_ref().unwrap().checked_labels()
    });
    assert_eq!(checked, [t!("menu.keep_on_device").into_owned()]);
    run_command(&view, cx, MenuCommand::KeepOnDevice);
    wait_shell("stop keeping on device", || {
        shell.cloud_pins.lock().len() == 2
    });
    assert_eq!(
        shell.cloud_pins.lock()[1],
        (vec![PathBuf::from(r"C:\od\b.txt")], CloudPin::Default)
    );

    cx.simulate_keystrokes("escape");
    view.update(cx, |v, cx| {
        v.navigate(PathBuf::from(r"C:\plain"), NavKind::New, cx);
    });
    wait_until(cx, &view, "plain folder", loaded(r"C:\plain"));
    right_click(&view, cx, Some(0));
    let labels = menu_labels(&view, cx).unwrap();
    assert!(
        !labels.contains(&t!("menu.free_up_space").into_owned()),
        "{labels:?}"
    );
}

/// Pinned Windows commands (including ones from submenus) appear right above "Show more options"
/// and still run in the background. Unpinning removes them from an open menu immediately.
#[gpui::test]
fn pinned_shell_commands_show_in_the_main_menu(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\p", vec![file("a.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    let (view, cx) = setup(cx, fs, Arc::clone(&shell), r"C:\p");
    wait_until(cx, &view, "load", loaded(r"C:\p"));
    cx.update(|_, cx| {
        crate::settings::SettingsStore::global(cx).update(cx, |s, cx| {
            s.update(
                |st| {
                    st.menu_pinned = vec![
                        "Send to › Desktop".into(),
                        "Missing".into(),
                        "Compress with 7-Zip".into(),
                    ];
                },
                cx,
            );
        });
    });
    right_click(&view, cx, Some(0));
    wait_until(cx, &view, "more options loaded", |v| {
        v.context_menu
            .open
            .as_ref()
            .is_some_and(|m| m.shell_state().0)
    });
    let more_options = format!("{} ›", t!("menu.more_options"));
    let labels = menu_labels(&view, cx).unwrap();
    let more = labels.iter().position(|l| *l == more_options).unwrap();
    assert_eq!(
        &labels[more - 4..more],
        ["—", "Desktop", "Missing", "Compress with 7-Zip"],
        "{labels:?}"
    );
    // A pinned verb missing from Windows must keep its slot, but
    // neither the keyboard nor a click may invoke it.
    let missing_enabled = view.update(cx, |v, _| {
        v.context_menu
            .open
            .as_ref()?
            .entries
            .iter()
            .find_map(|e| match e {
                crate::explorer::MenuEntryForTest::Item(item) if item.label == "Missing" => {
                    Some(item.enabled)
                }
                _ => None,
            })
    });
    assert_eq!(missing_enabled, Some(false));
    let session = view
        .update(cx, |v, _| {
            v.context_menu.open.as_ref().unwrap().shell_state().1
        })
        .unwrap();

    view.update(cx, |v, cx| v.toggle_shell_pin("Send to › Desktop", cx));
    let labels = menu_labels(&view, cx).unwrap();
    let more = labels.iter().position(|l| *l == more_options).unwrap();
    assert_eq!(
        &labels[more - 3..more],
        ["—", "Missing", "Compress with 7-Zip"],
        "{labels:?}"
    );
    assert_eq!(
        cx.update(|_, cx| crate::settings::SettingsStore::global(cx)
            .read(cx)
            .settings
            .menu_pinned
            .clone()),
        ["Missing", "Compress with 7-Zip"]
    );
    // The "Show more options" submenu is still complete and opens.
    cx.simulate_keystrokes("up right");
    assert_eq!(
        view.update(cx, |v, _| v
            .context_menu
            .open
            .as_ref()
            .map(|m| m.labels_at(1))),
        Some(vec![
            "Compress with 7-Zip".to_owned(),
            "—".to_owned(),
            "Send to ›".to_owned()
        ])
    );
    cx.simulate_keystrokes("left up enter");
    wait_shell("run pinned command", || {
        !shell.shell_invoked.lock().is_empty()
    });
    assert_eq!(*shell.shell_invoked.lock(), [(session, 1)]);
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    clippy::redundant_closure_for_method_calls,
    reason = "one scenario end to end; menu labels come through a closure over a private type"
)]
fn context_menu_items_selection_and_keyboard(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(
        r"C:\c",
        vec![
            dir("docs"),
            file("a.txt", 1),
            file("b.txt", 1),
            file("pack.zip", 1),
        ],
    );
    let shell = Arc::new(FakeShell::default());
    let (view, cx) = setup(cx, fs, Arc::clone(&shell), r"C:\c");
    wait_until(cx, &view, "load", loaded(r"C:\c"));
    // Order: docs, a.txt, b.txt, pack.zip.

    // Right-click an unselected archive: selects only it, and the menu offers extract.
    right_click(&view, cx, Some(3));
    assert_eq!(view.update(cx, |v, _| selected_names(v)), ["pack.zip"]);
    let labels = menu_labels(&view, cx).expect("menu should be open");
    assert!(
        labels.contains(&t!("menu.extract_to", name = "pack").into_owned()),
        "{labels:?}"
    );
    assert!(labels.contains(&t!("menu.extract_here").into_owned()));
    // The bottom is a row of icon buttons (like the Windows 11 menu), with "Show more options"
    // above it.
    let icon_row = format!(
        "[{} {} {} {}]",
        t!("menu.cut"),
        t!("menu.copy"),
        t!("menu.rename"),
        t!("menu.delete")
    );
    assert_eq!(labels.last(), Some(&icon_row));
    assert!(
        labels.contains(&format!("{} ›", t!("menu.more_options"))),
        "{labels:?}"
    );
    assert!(
        labels.contains(&t!("menu.properties").into_owned()),
        "{labels:?}"
    );
    assert!(
        !labels.contains(&t!("menu.open_new_window").into_owned()),
        "files should not offer \"Open in new window\""
    );
    // The menu has focus: Esc closes it.
    cx.simulate_keystrokes("escape");
    assert!(menu_labels(&view, cx).is_none());

    // Right-click inside a multi-selection keeps it.
    cx.simulate_keystrokes("home down shift-down");
    right_click(&view, cx, Some(2));
    assert_eq!(
        view.update(cx, |v, _| selected_names(v)),
        ["a.txt", "b.txt"]
    );
    let rename = t!("menu.batch_rename").into_owned();
    let rename_enabled = view.update(cx, |v, _| {
        v.context_menu.open.as_ref().and_then(|m| {
            m.entries.iter().find_map(|e| match e {
                crate::explorer::MenuEntryForTest::Actions(items) => items
                    .iter()
                    .find(|i| i.label == rename.as_str())
                    .map(|i| i.enabled),
                _ => None,
            })
        })
    });
    // Multi-item rename opens the PowerRename-style batch rename dialog.
    assert_eq!(rename_enabled, Some(true));

    // Copy as path (quoted, one per line) and "Show more options" (background thread).
    run_command(&view, cx, MenuCommand::CopyPath);
    wait_shell("copy path", || shell.clipboard_text.lock().is_some());
    assert_eq!(
        shell.clipboard_text.lock().as_deref(),
        Some("\"C:\\c\\a.txt\"\r\n\"C:\\c\\b.txt\"")
    );
    // "Show more options": the Windows menu is read in the background on open and placed in the
    // submenu (earlier menus were each read once too).
    right_click(&view, cx, Some(2));
    let shell_state = |v: &Explorer| v.context_menu.open.as_ref().map(|m| m.shell_state());
    wait_until(cx, &view, "more options loaded", |v| {
        shell_state(v).is_some_and(|(loaded, _)| loaded)
    });
    // Reads from earlier right-clicks run in the background and may be recorded after this one, so
    // don't check only the last entry.
    let wanted = vec![PathBuf::from(r"C:\c\a.txt"), PathBuf::from(r"C:\c\b.txt")];
    assert!(shell.system_menus.lock().contains(&wanted));
    let session = view.update(cx, |v, _| shell_state(v)).unwrap().1.unwrap();
    // The Windows menu is drawn as an Iris menu: arrow keys enter and leave submenus, and the
    // choice
    // is sent back to the background.
    let at = |v: &Explorer, level| {
        v.context_menu
            .open
            .as_ref()
            .map(|m| (m.depth(), m.labels_at(level)))
    };
    cx.simulate_keystrokes("up right");
    assert_eq!(
        view.update(cx, |v, _| at(v, 1)),
        Some((
            1,
            vec![
                "Compress with 7-Zip".to_owned(),
                "—".to_owned(),
                "Send to ›".to_owned()
            ]
        ))
    );
    cx.simulate_keystrokes("down right");
    assert_eq!(
        view.update(cx, |v, _| at(v, 2)),
        Some((2, vec!["Desktop".to_owned(), "Mail recipient".to_owned()]))
    );
    cx.simulate_keystrokes("left");
    assert_eq!(view.update(cx, |v, _| at(v, 1)).map(|(d, _)| d), Some(1));
    cx.simulate_keystrokes("right down enter");
    wait_shell("run Windows menu item", || {
        !shell.shell_invoked.lock().is_empty()
    });
    assert_eq!(*shell.shell_invoked.lock(), [(session, 3)]);
    assert!(view.update(cx, |v, _| v.context_menu.open.is_none()));
    assert!(
        !shell.shell_released.lock().contains(&session),
        "the invoked menu is released by the background thread"
    );
    // Closed without a choice: the background menu is released.
    right_click(&view, cx, Some(2));
    wait_until(cx, &view, "more options loaded", |v| {
        shell_state(v).is_some_and(|(loaded, _)| loaded)
    });
    let session = view.update(cx, |v, _| shell_state(v)).unwrap().1.unwrap();
    cx.simulate_keystrokes("escape");
    assert!(view.update(cx, |v, _| v.context_menu.open.is_none()));
    assert!(shell.shell_released.lock().contains(&session));

    // Empty space: selection cleared, folder menu.
    right_click(&view, cx, None);
    assert!(view.update(cx, |v, _| v.selection.is_empty()));
    let labels = menu_labels(&view, cx).unwrap();
    assert_eq!(labels.first(), Some(&format!("{} ›", t!("menu.new"))));
    cx.simulate_keystrokes("escape");

    // Keyboard: Shift+F10 opens the menu; Down x6 then Enter runs the sixth enabled item (after
    // "Add to shelf"). Cut, copy, rename and delete are in the icon row, and the keyboard uses
    // their shortcuts.
    *shell.clipboard_text.lock() = None;
    cx.simulate_keystrokes("home down shift-f10");
    assert!(menu_labels(&view, cx).is_some());
    cx.simulate_keystrokes("down down down down down down enter");
    wait_shell("copy path", || shell.clipboard_text.lock().is_some());
    assert_eq!(
        shell.clipboard_text.lock().as_deref(),
        Some("\"C:\\c\\a.txt\"")
    );
    assert!(menu_labels(&view, cx).is_none());
}

/// Items disabled under "Context menu" settings are hidden along with adjacent separators; basic
/// items stay.
#[gpui::test]
fn hidden_menu_items_leave_the_context_menu(cx: &mut TestAppContext) {
    use crate::settings::SettingsStore;
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\m", vec![dir("docs"), file("pack.zip", 1)]);
    let (view, cx) = setup(cx, fs, Arc::default(), r"C:\m");
    wait_until(cx, &view, "load", loaded(r"C:\m"));
    let new_tab = t!("menu.open_in_new_tab").into_owned();
    let compress = before_mark(&t!("menu.compress", name = MARK));
    let more_options = t!("menu.more_options").into_owned();
    right_click(&view, cx, Some(0));
    let before = menu_labels(&view, cx).unwrap();
    assert!(before.contains(&new_tab), "{before:?}");
    assert!(
        before.iter().any(|l| l.starts_with(compress.as_str())),
        "{before:?}"
    );
    assert!(
        before.iter().any(|l| l.starts_with(more_options.as_str())),
        "{before:?}"
    );
    cx.simulate_keystrokes("escape");

    cx.update(|_, cx| {
        SettingsStore::global(cx).update(cx, |s, cx| {
            s.update(
                |st| {
                    st.menu_hidden =
                        vec!["new_tab".into(), "archive".into(), "more_options".into()];
                },
                cx,
            );
        });
    });
    right_click(&view, cx, Some(0));
    let after = menu_labels(&view, cx).unwrap();
    assert!(!after.contains(&new_tab), "{after:?}");
    assert!(
        !after.iter().any(|l| l.starts_with(compress.as_str())),
        "{after:?}"
    );
    assert!(
        !after.iter().any(|l| l.starts_with(more_options.as_str())),
        "{after:?}"
    );
    assert!(after.iter().any(|l| *l == t!("menu.open")), "{after:?}");
    // Extract also falls under "compress and extract".
    cx.simulate_keystrokes("escape");
    right_click(&view, cx, Some(1));
    let zip = menu_labels(&view, cx).unwrap();
    let extract = [
        t!("menu.extract_here").into_owned(),
        t!("menu.extract_to", name = "pack").into_owned(),
    ];
    assert!(!zip.iter().any(|l| extract.contains(l)), "{zip:?}");
}

/// User-added apps appear under "Open with" and disappear once removed.
#[gpui::test]
fn custom_open_with_programs_show_in_the_menu(cx: &mut TestAppContext) {
    use crate::settings::SettingsStore;
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\ow", vec![file("a.txt", 1)]);
    let (view, cx) = setup(cx, fs, Arc::default(), r"C:\ow");
    wait_until(cx, &view, "load", loaded(r"C:\ow"));
    let set = |cx: &mut VisualTestContext, extra: Vec<PathBuf>| {
        cx.update(|_, cx| {
            SettingsStore::global(cx)
                .update(cx, |s, cx| s.update(|st| st.open_with_extra = extra, cx));
        });
    };
    set(cx, vec![PathBuf::from(r"C:\Tools\Notepad++\notepad++.exe")]);
    right_click(&view, cx, Some(0));
    let labels = menu_labels(&view, cx).unwrap();
    assert!(
        labels
            .iter()
            .any(|l| *l == t!("menu.open_with", name = "notepad++")),
        "{labels:?}"
    );
    cx.simulate_keystrokes("escape");
    set(cx, Vec::new());
    right_click(&view, cx, Some(0));
    let labels = menu_labels(&view, cx).unwrap();
    assert!(
        !labels.iter().any(|l| l.contains("notepad++")),
        "{labels:?}"
    );
}

/// #114: a menu taller than the screen stays inside its work area and scrolls; the keyboard brings
/// the highlighted row into view.
#[gpui::test]
fn a_menu_taller_than_the_screen_scrolls(cx: &mut TestAppContext) {
    use crate::popup::{Monitor, ScreenRect};
    use gpui::{px, size};
    let work = ScreenRect::new(0, 0, 1920, 260);
    crate::popup::set_test_monitors(vec![Monitor {
        bounds: work,
        work,
        scale: 1.,
    }]);
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\p", vec![file("a.txt", 1)]);
    let (view, cx) = setup(cx, fs, Arc::default(), r"C:\p");
    wait_until(cx, &view, "load", loaded(r"C:\p"));
    cx.simulate_resize(size(px(900.), px(600.)));
    cx.run_until_parked();
    right_click(&view, cx, Some(0));
    cx.run_until_parked();
    let panel = |cx: &mut VisualTestContext| {
        view.update(cx, |v, _| {
            v.context_menu.open.as_ref().unwrap().panel_for_test(0)
        })
    };
    let (bounds, offset) = panel(cx);
    let bounds = bounds.expect("menu drawn");
    assert!(bounds.size.height <= px(260.), "{bounds:?}");
    let placed = view
        .update(cx, |v, _| {
            v.context_menu.open.as_ref().unwrap().popup_for_test(0)
        })
        .and_then(|(_, placed)| placed)
        .expect("placed");
    assert!(
        placed.top >= work.top && placed.bottom <= work.bottom,
        "{placed:?}"
    );
    assert_eq!(offset, px(0.));
    // Up from nothing highlights the last row, at the bottom: the menu scrolls to it.
    cx.simulate_keystrokes("up");
    cx.run_until_parked();
    let (_, offset) = panel(cx);
    assert!(offset < px(0.), "scrolled down to the last row: {offset:?}");
}

#[gpui::test]
fn right_clicking_folder_offers_paste_into_folder(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\work", vec![dir("Sub"), file("note.txt", 4)]);
    fs.insert_dir(r"C:\work\Sub", Vec::new());
    let shell = Arc::new(FakeShell::default());
    let (view, cx) = setup(cx, fs, Arc::clone(&shell), r"C:\work");
    wait_until(cx, &view, "load", loaded(r"C:\work"));

    // Select `note.txt` (row 1) and copy to clipboard.
    cx.simulate_keystrokes("down down ctrl-c");
    wait_shell("copied note.txt", || shell.clipboard().is_some());

    // Right-click subfolder `Sub` (row 0).
    right_click(&view, cx, Some(0));
    let labels = menu_labels(&view, cx).unwrap();
    let paste = t!("menu.paste").into_owned();
    assert!(labels.iter().any(|l| l == &paste), "{labels:?}");

    run_command(&view, cx, MenuCommand::Paste);
    wait_until(cx, &view, "pasted into subfolder", |_| {
        !shell.ops().is_empty()
    });
    assert_eq!(
        shell.ops()[0],
        FileOp::Copy {
            sources: vec![PathBuf::from(r"C:\work\note.txt")],
            dest: PathBuf::from(r"C:\work\Sub"),
        }
    );
}
