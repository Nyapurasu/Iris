//! GPUI tests: settings, the report card and the first-run card.

use super::*;

#[gpui::test]
fn autostart_repairs_the_shortcut_when_settings_are_already_loaded(cx: &mut TestAppContext) {
    let shell = Arc::new(FakeShell::default());
    let (tx, writes) = flume::unbounded();
    *shell.autostart_writes.lock() = Some(tx);
    let services = Services {
        fs: FakeFs::new(),
        shell,
        remotes: crate::remote_shell::test_remotes(),
    };
    cx.update(|cx| {
        let store = crate::settings::SettingsStore::global(cx);
        store.update(cx, |s, cx| {
            s.update(|st| st.autostart = true, cx);
            s.mark_loaded(cx);
        });
        crate::follow_settings::follow_autostart_setting(&store, &services, cx);
    });
    cx.run_until_parked();
    assert_eq!(writes.recv_timeout(Duration::from_secs(3)), Ok(true));
    cx.update(|cx| {
        crate::settings::SettingsStore::global(cx).update(cx, |s, cx| {
            s.update(|st| st.autostart = false, cx);
        });
    });
    cx.run_until_parked();
    assert_eq!(writes.recv_timeout(Duration::from_secs(3)), Ok(false));
}

#[gpui::test]
fn autostart_waits_for_settings_on_slow_reads(cx: &mut TestAppContext) {
    let shell = Arc::new(FakeShell::default());
    let (tx, writes) = flume::unbounded();
    *shell.autostart_writes.lock() = Some(tx);
    let services = Services {
        fs: FakeFs::new(),
        shell,
        remotes: crate::remote_shell::test_remotes(),
    };
    let store = cx.update(|cx| {
        let store = crate::settings::SettingsStore::global(cx);
        crate::follow_settings::follow_autostart_setting(&store, &services, cx);
        store
    });
    cx.run_until_parked();
    assert!(writes.is_empty());
    cx.update(|cx| {
        store.update(cx, |s, cx| {
            s.update(|st| st.autostart = true, cx);
            s.mark_loaded(cx);
        });
    });
    cx.run_until_parked();
    assert_eq!(writes.recv_timeout(Duration::from_secs(3)), Ok(true));
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "exercises opening video conversion from selected files and queueing presets"
)]
fn video_conversion_opens_from_selected_video_files(cx: &mut TestAppContext) {
    use crate::video_conversion::{Preset, Resolution};
    use gpui::px;

    crate::extensions::video_tools::install_for_ui_test();
    let fs = FakeFs::new();
    fs.insert_dir(
        r"C:\video",
        vec![file("a.MTS", 1), file("b.m2ts", 2), file("c.txt", 3)],
    );
    let (ws, cx) = setup_workspace(cx, fs, r"C:\video");
    cx.simulate_resize(gpui::size(px(1200.), px(800.)));
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "video folder", loaded(r"C:\video"));
    right_click(&view, cx, Some(2));
    assert!(
        !menu_labels(&view, cx)
            .unwrap()
            .iter()
            .any(|label| label == "Convert video")
    );
    cx.simulate_keystrokes("escape");

    right_click(&view, cx, Some(0));
    assert!(
        menu_labels(&view, cx)
            .unwrap()
            .iter()
            .any(|label| label == "Convert video")
    );
    run_command(&view, cx, MenuCommand::ConvertVideos);
    cx.run_until_parked();
    screen::connect(cx);
    let confirm_disabled = |cx: &mut VisualTestContext| {
        let screen = screen::Screen::read(cx);
        screen
            .nodes()
            .find(|node| node.made_as("video-confirm-settings"))
            .unwrap()
            .json()["aria"]["disabled"]
            .as_bool()
            .unwrap_or_default()
    };
    assert!(confirm_disabled(cx));
    assert!(cx.debug_bounds("video-tools-status").is_some());
    assert!(cx.debug_bounds("video-pick-tools").is_none());
    assert!(cx.debug_bounds("video-pick-output").is_some());
    assert!(cx.debug_bounds("video-start").is_some());
    assert_eq!(ws.update(cx, |ws, _| ws.tab_views().count()), 1);
    let queue = cx.debug_bounds("video-queue").unwrap();
    let options = cx.debug_bounds("video-output-options").unwrap();
    assert!(options.left() > queue.right());
    let panel = cx.debug_bounds("video-conversion-panel").unwrap();
    click_drawn(cx, "video-preset-2");
    assert!(cx.debug_bounds("video-resolution").is_none());
    assert_eq!(cx.debug_bounds("video-conversion-panel"), Some(panel));
    assert!(!confirm_disabled(cx));
    click_drawn(cx, "video-preset-1");
    assert!(cx.debug_bounds("video-resolution").is_some());
    ws.update(cx, |ws, cx| ws.set_video_conversion_media_for_test(cx));
    cx.run_until_parked();
    assert_eq!(cx.debug_bounds("video-conversion-panel"), Some(panel));
    click_drawn(cx, "video-resolution-more");
    assert!(cx.debug_bounds("video-resolution-choice-0").is_some());
    click_drawn(cx, "video-resolution-choice-1");
    assert!(cx.debug_bounds("video-resolution-choice-0").is_none());
    click_drawn(cx, "video-quality-advanced");
    assert!(cx.debug_bounds("video-quality-choice-0").is_some());
    click_drawn(cx, "video-quality-choice-0");
    assert!(cx.debug_bounds("video-quality-choice-0").is_none());
    click_drawn(cx, "video-output-name");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("Edited");
    let queued = |cx: &mut VisualTestContext| {
        ws.update(cx, |ws, cx| ws.video_conversion_inputs_for_test(cx))
    };
    assert!(queued(cx)[0].options.preset == Preset::Mp4);
    click_drawn(cx, "video-confirm-settings");
    let saved = &queued(cx)[0];
    assert!(saved.options.preset == Preset::Webm);
    assert!(saved.options.resolution == Resolution::Limit(720));
    assert_eq!(saved.name.as_deref(), Some("Edited"));
    assert!(confirm_disabled(cx));
    click_drawn(cx, "video-output-name");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("Revised");
    assert!(!confirm_disabled(cx));
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("Edited");
    assert!(confirm_disabled(cx));
    cx.simulate_resize(gpui::size(px(600.), px(800.)));
    cx.run_until_parked();
    let queue = cx.debug_bounds("video-queue").unwrap();
    let options = cx.debug_bounds("video-output-options").unwrap();
    assert!(options.top() > queue.bottom());
    assert!(options.right() < px(600.));
    click_drawn(cx, "video-add-files");
    cx.simulate_path_prompt_response(|options| {
        assert!(options.files && options.multiple && !options.directories);
        Some(vec![
            r"C:\video\a.MTS".into(),
            r"C:\video\b.m2ts".into(),
            r"C:\video\c.txt".into(),
        ])
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("video-queue-row-1").is_some());
    assert!(cx.debug_bounds("video-queue-row-2").is_none());
    let row = cx.debug_bounds("video-queue-row-0").unwrap();
    assert!(row.size.height <= px(54.));
    click_drawn_with(
        cx,
        "video-queue-row-1",
        gpui::Modifiers {
            control: true,
            ..gpui::Modifiers::none()
        },
    );
    assert!(cx.debug_bounds("video-output-name").is_none());
    assert!(confirm_disabled(cx));
    click_drawn(cx, "video-preset-2");
    assert!(queued(cx)[1].options.preset == Preset::Mp4);
    click_drawn(cx, "video-confirm-settings");
    let saved = queued(cx);
    assert!(
        saved
            .iter()
            .all(|input| input.options.preset == Preset::MkvCopy)
    );
    assert_eq!(saved[0].name.as_deref(), Some("Edited"));
    assert_eq!(saved[1].name, None);
    assert!(confirm_disabled(cx));
    click_drawn(cx, "video-queue-row-1");
    click_drawn(cx, "video-remove-selected");
    assert_eq!(queued(cx).len(), 1);
    assert!(cx.debug_bounds("video-queue-row-1").is_none());
    ws.update(cx, |ws, cx| ws.set_video_conversion_progress_for_test(cx));
    cx.run_until_parked();
    click_drawn(cx, "video-close");
    assert!(cx.debug_bounds("video-tools-status").is_none());
    let bar = cx.debug_bounds("video-background-progress").unwrap();
    let fill = cx.debug_bounds("video-background-progress-fill").unwrap();
    assert!((fill.size.width - bar.size.width * 0.6).abs() < px(1.));
    click_drawn(cx, "video-show");
    assert!(cx.debug_bounds("video-tools-status").is_some());
}

#[gpui::test]
fn video_conversion_animates_without_resizing(cx: &mut TestAppContext) {
    crate::extensions::video_tools::install_for_ui_test();
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\video", vec![file("a.mts", 1)]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\video");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "video folder", loaded(r"C:\video"));
    right_click(&view, cx, Some(0));
    crate::motion::force_for_test(true);
    cx.update(|_, cx| cx.set_reduce_motion(false));
    run_command(&view, cx, MenuCommand::ConvertVideos);
    cx.run_until_parked();
    let start = cx.debug_bounds("video-conversion-panel").unwrap();

    let advance = |cx: &mut VisualTestContext, time: Duration| {
        cx.executor().advance_clock(time);
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    };
    advance(cx, Duration::from_millis(250));
    let rest = cx.debug_bounds("video-conversion-panel").unwrap();
    assert_eq!(start.size, rest.size);
    assert!(start.top() > rest.top(), "{start:?} -> {rest:?}");

    ws.update(cx, |ws, cx| ws.set_video_conversion_progress_for_test(cx));
    click_drawn(cx, "video-close");
    assert_eq!(cx.debug_bounds("video-conversion-panel"), Some(rest));
    assert!(cx.debug_bounds("video-background-progress").is_none());
    advance(cx, crate::motion::EXIT / 2);
    let leaving = cx.debug_bounds("video-conversion-panel").unwrap();
    assert_eq!(leaving.size, rest.size);
    assert!(leaving.top() > rest.top(), "{rest:?} -> {leaving:?}");

    advance(cx, crate::motion::EXIT + Duration::from_millis(24));
    assert!(cx.debug_bounds("video-conversion-panel").is_none());
    assert!(cx.debug_bounds("video-background-progress").is_some());
    click_drawn(cx, "video-show");
    let reopened = cx.debug_bounds("video-conversion-panel").unwrap();
    assert_eq!(reopened.size, rest.size);
    assert!(reopened.top() > rest.top());
    crate::motion::force_for_test(false);
}

/// Accent hex field: shows the current color, applies only complete codes, and follows changes
/// made elsewhere. The actual color is process-wide and other tests run concurrently, so only the
/// setting is checked here; conversion is tested in theme.
#[gpui::test]
fn accent_hex_field_applies_complete_codes(cx: &mut TestAppContext) {
    use crate::settings::{Accent, SettingsStore};
    use gpui::Focusable;
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\o", vec![file("a.txt", 1)]);
    let (ws, cx) = setup_workspace_with(cx, fs, Arc::new(FakeShell::default()), r"C:\o");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(r"C:\o"));
    let set = |cx: &mut VisualTestContext, accent: Accent| {
        cx.update(|_, cx| {
            SettingsStore::global(cx).update(cx, |s, cx| s.update(|st| st.accent = accent, cx));
        });
        cx.run_until_parked();
    };
    let chosen = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| SettingsStore::global(cx).read(cx).settings.accent)
    };

    set(cx, Accent::Color(0x8e_4ec6));
    cx.dispatch_action(crate::workspace::OpenSettings);
    cx.run_until_parked();
    settings_category(cx, &t!("settings.appearance"));
    let first = cx.debug_bounds("accent-0").unwrap();
    let next = cx.debug_bounds("accent-1").unwrap();
    assert_eq!(next.left() - first.right(), crate::theme::s_4());
    let custom = cx
        .debug_bounds("custom-accent")
        .expect("custom accent button");
    cx.simulate_click(custom.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    assert!(cx.debug_bounds("accent-code").is_some());
    let input = read_settings(&ws, cx, |p, _| p.accent_input_for_test())
        .expect("settings page should have a hex field");
    assert_eq!(input.update(cx, |i, _| i.text().to_string()), "#8E4EC6");
    cx.update(|window, cx| {
        let handle = input.focus_handle(cx);
        window.focus(&handle, cx);
    });
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("#0078d");
    cx.run_until_parked();
    assert_eq!(
        chosen(cx),
        Accent::Color(0x8e_4ec6),
        "incomplete hex code should not apply"
    );
    cx.simulate_input("4");
    cx.run_until_parked();
    assert_eq!(chosen(cx), Accent::Color(0x8e_4ec6));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(chosen(cx), Accent::Color(0x0078d4));
    assert!(cx.debug_bounds("accent-code").is_none());

    // A pointer selection updates the draft and Escape discards it.
    cx.simulate_click(custom.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    for id in ["accent-spectrum", "accent-brightness"] {
        let at = cx.debug_bounds(id).unwrap().center();
        cx.simulate_click(at, gpui::Modifiers::none());
        cx.run_until_parked();
    }
    assert_ne!(input.update(cx, |i, _| i.text().to_string()), "#0078D4");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("accent-code").is_none());
    assert_eq!(chosen(cx), Accent::Color(0x0078d4));
    // Done commits the color shown by the picker.
    cx.simulate_click(custom.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    let spectrum = cx.debug_bounds("accent-spectrum").unwrap();
    cx.simulate_click(spectrum.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    let expected = input.update(cx, |i, _| Accent::parse_hex(&i.committed_text()).unwrap());
    let done = cx.debug_bounds("close-accent").unwrap();
    cx.simulate_click(done.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    assert_eq!(chosen(cx), Accent::Color(expected));
    assert!(cx.debug_bounds("accent-code").is_none());
    // The closed hex field follows swatch changes.
    set(cx, Accent::Color(0x2e_8b3a));
    assert_eq!(input.update(cx, |i, _| i.text().to_string()), "#2E8B3A");
    set(cx, Accent::Color(0x0000_67c1));
    assert_eq!(input.update(cx, |i, _| i.text().to_string()), "#0067C1");
    set(cx, Accent::IrisPurple);
    assert_eq!(input.update(cx, |i, _| i.text().to_string()), "#595BE8");
}

#[gpui::test]
fn tint_picker_is_independent_and_all_theme_choices_are_available(cx: &mut TestAppContext) {
    use crate::settings::{SettingsStore, ThemeMode, Tint};
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\o", vec![file("a.txt", 1)]);
    let (_ws, cx) = setup_workspace_with(cx, fs, Arc::new(FakeShell::default()), r"C:\o");
    cx.simulate_resize(gpui::size(gpui::px(1250.), gpui::px(1800.)));
    cx.dispatch_action(crate::workspace::OpenSettings);
    cx.run_until_parked();
    settings_category(cx, &t!("settings.appearance"));
    let settings = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| SettingsStore::global(cx).read(cx).settings.clone())
    };
    let click = |cx: &mut VisualTestContext, id: &'static str| {
        let bounds = cx.debug_bounds(id).expect(id);
        cx.simulate_click(bounds.center(), gpui::Modifiers::none());
        cx.run_until_parked();
    };
    click(cx, "theme-1");
    assert_eq!(settings(cx).theme, ThemeMode::Dark);
    click(cx, "theme-3");
    assert_eq!(settings(cx).dark_shade, crate::settings::DarkShade::Pure);
    click(cx, "theme-4");
    assert_eq!(settings(cx).theme, ThemeMode::System);
    let accent = settings(cx).accent;
    click(cx, "custom-tint");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("#3377aa");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(settings(cx).tint, Tint::Color(0x3377aa));
    assert_eq!(settings(cx).accent, accent);
    click(cx, "tint-strength");
    assert!((45..=55).contains(&settings(cx).tint_strength));
    click(cx, "tint-1");
    assert_eq!(settings(cx).tint, Tint::Accent);
}

/// "Show in folder" of other programs only reaches Iris through the folder handler setting, so its
/// description says so in every language (#215).
#[test]
fn takeover_setting_mentions_show_in_folder() {
    for (locale, phrase) in [
        ("en", "Show in folder"),
        (
            "zh-TW",
            "\u{5728}\u{8CC7}\u{6599}\u{593E}\u{4E2D}\u{986F}\u{793A}",
        ),
        (
            "zh-CN",
            "\u{5728}\u{6587}\u{4EF6}\u{5939}\u{4E2D}\u{663E}\u{793A}",
        ),
    ] {
        let text = rust_i18n::t!("settings.takeover_desc", locale = locale).into_owned();
        assert!(text.contains(phrase), "{locale}: {text}");
    }
}

/// Settings backup: export to Downloads (a temp folder here); importing after changes restores
/// the exported state and can be undone. JSON that isn't Iris settings isn't applied.
#[gpui::test]
fn settings_export_import_and_undo(cx: &mut TestAppContext) {
    use crate::settings::{Density, SettingsStore};
    let tmp_dir = tempfile::tempdir().unwrap();
    let sandbox = tmp_dir.path().to_path_buf();
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\b", vec![file("a.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    shell.extra_places.lock().push(Place {
        label: "Downloads".into(),
        path: sandbox.clone(),
        kind: PlaceKind::Folder(KnownFolder::Downloads),
    });
    let (ws, cx) = setup_workspace_with(cx, fs, Arc::clone(&shell), r"C:\b");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", |v| {
        loaded(r"C:\b")(v) && v.places.len() > 1
    });
    let density = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| SettingsStore::global(cx).read(cx).settings.density)
    };
    let set_density = |cx: &mut VisualTestContext, d: Density| {
        cx.update(|_, cx| {
            SettingsStore::global(cx).update(cx, |s, cx| s.update(|st| st.density = d, cx));
        });
    };
    // The card's result line, as a screen reader hears it (with any other message read out).
    let notes = |cx: &mut VisualTestContext| -> Vec<String> {
        let screen = screen::Screen::read(cx);
        screen
            .nodes()
            .filter(|n| matches!(n.role(), "Status" | "Alert"))
            .map(|n| n.label().to_owned())
            .collect()
    };
    let wait_note = |cx: &mut VisualTestContext, what: &str, pred: &dyn Fn(&str) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            cx.run_until_parked();
            if notes(cx).iter().any(|n| pred(n.as_str())) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for: {what} {:?}",
                notes(cx)
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    };

    let exported_prefix = before_mark(&t!("backup.exported", path = MARK));
    let imported_prefix = before_mark(&t!("backup.imported", name = MARK));
    set_density(cx, Density::Compact);
    cx.dispatch_action(crate::workspace::OpenSettings);
    cx.run_until_parked();
    settings_category(cx, &t!("settings.general"));
    expand_card(cx, &t!("backup.title"));
    press_as(cx, "Button", &t!("backup.export"));
    wait_note(cx, "export", &|n| n.starts_with(exported_prefix.as_str()));
    let exported: Vec<PathBuf> = std::fs::read_dir(&sandbox)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(exported.len(), 1, "{exported:?}");
    let file_name = exported[0]
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert!(
        file_name.starts_with(&*t!("backup.file_stem"))
            && Path::new(&file_name)
                .extension()
                .is_some_and(|e| e == "json"),
        "{file_name}"
    );

    // Change, then import: back to the exported state.
    set_density(cx, Density::Comfortable);
    browse_to_import(cx, &shell, exported[0].clone());
    wait_note(cx, "import", &|n| n.starts_with(imported_prefix.as_str()));
    assert_eq!(density(cx), Density::Compact);

    // Undo restores the pre-import state.
    press_as(cx, "Button", &t!("backup.undo"));
    assert_eq!(density(cx), Density::Comfortable);

    // Other JSON isn't applied.
    let other = sandbox.join("package.json");
    std::fs::write(&other, br#"{"name": "x"}"#).unwrap();
    browse_to_import(cx, &shell, other);
    wait_note(cx, "rejected", &|n| n.contains(&*t!("backup.not_iris")));
    assert_eq!(density(cx), Density::Comfortable);
}

/// Picks `path` in the file dialog that the backup card's Browse opens, and waits for the dialog
/// (which runs off the UI thread) to be done.
fn browse_to_import(cx: &mut VisualTestContext, shell: &FakeShell, path: PathBuf) {
    shell.picks.lock().push(Some(path));
    press_as(cx, "Button", &t!("settings.browse"));
    wait_shell_in(cx, "the file dialog", || shell.picks.lock().is_empty());
}

/// Settings › Search: while "Search this PC" is off, the settings that depend on it are covered
/// and clicks don't reach them; once it is on they work.
#[gpui::test]
fn search_settings_need_search_this_pc(cx: &mut TestAppContext) {
    use crate::settings::SettingsStore;
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\o", vec![file("a.txt", 1)]);
    let (_ws, cx) = setup_workspace(cx, fs, r"C:\o");
    let skip_build = |cx: &mut VisualTestContext| settings(cx).search_skip_build_dirs;
    cx.dispatch_action(crate::workspace::OpenSettings);
    cx.run_until_parked();
    settings_category(cx, &t!("settings.search"));
    cx.run_until_parked();
    assert!(settings(cx).global_search, "enabled by default");
    cx.update(|_, cx| {
        crate::settings::SettingsStore::global(cx)
            .update(cx, |s, cx| s.update(|st| st.global_search = false, cx));
    });
    cx.run_until_parked();
    assert!(!settings(cx).global_search);
    let click_switch = |cx: &mut VisualTestContext| {
        let bounds = cx
            .debug_bounds("search-skip-build")
            .expect("the skip build folders switch should be drawn");
        cx.simulate_click(bounds.center(), gpui::Modifiers::none());
        cx.run_until_parked();
    };
    click_switch(cx);
    assert!(!skip_build(cx), "covered while whole-PC search is off");

    cx.update(|_, cx| {
        SettingsStore::global(cx).update(cx, |s, cx| s.update(|st| st.global_search = true, cx));
    });
    cx.run_until_parked();
    click_switch(cx);
    assert!(skip_build(cx), "works once whole-PC search is on");
}

/// Settings › Search with whole-PC search off: the dimmed sections ignore clicks, but the wheel
/// over them still scrolls the page.
#[gpui::test]
fn the_wheel_over_dimmed_settings_scrolls_the_page(cx: &mut TestAppContext) {
    use gpui::{ScrollDelta, ScrollEvent, point, px};
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\o", vec![file("a.txt", 1)]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\o");
    cx.simulate_resize(gpui::size(px(1200.), px(500.)));
    cx.dispatch_action(crate::workspace::OpenSettings);
    cx.run_until_parked();
    settings_category(cx, &t!("settings.search"));
    cx.run_until_parked();
    assert!(settings(cx).global_search, "enabled by default");
    cx.update(|_, cx| {
        crate::settings::SettingsStore::global(cx)
            .update(cx, |s, cx| s.update(|st| st.global_search = false, cx));
    });
    cx.run_until_parked();
    assert!(!settings(cx).global_search);
    let page = |cx: &mut VisualTestContext| {
        read_settings(&ws, cx, |p, _| p.scroll_for_test())
            .expect("settings should be open")
            .0
    };
    assert_eq!(page(cx), px(0.));
    let over = cx
        .debug_bounds("search-skip-build")
        .expect("the skip build folders switch should be drawn")
        .center();
    cx.simulate_event(ScrollEvent {
        position: over,
        delta: ScrollDelta::Pixels(point(px(0.), px(-200.))),
        ..ScrollEvent::default()
    });
    cx.run_until_parked();
    assert!(
        page(cx) < px(0.),
        "the page should scroll, got {:?}",
        page(cx)
    );
}

#[gpui::test]
fn frequent_folders_are_ranked_and_excluded_only_on_click(cx: &mut TestAppContext) {
    use crate::global_search::{GlobalSearch, Roots};
    use crate::settings::SettingsStore;
    let root = Path::new(r"C:\indexed");
    let fs = FakeFs::new();
    // A directory entry alone leaves read_dir returning NotFound. Complete
    // the initial scan of accessible folders before emitting live events.
    for name in ["busy", "other", "boundary"] {
        fs.insert_dir(root.join(name), vec![]);
    }
    fs.insert_dir(r"C:\view", vec![]);
    let shell = Arc::new(FakeShell::default());
    let (ws, cx) = setup_workspace_with(
        cx,
        std::sync::Arc::clone(&fs),
        std::sync::Arc::clone(&shell),
        r"C:\view",
    );
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    cx.update(|_, cx| {
        GlobalSearch::init(
            Arc::<FakeFs>::clone(&fs),
            shell,
            Roots::Fixed(vec![root.to_owned()]),
            None,
            cx,
        );
        SettingsStore::global(cx)
            .update(cx, |store, cx| store.update(|s| s.global_search = true, cx));
    });
    wait_until_app(cx, &view, "published index and live watcher", |_, cx| {
        fs.watcher_count(root) > 0
            && GlobalSearch::global(cx).is_some_and(|g| g.read(cx).status.count.is_some())
    });
    fs.emit_changed(root, &[r"boundary\file"; 200]);
    fs.emit_changed(root, &[r"busy\file"; 207]);
    fs.emit_changed(root, &[r"other\file"; 201]);
    let busy = root.join("busy");
    let other = root.join("other");
    cx.update(|_, cx| {
        assert_eq!(
            GlobalSearch::global(cx)
                .unwrap()
                .read(cx)
                .frequent_folders(),
            [(busy.clone(), 207), (other.clone(), 201)]
        );
    });
    assert!(settings(cx).search_excluded.is_empty());
    cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(2200.)));
    cx.dispatch_action(crate::workspace::OpenSettings);
    cx.run_until_parked();
    settings_category(cx, &t!("settings.search"));
    let bounds = |cx: &mut VisualTestContext, id: &'static str| {
        cx.debug_bounds(id)
            .unwrap_or_else(|| panic!("missing {id}"))
    };
    let status = bounds(cx, "index-update-now").center();
    let first = bounds(cx, r"exclude-frequent-C:\indexed\busy").center();
    let second = bounds(cx, r"exclude-frequent-C:\indexed\other").center();
    let excluded = bounds(cx, "index-exclude-add").center();
    assert!(status.y < first.y && first.y < second.y && second.y < excluded.y);
    scroll_setting_into_view(cx, r"exclude-frequent-C:\indexed\busy");
    click_drawn(cx, r"exclude-frequent-C:\indexed\busy");
    cx.run_until_parked();
    assert_eq!(settings(cx).search_excluded, [busy]);
    assert!(
        cx.debug_bounds(r"exclude-frequent-C:\indexed\busy")
            .is_none()
    );
    assert!(
        cx.debug_bounds(r"exclude-frequent-C:\indexed\other")
            .is_some()
    );
}

/// Settings › Search: a service installed by another version of Iris offers Update next to
/// Remove, and says why; an up-to-date one shows only Remove.
#[gpui::test]
fn an_outdated_search_service_offers_an_update(cx: &mut TestAppContext) {
    use crate::settings::SettingsStore;
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\o", vec![file("a.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    let (_ws, cx) = setup_workspace_with(cx, Arc::clone(&fs), Arc::clone(&shell), r"C:\o");
    cx.update(|_, cx| {
        crate::global_search::GlobalSearch::init(
            Arc::clone(&fs) as Arc<dyn iris_core::Fs>,
            Arc::clone(&shell) as Arc<dyn crate::shell::Shell>,
            crate::global_search::Roots::Fixed(vec![PathBuf::from(r"C:\")]),
            None,
            cx,
        );
        SettingsStore::global(cx).update(cx, |s, cx| s.update(|st| st.global_search = true, cx));
    });
    cx.dispatch_action(crate::workspace::OpenSettings);
    cx.run_until_parked();
    settings_category(cx, &t!("settings.search"));
    let set = |cx: &mut VisualTestContext, outdated: Option<&str>| {
        cx.update(|_, cx| {
            let global = crate::global_search::GlobalSearch::global(cx).expect("global search");
            global.update(cx, |g, cx| {
                g.service_installed = Some(true);
                g.service_outdated = outdated.map(str::to_owned);
                cx.notify();
            });
            cx.refresh_windows();
        });
        cx.run_until_parked();
    };
    set(cx, None);
    assert!(cx.debug_bounds("search-service").is_some(), "Remove");
    assert!(cx.debug_bounds("search-service-update").is_none());
    set(cx, Some("0.5.2"));
    assert!(cx.debug_bounds("search-service-update").is_some(), "Update");
    assert!(cx.debug_bounds("search-service").is_some(), "Remove stays");
}

/// Settings › Startup: while "Open folders in Iris" is on and programs running as administrator
/// still open File Explorer, the setting's row says so with "Fix", which asks for approval again
/// (#451, #629). Not while the setting is off, not once they reach Iris, and "Fix" can't be
/// pressed while a prompt is up.
#[gpui::test]
fn admin_programs_line_offers_a_fix_while_the_setting_is_on(cx: &mut TestAppContext) {
    use crate::platform::takeover::{
        AdminProgramsJob, AdminProgramsStatus, set_admin_programs_for_test,
    };
    use crate::settings::SettingsStore;
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\o", vec![file("a.txt", 1)]);
    let (_ws, cx) = setup_workspace(cx, fs, r"C:\o");
    cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(1400.)));
    let missing = AdminProgramsStatus {
        missing: true,
        busy: false,
    };
    let jobs = cx.update(|_, cx| set_admin_programs_for_test(missing, cx));
    cx.dispatch_action(crate::workspace::OpenSettings);
    cx.run_until_parked();
    settings_category(cx, &t!("settings.general"));
    cx.run_until_parked();
    assert!(!settings(cx).open_folders_in_iris, "off by default");
    assert!(
        cx.debug_bounds("takeover-admin-fix").is_none(),
        "setting off"
    );

    let turn = |cx: &mut VisualTestContext, on: bool| {
        cx.update(|_, cx| {
            SettingsStore::global(cx)
                .update(cx, |s, cx| s.update(|st| st.open_folders_in_iris = on, cx));
        });
        cx.run_until_parked();
    };
    turn(cx, true);
    let fix = cx
        .debug_bounds("takeover-admin-fix")
        .expect("the line and Fix show while the setting is on");
    cx.simulate_click(fix.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    assert_eq!(jobs.try_recv().ok(), Some(AdminProgramsJob::Register));

    // While the prompt is up, Fix is shown but does nothing.
    let busy_jobs = cx.update(|_, cx| {
        set_admin_programs_for_test(
            AdminProgramsStatus {
                missing: true,
                busy: true,
            },
            cx,
        )
    });
    cx.run_until_parked();
    let fix = cx
        .debug_bounds("takeover-admin-fix")
        .expect("still shown while busy");
    cx.simulate_click(fix.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    assert!(busy_jobs.try_recv().is_err(), "disabled while busy");

    let _ = cx.update(|_, cx| set_admin_programs_for_test(AdminProgramsStatus::default(), cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds("takeover-admin-fix").is_none(), "reached");

    let _ = cx.update(|_, cx| set_admin_programs_for_test(missing, cx));
    turn(cx, false);
    assert!(cx.debug_bounds("takeover-admin-fix").is_none(), "off again");
}

/// Settings › About › Show settings file shows the file in Iris, selected, and leaves
/// File Explorer alone (someone who opens folders in Iris expects Iris there too).
#[gpui::test]
fn the_settings_file_is_shown_in_arke(cx: &mut TestAppContext) {
    let path = crate::settings::default_path().expect("APPDATA is set");
    let dir = path.parent().expect("settings folder").to_path_buf();
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\o", vec![file("a.txt", 1)]);
    fs.insert_dir(
        dir.to_str().expect("UTF-8 path"),
        vec![file("folder_views.json", 1), file("settings.json", 1)],
    );
    let shell = Arc::new(FakeShell::default());
    let (ws, cx) = setup_workspace_with(cx, fs, Arc::clone(&shell), r"C:\o");
    cx.dispatch_action(crate::workspace::OpenSettings);
    cx.run_until_parked();
    settings_category(cx, &t!("settings.about"));
    cx.run_until_parked();
    let button = cx
        .debug_bounds("reveal-settings")
        .expect("the settings file card should be drawn");
    cx.simulate_click(button.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    let folder = dir.to_str().expect("UTF-8 path").to_owned();
    wait_until(cx, &view, "the settings folder", loaded(&folder));
    assert_eq!(view.update(cx, |v, _| selected_names(v)), ["settings.json"]);
    assert!(
        cx.debug_bounds("reveal-settings").is_none(),
        "Settings closes"
    );
    assert!(
        shell.revealed.lock().is_empty(),
        "File Explorer isn't opened"
    );
}

#[gpui::test]
fn the_report_card_copies_only_the_preview(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\o", vec![file("a.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    let (_ws, cx) = setup_workspace_with(cx, fs, Arc::clone(&shell), r"C:\o");
    // Tall enough that the whole card is in view.
    cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(2400.)));
    cx.dispatch_action(crate::workspace::OpenSettings);
    cx.run_until_parked();
    settings_category(cx, &t!("settings.about"));
    expand_card(cx, &t!("report.title"));
    cx.update(|_, cx| Workspace::set_report_text_for_test("sample report".into(), cx));
    scroll_setting_into_view(cx, "report-copy");
    assert!(cx.debug_bounds("report-email-copy").is_none());
    assert!(cx.debug_bounds("report-save").is_some());
    click_drawn(cx, "report-copy");
    wait_shell_in(cx, "the copy", || shell.clipboard_text.lock().is_some());
    assert_eq!(
        shell.clipboard_text.lock().as_deref(),
        Some("sample report")
    );
}

/// Settings › About › Report a problem: the wheel over the report text scrolls the text, not the
/// page, until the text reaches its end; then the page takes over.
#[gpui::test]
fn the_wheel_over_the_report_scrolls_the_report_first(cx: &mut TestAppContext) {
    use gpui::{ScrollDelta, ScrollEvent, point, px};
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\o", vec![file("a.txt", 1)]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\o");
    // Short enough that the page itself scrolls.
    cx.simulate_resize(gpui::size(px(1200.), px(600.)));
    cx.dispatch_action(crate::workspace::OpenSettings);
    cx.run_until_parked();
    settings_category(cx, &t!("settings.about"));
    expand_card(cx, &t!("report.title"));
    let report: Vec<String> = (0..200).map(|i| format!("- line {i}")).collect();
    cx.update(|_, cx| Workspace::set_report_text_for_test(report.join("\n"), cx));
    cx.run_until_parked();
    let offsets = |cx: &mut VisualTestContext| {
        read_settings(&ws, cx, |p, _| p.scroll_for_test()).expect("settings should be open")
    };
    let preview = |cx: &mut VisualTestContext| {
        cx.debug_bounds("report-preview")
            .expect("the report text should be drawn")
    };
    let wheel = |cx: &mut VisualTestContext, at: gpui::Point<gpui::Pixels>, dy: f32| {
        cx.simulate_event(ScrollEvent {
            position: at,
            delta: ScrollDelta::Pixels(point(px(0.), px(dy))),
            ..ScrollEvent::default()
        });
        cx.run_until_parked();
    };
    assert_eq!(offsets(cx), (px(0.), px(0.)));

    // Above the report (still below the window's edge), the wheel scrolls the page, which brings
    // the report into view.
    let area = cx.debug_bounds("settings-scroll").unwrap();
    let above = point(area.left() + px(8.), area.center().y);
    wheel(cx, above, -400.);
    let (page, text) = offsets(cx);
    assert!(page < px(0.), "the page scrolls: {page:?}");
    assert_eq!(text, px(0.));

    // Over the report, the report scrolls and the page stays.
    scroll_setting_into_view(cx, "report-preview");
    let (page, _) = offsets(cx);
    let over = preview(cx).center();
    wheel(cx, over, -60.);
    let (still, text) = offsets(cx);
    assert!(text < px(0.), "the report text scrolls: {text:?}");
    assert_eq!(still, page, "the page stays put");
    // Back up too.
    wheel(cx, over, 30.);
    assert_eq!(offsets(cx), (page, text + px(30.)));
    let text = text + px(30.);

    // At the end of the text, the page scrolls instead.
    for _ in 0..100 {
        let over = preview(cx).center();
        wheel(cx, over, -60.);
    }
    let (after, end) = offsets(cx);
    assert!(end < text, "{end:?}");
    assert!(after < page, "then the page scrolls: {after:?}");
}

/// Browse buttons: the file dialog runs off the UI thread with a filter for the card, and the
/// chosen file is applied; Cancel changes nothing.
#[gpui::test]
fn browse_buttons_apply_the_chosen_file(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\o", vec![file("a.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    let (_ws, cx) = setup_workspace_with(cx, fs, Arc::clone(&shell), r"C:\o");
    cx.dispatch_action(crate::workspace::OpenSettings);
    cx.run_until_parked();
    // Browse on the card shown, with `pick` chosen in the dialog (`None`: Cancel).
    let browse = |cx: &mut VisualTestContext, pick: Option<&str>| {
        shell.picks.lock().push(pick.map(PathBuf::from));
        press_as(cx, "Button", &t!("settings.browse"));
        let deadline = Instant::now() + Duration::from_secs(20);
        while !shell.picks.lock().is_empty() {
            assert!(Instant::now() < deadline, "file dialog never ran");
            std::thread::sleep(Duration::from_millis(10));
        }
        // Let the result come back to the UI thread.
        for _ in 0..20 {
            cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(5));
        }
    };

    settings_category(cx, &t!("settings.appearance"));
    expand_card(cx, &t!("settings.background"));
    browse(cx, None);
    assert_eq!(
        settings(cx).background_image,
        None,
        "cancel changes nothing"
    );
    browse(cx, Some(r"C:\pics\sky.png"));
    assert_eq!(
        settings(cx).background_image,
        Some(PathBuf::from(r"C:\pics\sky.png"))
    );
    let request = shell.pick_requests.lock().last().cloned().unwrap();
    assert!(request.patterns.contains("*.png"), "{request:?}");

    settings_category(cx, &t!("settings.context_menu"));
    browse(cx, Some(r"C:\tools\editor.exe"));
    assert_eq!(
        settings(cx).open_with_extra,
        vec![PathBuf::from(r"C:\tools\editor.exe")]
    );
    let request = shell.pick_requests.lock().last().cloned().unwrap();
    assert_eq!(request.patterns, "*.exe");
}

/// Settings › About › Remove Iris: the confirmation opens over the page, "Keep my settings"
/// toggles, and Esc closes it without removing anything.
#[cfg(windows)]
#[gpui::test]
fn uninstall_asks_before_removing(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\o", vec![file("a.txt", 1)]);
    let (_ws, cx) = setup_workspace(cx, fs, r"C:\o");
    cx.dispatch_action(crate::workspace::OpenSettings);
    cx.run_until_parked();
    settings_category(cx, &t!("settings.about"));
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("uninstall-open").is_some(),
        "the About page shows the remove button"
    );
    assert!(
        cx.debug_bounds("about-source").is_some() && cx.debug_bounds("about-licenses").is_some(),
        "the license line links to the source code and the license texts"
    );
    press_as(cx, "Button", &t!("uninstall.button"));
    assert_eq!(uninstall_asked(cx), Some(false));
    assert!(cx.debug_bounds("uninstall-confirm").is_some());
    let keep = cx
        .debug_bounds("uninstall-keep")
        .expect("the keep settings box is drawn");
    cx.simulate_click(keep.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    assert_eq!(uninstall_asked(cx), Some(true));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(uninstall_asked(cx), None);
    assert!(
        cx.debug_bounds("uninstall-open").is_some(),
        "Esc closes the dialog, not the settings page"
    );
}

/// Whether the Remove Iris confirmation is shown, as a screen reader finds it, and then whether
/// its "Keep my settings" box is ticked.
#[cfg(windows)]
fn uninstall_asked(cx: &mut VisualTestContext) -> Option<bool> {
    screen::connect(cx);
    let screen = screen::Screen::read(cx);
    let title = t!("uninstall.confirm_title");
    let dialog = screen
        .nodes()
        .find(|n| matches!(n.role(), "Dialog" | "AlertDialog") && n.label() == title)?;
    let keep = t!("uninstall.keep");
    let ticked = dialog
        .descendants()
        .into_iter()
        .find(|n| n.label() == keep)
        .expect("the confirmation has the keep settings box")
        .toggled()
        == Some("True");
    Some(ticked)
}

/// The first-run card stays in the bottom right while it slides in: the slide sets `left` and
/// `top`, which on the placed box itself pinned it to the top left, as tall as the window (tests run
/// The first-run wizard renders as a large centered modal over a full-window veil and stays
/// centered across motion ticks.
#[gpui::test]
fn first_run_card_stays_in_the_corner_with_motion_on(cx: &mut TestAppContext) {
    use crate::settings::SettingsStore;
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\o", vec![file("a.txt", 1)]);
    let (_ws, cx) = setup_workspace(cx, fs, r"C:\o");
    crate::motion::force_for_test(true);
    cx.simulate_resize(gpui::size(gpui::px(1600.), gpui::px(1000.)));
    cx.update(|_, cx| {
        SettingsStore::global(cx).update(cx, |s, cx| {
            s.set_first_run_for_test(true);
            cx.notify();
        });
    });
    for wait in [0, 50, 400] {
        cx.executor().advance_clock(Duration::from_millis(wait));
        cx.run_until_parked();
        let veil = cx
            .debug_bounds("welcome-veil")
            .expect("the veil covers the window");
        assert_eq!(veil.size, gpui::size(gpui::px(1600.), gpui::px(1000.)));
        let b = cx.debug_bounds("welcome").expect("the modal is drawn");
        assert!(
            b.size.width >= gpui::px(700.)
                && b.size.height >= gpui::px(420.)
                && (b.center().x - gpui::px(800.)).abs() < gpui::px(24.)
                && (b.center().y - gpui::px(500.)).abs() < gpui::px(24.),
            "after {wait} ms: {b:?}"
        );
    }
    crate::motion::force_for_test(false);
}

/// "Skip setup" closes the guide for good without adding anything.
#[gpui::test]
fn first_run_card_can_be_dismissed(cx: &mut TestAppContext) {
    use crate::settings::SettingsStore;
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\o", vec![file("a.txt", 1)]);
    let (_ws, cx) = setup_workspace(cx, fs, r"C:\o");
    cx.update(|_, cx| {
        SettingsStore::global(cx).update(cx, |s, cx| {
            s.set_first_run_for_test(true);
            cx.notify();
        });
    });
    cx.run_until_parked();
    let bounds = cx.debug_bounds("welcome-skip").expect("the card is shown");
    cx.simulate_click(bounds.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    let s = settings(cx);
    assert!(!s.start_menu && !s.autostart && s.start_menu_offered);
    assert!(s.onboarding_done, "not shown again on this first run");
    assert!(cx.debug_bounds("welcome").is_none());
}

/// Settings › Files › Copy and move: the dropdown for a drag with no key held opens on the current
/// choice, and picking the other one changes the setting (the store writes it to disk).
#[gpui::test]
fn the_drag_default_dropdown_shows_and_changes_the_setting(cx: &mut TestAppContext) {
    use crate::explorer::drop_policy::DragDefault;
    use crate::settings::SettingsStore;
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\o", vec![file("a.txt", 1)]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\o");
    // Tall enough that the whole Files page is in view.
    cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(4000.)));
    cx.update(|_, cx| {
        SettingsStore::global(cx).update(cx, |s, cx| {
            s.update(|st| st.drag_default = DragDefault::Copy, cx);
        });
    });
    cx.dispatch_action(crate::workspace::OpenSettings);
    cx.run_until_parked();
    settings_category(cx, &t!("settings.files"));
    cx.run_until_parked();
    let cursor = |cx: &mut VisualTestContext| {
        read_settings(&ws, cx, |p, _| p.dropdown_cursor_for_test())
            .flatten()
            .expect("the list is open")
    };

    scroll_setting_into_view(cx, "drag-default");
    click_drawn(cx, "drag-default");
    cx.run_until_parked();
    assert_eq!(cursor(cx), (1, false), "the list opens on \"Always copy\"");

    cx.simulate_keystrokes("up");
    assert_eq!(cursor(cx), (0, true));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(settings(cx).drag_default, DragDefault::Explorer);
    assert_eq!(
        read_settings(&ws, cx, |p, _| p.dropdown_cursor_for_test()).flatten(),
        None,
        "Enter closes the list"
    );
}

#[gpui::test]
fn video_extension_install_prompts_for_bundled_or_local_ffmpeg(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\o", vec![file("a.txt", 1)]);
    let (_ws, cx) = setup_workspace(cx, fs, r"C:\o");
    cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(800.)));
    cx.dispatch_action(crate::workspace::OpenSettings);
    cx.run_until_parked();
    settings_category(cx, &t!("extensions.title"));
    cx.run_until_parked();

    let trigger = if cx.debug_bounds("video-extension-install").is_some() {
        "video-extension-install"
    } else {
        "video-extension-change"
    };
    click_drawn(cx, trigger);
    assert!(cx.debug_bounds("video-install-dialog").is_some());
    assert!(cx.debug_bounds("video-install-bundled").is_some());
    assert!(cx.debug_bounds("video-install-local").is_some());

    click_drawn(cx, "video-install-local");
    assert!(cx.debug_bounds("video-install-browse").is_some());

    click_drawn(cx, "video-install-cancel");
    assert!(cx.debug_bounds("video-install-dialog").is_none());
}
