use super::*;
use gpui::TestAppContext;
use iris_core::{Entry, EntryKind, fake::FakeFs};

#[gpui::test]
fn search_off_preserves_launcher_sources_and_enter_does_not_enable_index(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::text_input::bind_keys(cx);
        bind_keys(cx);
    });
    let (view, cx) = cx.add_window_view(|w, cx| {
        let catalog = cx.new(|_| Catalog {
            apps: vec![Row {
                label: "MyApp".into(),
                file: None,
                detail: "App".into(),
                target: Target::App("demo".into()),
            }],
            ..Default::default()
        });
        Launcher::new(catalog, Arc::new(crate::platform::SystemShell), None, w, cx)
    });
    cx.simulate_input("MyApp");
    cx.run_until_parked();
    let cad = cx.debug_bounds("format-option-0").unwrap().center();
    cx.simulate_click(cad, gpui::Modifiers::none());
    view.update(cx, |v, _| assert!(v.formats_active()));
    cx.update(|_, cx| {
        SettingsStore::global(cx).update(cx, |s, cx| s.update(|s| s.global_search = false, cx));
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("launcher-file-formats").is_none());
    view.update(cx, |v, _| {
        assert!(v.formats.is_empty() && v.files.is_empty());
        assert!(v.rows.iter().any(|r| matches!(r.target, Target::App(_))));
    });
    cx.simulate_input("zzznotfound");
    cx.run_until_parked();
    view.update(cx, |v, _| {
        assert!(v.rows[v.selected].target == Target::SearchSettings);
    });
    cx.simulate_keystrokes("enter");
    cx.update(|_, cx| {
        let s = &SettingsStore::global(cx).read(cx).settings;
        assert!(!s.global_search && s.launcher_results.files);
        GlobalSearch::enable(cx);
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("launcher-file-formats").is_some());
}

#[gpui::test]
fn launcher_offers_the_industry_formats_as_unselected_shortcuts(cx: &mut TestAppContext) {
    use crate::search_formats::Industry;
    use iris_core::index_query::{FileFormat, SoftwareFormat};

    let (view, cx) = cx.add_window_view(|w, cx| {
        let catalog = cx.new(|_| Catalog::default());
        Launcher::new(catalog, Arc::new(crate::platform::SystemShell), None, w, cx)
    });
    cx.update(|_, cx| {
        SettingsStore::global(cx).update(cx, |store, cx| {
            store.update(
                |settings| settings.search_industry = Industry::Architecture,
                cx,
            );
        });
    });
    cx.run_until_parked();
    assert!(view.update(cx, |v, _| v.formats.is_empty()));
    assert!(cx.debug_bounds("launcher-file-formats").is_none());
    cx.simulate_input(" ");
    cx.run_until_parked();
    assert!(cx.debug_bounds("launcher-file-formats").is_none());
    cx.simulate_input("drawing");
    cx.run_until_parked();
    assert!(cx.debug_bounds("launcher-file-formats").is_some());
    assert!(cx.debug_bounds("format-option-4").is_none());
    let cad = cx.debug_bounds("format-option-0").unwrap().center();
    cx.simulate_click(cad, gpui::Modifiers::none());
    assert_eq!(
        view.update(cx, |v, _| v.formats.clone()),
        vec![FileFormat::Software(SoftwareFormat::Cad)],
    );
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "exercise one index across edits, scrolling, and ranking"
)]
fn launcher_searches_apps_and_indexes_without_rewalking_shares(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        crate::text_input::bind_keys(cx);
        bind_keys(cx);
    });
    let fs = FakeFs::new();
    let file = |name: &str| Entry::new(name.to_owned(), EntryKind::File, 1, None, 0);
    let mut local: Vec<_> = (0..137)
        .map(|i| file(&format!("bulk-note-{i:03}.txt")))
        .collect();
    local.extend([
        file("invoice-local.txt"),
        file("invoice-viewer.exe"),
        file("shutdown"),
    ]);
    fs.insert_dir(r"C:\docs", local);
    let network = PathBuf::from(r"\\nas\team");
    fs.insert_dir(&network, vec![file("invoice-network.txt")]);
    let global = cx.update(|cx| {
        let st = SettingsStore::global(cx);
        st.update(cx, |s, cx| {
            s.update(
                |s| {
                    s.global_search = true;
                    s.search_network_auto = false;
                    s.search_network = vec![network.clone()];
                },
                cx,
            );
        });
        GlobalSearch::init(
            Arc::clone(&fs) as Arc<dyn iris_core::Fs>,
            Arc::new(crate::platform::SystemShell),
            crate::global_search::Roots::Fixed(vec![PathBuf::from(r"C:\docs")]),
            None,
            cx,
        )
    });
    let (view, cx) = cx.add_window_view(|w, cx| {
        let catalog = cx.new(|_| Catalog {
            apps: vec![Row {
                label: "Invoice Viewer".into(),
                file: None,
                detail: "App".into(),
                target: Target::App("test".into()),
            }],
            paths: Arc::new(std::collections::HashMap::from([(
                iris_core::path::key(std::path::Path::new(r"C:\docs\invoice-viewer.exe")),
                "test".into(),
            )])),
            ..Default::default()
        });
        Launcher::new(catalog, Arc::new(crate::platform::SystemShell), None, w, cx)
    });
    let deadline = Instant::now() + Duration::from_secs(15);
    while !global.update(cx, |g, _| g.total_count().unwrap_or(0) >= 2) {
        assert!(Instant::now() < deadline, "test indexes did not finish");
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(200));
        std::thread::sleep(Duration::from_millis(10));
    }
    let visits = fs.read_dir_calls();
    assert!(view.update(cx, |v, _| v.rows.is_empty()));
    cx.simulate_input("invoi");
    cx.simulate_input("ce");
    loop {
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(60));
        if view.update(cx, |view, _| view.files.len() == 2) {
            break;
        }
        assert!(Instant::now() < deadline, "file results did not arrive");
        std::thread::sleep(Duration::from_millis(5));
    }
    view.update(cx, |view, _| {
        assert!(view.rows.iter().any(|r| r.label == "Invoice Viewer"));
        assert!(view.rows.iter().any(|r| r.label == "invoice-network.txt"));
        assert!(view.rows.iter().any(|r| r.label == "invoice-local.txt"));
    });
    cx.run_until_parked();
    let option = cx.debug_bounds("format-option-0").unwrap();
    let bar = cx.debug_bounds("launcher-file-formats").unwrap();
    assert!(bar.contains(&option.center()));
    cx.simulate_click(option.center(), gpui::Modifiers::none());
    loop {
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(60));
        if view.update(cx, |view, _| view.rows.len() == 2 && view.formats_active()) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "format-filtered files did not arrive"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(view.update(cx, |v, _| v.rows.iter().all(|r| {
        std::path::Path::new(r.label.as_str())
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("txt"))
    })));
    cx.simulate_keystrokes("ctrl-a backspace");
    loop {
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(60));
        if view.update(cx, |v, _| v.files.len() >= 64) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "format-only search did not return files"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    let remove = cx.debug_bounds("format-option-0").unwrap().center();
    cx.simulate_click(remove, gpui::Modifiers::none());
    assert!(view.update(cx, |v, _| v.formats.is_empty() && v.rows.is_empty()));
    cx.run_until_parked();
    assert!(cx.debug_bounds("launcher-file-formats").is_none());
    cx.simulate_input("invoice");
    cx.run_until_parked();
    let more = cx.debug_bounds("format-more").unwrap().center();
    cx.simulate_click(more, gpui::Modifiers::none());
    cx.run_until_parked();
    let add = cx.debug_bounds("format-add").unwrap().center();
    cx.simulate_click(add, gpui::Modifiers::none());
    cx.simulate_input(".exe");
    cx.simulate_keystrokes("enter");
    loop {
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(60));
        if view.update(cx, |v, _| {
            v.rows.iter().any(|row| row.label == "invoice-viewer.exe")
        }) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "registered executable missing from file results"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    let remove = cx.debug_bounds("format-option-3").unwrap().center();
    cx.simulate_click(remove, gpui::Modifiers::none());
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("bulk-note");
    loop {
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(80));
        let done = view.update(cx, |v, cx| {
            if v.files.len() == 137 {
                return true;
            }
            if v.next_page.is_some() {
                v.select(v.rows.len() - 1, cx);
            }
            false
        });
        if done {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "scrolling did not fetch subsequent pages: {:?}",
            view.update(cx, |v, cx| (
                v.input.read(cx).committed_text(),
                v.files.len(),
                v.page,
                v.next_page
            ))
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    // A display cap counts eligible results; even a whole excluded first page
    // must not hide the last eligible file.
    let exclusions = view.update(cx, |v, _| {
        v.files
            .iter()
            .take(136)
            .filter_map(|(_, r)| r.exclusion())
            .collect::<Vec<_>>()
    });
    let store = cx.cx.update(SettingsStore::global);
    store.update(cx, |s, cx| {
        s.update(
            |s| {
                s.launcher_results.max_results = 1;
                s.launcher_results.preview = true;
                s.launcher_excluded = exclusions;
            },
            cx,
        );
    });
    loop {
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(80));
        if view.update(cx, |v, _| v.files.len() == 1 && v.page > 1) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "excluded files exhausted the display cap"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    cx.run_until_parked();
    view.update(cx, |v, _| {
        assert_eq!(v.rows.len(), 1);
        let scale = view::zoom(v.prefs.launcher_size);
        assert_eq!(v.geometry.unwrap().1, theme::scaled_px(390. * scale));
    });
    store.update(cx, |s, cx| {
        s.update(
            |s| {
                s.launcher_results.max_results = 0;
                s.launcher_excluded.clear();
            },
            cx,
        );
    });
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("shutdown");
    loop {
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(80));
        if view.update(cx, |v, _| {
            v.files.len() == 1 && v.rows[0].target == Target::System("shutdown")
        }) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "shutdown should precede an identically named file"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    cx.simulate_keystrokes("alt-1");
    assert!(view.update(cx, |v, _| {
        v.confirm
            .as_ref()
            .is_some_and(|d| d.row.target == Target::System("shutdown"))
    }));
    assert_eq!(fs.read_dir_calls(), visits);
}

#[test]
#[ignore = "uses the current Windows user's AppsFolder"]
fn live_launcher_app_catalog() {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    let rows = platform::apps(&mut duplicates::Commands::default()).unwrap();
    assert!(!rows.is_empty());
    assert!(
        rows.iter()
            .all(|r| !r.label.is_empty() && matches!(&r.target,Target::App(id) if !id.is_empty()))
    );
    assert!(
        rows.iter().any(|row| match &row.target {
            Target::App(id) => crate::platform::windows::icons::file_icon(
                std::path::Path::new(&format!(r"shell:AppsFolder\{id}")),
                32
            )
            .is_some(),
            _ => false,
        }),
        "Windows did not supply any AppsFolder icon"
    );

    if let Some(exe) = [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE]
        .into_iter()
        .find_map(|h| {
            crate::platform::windows::read_reg_string(
                h,
                r"Software\Microsoft\Windows\CurrentVersion\App Paths\chrome.exe",
                "",
            )
        })
    {
        let (catalog, paths, _) = platform::catalog();
        let id = paths
            .get(&iris_core::path::key(std::path::Path::new(
                exe.trim_matches('"'),
            )))
            .expect("registered Chrome path");
        let chrome = catalog
            .iter()
            .find(|row| matches!(&row.target,Target::App(app) if app==id))
            .expect("Chrome is an application");
        assert!(chrome.alias_tier("chrome").is_some() && chrome.alias_tier("chr").is_some());
    }
    log::info!("Enumerated {} Windows launch targets", rows.len());
}
fn matches_frame(v: &Launcher, window: &Window, query: &str) -> Option<bool> {
    let (width, height) = v.geometry?;
    let expected = platform::frame(v.monitor?, width.into(), height.into(), v.prefs.position)?;
    let hwnd = crate::explorer::Explorer::owner_from(window)?;
    let actual = platform::window_rect(hwnd)?;
    Some(
        actual == expected
            && if query.is_empty() {
                v.rows.is_empty()
            } else {
                v.rows
                    .first()
                    .is_some_and(|r| r.target == Target::System("shutdown"))
            },
    )
}

async fn verify_display_positions(w: &WindowHandle<Launcher>, cx: &mut gpui::AsyncApp) -> bool {
    let displays = cx.update(|cx| {
        cx.displays()
            .into_iter()
            .map(|d| {
                let (key, _) = platform::display_identity(d.as_ref()).expect("display identity");
                assert_eq!(platform::display(false, Some(&key), cx), Some(d.id()));
                d.id()
            })
            .collect::<Vec<_>>()
    });
    for (display, position) in displays
        .into_iter()
        .flat_map(|id| (0..4).map(move |position| (id, position)))
    {
        let mut rects = Vec::new();
        for query in ["", "shutdown", ""] {
            let _ = w.update(cx, |v, _, cx| {
                v.monitor = Some(display);
                v.prefs.position = position;
                v.geometry = None;
                v.input.update(cx, |input, cx| input.set_text(query, cx));
                v.query(cx);
            });
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(20))
                    .await;
                if w.update(cx, |v, window, _| matches_frame(v, window, query))
                    .ok()
                    .flatten()
                    == Some(true)
                {
                    break;
                }
                if Instant::now() > deadline {
                    log::error!(
                        "Launcher window did not reach expected bounds on {display:?} for {query:?}"
                    );
                    return false;
                }
            }
            let rect = w
                .update(cx, |_, window, _| {
                    crate::explorer::Explorer::owner_from(window).and_then(platform::window_rect)
                })
                .ok()
                .flatten()
                .expect("launcher window rect");
            rects.push(rect);
        }
        assert_eq!(
            (rects[0].left, rects[0].top, rects[0].width()),
            (rects[1].left, rects[1].top, rects[1].width())
        );
        assert_eq!(rects[0], rects[2]);
    }
    true
}

async fn verify_english_restoration(
    toggle: &flume::Sender<()>,
    store: &Entity<SettingsStore>,
    cx: &mut gpui::AsyncApp,
) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    let english = |h: &HKL| h.0.addr() & 0x3ff == 9;
    let flags = ACTIVATE_KEYBOARD_LAYOUT_FLAGS(0);
    // SAFETY: zero queries the calling test UI thread.
    let original = unsafe { GetKeyboardLayout(0) };
    // SAFETY: None asks only for the number of layouts.
    let capacity = unsafe { GetKeyboardLayoutList(None) };
    let mut layouts = vec![HKL::default(); capacity.max(0) as usize];
    // SAFETY: Windows writes no more than the supplied slice length.
    let count = unsafe { GetKeyboardLayoutList(Some(&mut layouts)) };
    let layouts = &layouts[..count.max(0) as usize];
    let Some(other) = layouts.iter().find(|h| !english(h)).copied() else {
        return true;
    };
    if !layouts.iter().any(english) {
        return true;
    }
    // SAFETY: other is installed, and flags select only this test UI thread.
    if unsafe { ActivateKeyboardLayout(other, flags) }.is_err() {
        return false;
    }
    cx.update(|cx| {
        store.update(cx, |s, cx| {
            s.update(|s| s.launcher_results.english_input = true, cx);
        });
    });
    let _ = toggle.send(());
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut selected = false;
    while Instant::now() < deadline {
        cx.background_executor()
            .timer(Duration::from_millis(16))
            .await;
        // SAFETY: read the test UI thread's current layout.
        if english(&unsafe { GetKeyboardLayout(0) }) {
            selected = true;
            break;
        }
    }
    let _ = toggle.send(());
    let deadline = Instant::now() + Duration::from_secs(2);
    while !cx.update(|cx| cx.windows().is_empty()) && Instant::now() < deadline {
        cx.background_executor()
            .timer(Duration::from_millis(16))
            .await;
    }
    // SAFETY: zero queries the calling test UI thread.
    let restored = unsafe { GetKeyboardLayout(0) } == other;
    // SAFETY: original was active in this same thread before the test.
    let _ = unsafe { ActivateKeyboardLayout(original, flags) };
    selected && restored
}

/// Exercises real GPUI window creation and reuse of the app catalog. The event
/// takes the same route as a successfully registered hotkey.
#[test]
#[ignore = "shows real GPUI windows on a Windows desktop"]
fn live_launcher_window() {
    let (tx, rx) = std::sync::mpsc::channel();
    gpui_platform::application()
        .with_assets(crate::assets::Assets)
        .with_quit_mode(gpui::QuitMode::Explicit)
        .run(move |cx| {
            crate::text_input::bind_keys(cx);
            let settings = SettingsStore::init(None, cx);
            cx.set_global(LauncherServices(crate::explorer::Services {
                fs: Arc::new(iris_core::RealFs),
                shell: Arc::new(crate::platform::SystemShell),
                remotes: crate::remote_shell::test_remotes(),
            }));
            let toggle = install(&settings, Arc::new(crate::platform::SystemShell), cx);
            cx.spawn(async move |cx| {
                let mut samples = Vec::new();
                for _ in 0..6 {
                    let start = Instant::now();
                    toggle.send(()).unwrap();
                    let window = loop {
                        cx.background_executor()
                            .timer(Duration::from_millis(4))
                            .await;
                        if let Some(w) = cx.update(|cx| {
                            cx.windows()
                                .into_iter()
                                .find_map(|w| w.downcast::<Launcher>())
                        }) {
                            break Some(w);
                        }
                        if start.elapsed() > Duration::from_secs(4) {
                            break None;
                        }
                    };
                    let Some(w) = window else {
                        break;
                    };
                    if samples.is_empty() && !verify_display_positions(&w, cx).await {
                        let _ = tx.send(samples);
                        cx.update(|cx| cx.quit());
                        return;
                    }
                    samples.push(start.elapsed().as_millis());
                    // Exercise the same Esc handling as the input widget.
                    let _ = w.update(cx, |v, _, cx| {
                        v.input.update(cx, |_, cx| cx.emit(InputEvent::Cancel));
                    });
                    cx.background_executor()
                        .timer(Duration::from_millis(40))
                        .await;
                    if !cx.update(|cx| cx.windows().is_empty()) {
                        break;
                    }
                }
                if !verify_english_restoration(&toggle, &settings, cx).await {
                    log::error!(
                        "The launcher did not switch and restore the active keyboard layout."
                    );
                    samples.clear();
                }
                let _ = tx.send(samples);
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    let samples = rx.recv_timeout(Duration::from_secs(1)).unwrap();
    log::info!("GPUI launcher window creation samples (ms): {samples:?}");
    assert_eq!(samples.len(), 6);
}
#[gpui::test]
fn chinese_input_navigation_and_confirmation(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::text_input::bind_keys(cx);
        bind_keys(cx);
    });
    let (view, cx) = cx.add_window_view(|w, cx| {
        let apps = ["发票一", "发票二"]
            .into_iter()
            .map(|name| Row {
                label: name.into(),
                file: None,
                detail: String::new(),
                target: Target::App(name.into()),
            })
            .collect();
        let catalog = cx.new(|_| Catalog {
            apps,
            ..Default::default()
        });
        Launcher::new(catalog, Arc::new(crate::platform::SystemShell), None, w, cx)
    });
    let header = view.update(cx, |v, _| view::search_height(v.supports_formats()));
    let second_row = gpui::point(theme::scaled_px(24.), theme::scaled_px(header + 68.));
    cx.simulate_mouse_move(second_row, None, gpui::Modifiers::default());
    cx.simulate_input("发票");
    assert!(view.update(cx, |v, _| v.rows[0].label.starts_with("发票")));
    cx.simulate_mouse_move(second_row, None, gpui::Modifiers::default());
    assert_eq!(view.update(cx, |v, _| v.selected), 0, "stationary pointer");

    let within_second_row = second_row + gpui::point(gpui::px(4.), gpui::px(0.));
    cx.simulate_mouse_move(within_second_row, None, gpui::Modifiers::default());
    assert_eq!(view.update(cx, |v, _| v.selected), 1, "the pointer moved");

    cx.simulate_keystrokes("up");
    cx.simulate_mouse_move(within_second_row, None, gpui::Modifiers::default());
    assert_eq!(
        view.update(cx, |v, _| v.selected),
        0,
        "keyboard selection applies"
    );
    cx.simulate_keystrokes("down");
    assert_eq!(view.update(cx, |v, _| v.selected), 1);
    let first_row = gpui::point(theme::scaled_px(24.), theme::scaled_px(header + 18.));
    cx.simulate_mouse_move(first_row, None, gpui::Modifiers::default());
    assert_eq!(view.update(cx, |v, _| v.selected), 0);
    cx.simulate_mouse_down(
        first_row,
        gpui::MouseButton::Right,
        gpui::Modifiers::default(),
    );
    cx.simulate_mouse_up(
        first_row,
        gpui::MouseButton::Right,
        gpui::Modifiers::default(),
    );
    assert!(view.update(cx, |v, _| v.menu.is_some()));
    cx.simulate_keystrokes("escape");
    assert!(view.update(cx, |v, _| v.menu.is_none()));
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input(&t!("launcher.restart"));
    cx.simulate_keystrokes("enter");
    assert!(view.update(cx, |v, _| {
        v.confirm
            .as_ref()
            .is_some_and(|d| d.row.target == Target::System("restart"))
    }));
    cx.run_until_parked();
    assert!(cx.debug_bounds("launcher-power-dialog").is_some());
    assert!(!cx.has_pending_prompt());
    view.update(cx, Launcher::query);
    cx.simulate_keystrokes("alt-1 down");
    assert!(view.update(cx, |v, _| {
        v.confirm
            .as_ref()
            .is_some_and(|d| d.row.target == Target::System("restart"))
    }));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(view.update(cx, |v, _| v.confirm.is_none()));
    assert!(cx.debug_bounds("launcher-power-dialog").is_none());
    cx.simulate_keystrokes("escape");
}

#[gpui::test]
fn launcher_prioritizes_frequent_matches_and_applies_source_switches(cx: &mut TestAppContext) {
    let store = cx.update(SettingsStore::global);
    let (view, cx) = cx.add_window_view(|w, cx| {
        let apps = [
            "Notes",
            "Notes Alpha",
            "Notes Beta",
            "Notes Gamma",
            "Notes Delta",
        ]
        .into_iter()
        .map(|name| Row {
            label: name.into(),
            file: None,
            detail: String::new(),
            target: Target::App(name.into()),
        })
        .collect();
        let catalog = cx.new(|_| Catalog {
            apps,
            refreshed: Some(Instant::now()),
            ..Default::default()
        });
        Launcher::new(catalog, Arc::new(crate::platform::SystemShell), None, w, cx)
    });
    cx.simulate_input("Notes");
    let remembered = Target::App("Notes Gamma".into());
    let key = remembered.history_path().unwrap();
    cx.update(|_, cx| {
        history(cx).update(cx, |h, cx| {
            h.record_selection(&key, false, cx);
            h.record_selection(&key, false, cx);
            assert!(h.snapshot().value_of(&iris_core::path::key(&key)) > 1.9);
        });
    });
    store.update(cx, |s, cx| {
        s.update(
            |s| {
                s.launcher_results.files = false;
                s.launcher_results.limit = 4;
            },
            cx,
        );
    });
    cx.run_until_parked();
    view.update(cx, |v, _| {
        assert_eq!(v.rows.len(), 5);
        assert_eq!(v.prefs.limit, 4);
        assert_eq!(v.rows[0].label, "Notes");
        assert!(v.rows[1].target == remembered);
        assert!(v.job.is_none());
    });
    store.update(cx, |s, cx| {
        s.update(|s| s.launcher_results.frequent = false, cx);
    });
    cx.run_until_parked();
    assert!(view.update(cx, |v, _| v.rows[1].target != remembered));
    cx.update(|_, cx| clear_history(cx));
    assert_eq!(view.update(cx, |v, cx| v.history.read(cx).len()), 0);
    store.update(cx, |s, cx| {
        s.update(|s| s.launcher_results.apps = false, cx);
    });
    cx.run_until_parked();
    assert!(view.update(cx, |v, _| v.rows.is_empty()));
}

#[test]
fn launcher_hotkeys_preserve_old_settings_and_accept_custom_keys() {
    let mut s: crate::settings::Settings = serde_json::from_str("{}").unwrap();
    assert_eq!(s.launcher_key(), "alt-space");
    for value in [0, 1, 2] {
        s.launcher_hotkey = value;
        assert_eq!(s.launcher_key(), "alt-space");
    }
    for chord in ["alt-space", "ctrl-alt-k", "f9", "ctrl-shift-8"] {
        assert!(supported_key(chord), "{chord}");
    }
    for chord in ["", "a", "shift-a", "f26"] {
        assert!(!supported_key(chord), "{chord}");
    }
    s.launcher_hotkey = 3;
    s.launcher_custom_key = "ctrl-alt-k".into();
    s.launcher_results.files = false;
    s.launcher_results.launcher_size = 2;
    s.launcher_results.primary_monitor = true;
    let restored: crate::settings::Settings =
        serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
    assert_eq!(restored.launcher_key(), "ctrl-alt-k");
    assert_eq!(s.launcher_results, restored.launcher_results);
}

#[test]
fn clock_and_windows_exclusions() {
    use crate::settings::LauncherExclusion;
    let mut now = windows::Win32::Foundation::SYSTEMTIME {
        wYear: 2026,
        wMonth: 11,
        wDay: 30,
        wMinute: 5,
        ..Default::default()
    };
    assert_eq!(clock::formatted(2, now), "12:05 AM");
    now.wHour = 12;
    assert_eq!(clock::formatted(8, now), "2026-11-30  12:05:00 PM");
    now.wHour = 23;
    assert_eq!(clock::formatted(1, now), "23:05");
    let rules = [
        LauncherExclusion::Folder(r"C:\Private".into()),
        LauncherExclusion::App {
            id: "Chrome".into(),
            label: "Google Chrome".into(),
        },
    ];
    let f = filters::Filters::new(&rules, false);
    assert!(f.hides_file(std::path::Path::new(r"c:\PRIVATE\sub\test.txt")));
    assert!(!f.hides_file(std::path::Path::new(r"C:\Private2\test.txt")));
    assert!(f.hides_command(&Target::App("chrome".into())));
}

#[gpui::test]
fn chrome_and_repeated_query_selections(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|window, cx| {
        let apps = vec![Row {
            target: Target::App("Chrome".into()),
            label: "Google Chrome".into(),
            detail: "Application".into(),
            file: None,
        }];
        let catalog = cx.new(|_| Catalog {
            apps,
            ..Catalog::default()
        });
        Launcher::new(
            catalog,
            Arc::new(crate::platform::SystemShell),
            None,
            window,
            cx,
        )
    });
    cx.simulate_input("chr");
    assert!(view.update(cx, |v, _| v.rows[0].target == Target::App("Chrome".into())));
    cx.simulate_input("ome");
    view.update(cx, |v, cx| {
        let app = &v.rows[0];
        assert!(app.target == Target::App("Chrome".into()));
        let path = PathBuf::from(r"C:\Docs\chrome.txt");
        let file = Row {
            label: "chrome.txt".into(),
            target: Target::File(path.clone()),
            detail: String::new(),
            file: None,
        };
        assert!(app.priority("chrome", None) < file.priority("chrome", None));
        v.history.update(cx, |h, cx| {
            for _ in 0..3 {
                h.record_selection(&path, false, cx);
                h.record_selection(
                    &query_file_key("chrome", &iris_core::path::key(&path)),
                    false,
                    cx,
                );
            }
        });
        let snapshot = v.history.read(cx).snapshot();
        assert!(file.priority("chrome", Some(&snapshot)) < app.priority("chrome", Some(&snapshot)));
        assert!(file.priority("chr", Some(&snapshot)) > app.priority("chr", Some(&snapshot)));
        let rule = app.exclusion().unwrap();
        filters::exclude(rule, cx);
    });
    assert!(view.update(cx, |v, _| {
        v.rows.iter().all(|r| !matches!(r.target, Target::App(_)))
    }));
    cx.update(|_, cx| {
        SettingsStore::global(cx).update(cx, |s, cx| s.update(|s| s.launcher_excluded.clear(), cx));
    });
    assert!(view.update(cx, |v, _| v.rows[0].target == Target::App("Chrome".into())));
}

#[gpui::test]
fn launcher_embeds_the_existing_text_preview(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let fs = FakeFs::new();
    let path = PathBuf::from(r"C:\docs\note.txt");
    let bytes = b"Iris preview";
    fs.set_content(&path, bytes.to_vec());
    fs.insert_dir(
        r"C:\docs",
        vec![
            Entry::new("note.txt", EntryKind::File, bytes.len() as u64, None, 0),
            Entry::new("binary.bin", EntryKind::File, 64, None, 0),
            Entry::new("none.bin", EntryKind::File, 64, None, 0),
        ],
    );
    let bin_path = PathBuf::from(r"C:\docs\binary.bin");
    fs.set_content(&bin_path, vec![0; 64]);
    // The test thumbnail host offers a picture except for names starting with "none".
    let unsupported = PathBuf::from(r"C:\docs\none.bin");
    fs.set_content(&unsupported, vec![0; 64]);
    let services = crate::explorer::Services {
        fs,
        shell: Arc::new(crate::platform::SystemShell),
        remotes: crate::remote_shell::test_remotes(),
    };
    let (view, cx) =
        cx.add_window_view(|_, cx| crate::explorer::EmbeddedPreview::new(services, cx));
    let (tx, rx) = flume::unbounded();
    let _subscription = cx.update(|_, cx| {
        cx.subscribe(
            &view,
            move |_, event: &crate::explorer::PreviewStatusEvent, _| {
                tx.send((event.request_id, event.status)).unwrap();
            },
        )
    });
    for (request_id, path, status) in [
        (1, path, "ready"),
        (2, bin_path, "ready"),
        (3, unsupported, "unsupported"),
    ] {
        cx.update(|window, cx| {
            view.update(cx, |preview, cx| {
                preview.select(request_id, Some(path), window, cx);
            });
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        let result = loop {
            cx.run_until_parked();
            if let Ok(result) = rx.try_recv() {
                break result;
            }
            assert!(Instant::now() < deadline, "the file preview was not loaded");
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(result, (request_id, status));
    }
}

#[test]
fn search_box_keeps_horizontal_size_and_position_when_results_expand() {
    let Some(monitor) = platform::monitor(true) else {
        return;
    };
    for preview in [false, true] {
        let width = view::width(preview);
        for position in 0..4 {
            let collapsed = platform::frame(monitor, width, 52., position).unwrap();
            let expanded = platform::frame(monitor, width, 452., position).unwrap();
            assert_eq!(
                (collapsed.left, collapsed.top, collapsed.width()),
                (expanded.left, expanded.top, expanded.width()),
                "position={position} preview={preview}"
            );
        }
    }
}

#[test]
fn system_aliases_cover_flow_style_commands_and_recycle_bin() {
    let row = |key: &'static str| Row {
        label: key.to_string(),
        detail: "System".into(),
        file: None,
        target: Target::System(key),
    };
    assert_eq!(row("recycle").alias_tier("recycle bin"), Some(0));
    assert_eq!(row("recycle").alias_tier("回收站"), Some(0));
    assert_eq!(row("sleep").alias_tier("睡眠"), Some(0));
    assert_eq!(row("hibernate").alias_tier("hibernate"), Some(0));
    assert_eq!(row("signout").alias_tier("注销"), Some(0));
    assert_eq!(row("bluetooth").alias_tier("蓝牙"), Some(0));
    assert_eq!(row("update").alias_tier("windows update"), Some(0));
    assert_eq!(row("cmd").alias_tier("cmd"), Some(0));
    assert_eq!(row("powershell").alias_tier("powershell"), Some(0));
}

#[test]
fn preview_media_keys_follow_type_rules() {
    use crate::media::{MediaKey, MediaKind};
    let photo_path = PathBuf::from(r"C:\pics\photo.png");
    let photo_entry = Entry::new("photo.png", EntryKind::File, 128, None, 0);
    let photo_row = Row {
        label: "photo.png".into(),
        detail: photo_path.display().to_string(),
        file: Some(FileFacts {
            folder: false,
            bytes: 128,
            modified: None,
        }),
        target: Target::File(photo_path),
    };
    let photo_keys =
        visuals::media_keys_for_row(&photo_row, true, 96, Some(&photo_entry), false, |_| true);
    assert_eq!(
        photo_keys.first().map(|k| k.kind),
        Some(MediaKind::Thumbnail)
    );

    let video_path = PathBuf::from(r"C:\videos\clip.mp4");
    let video_entry = Entry::new("clip.mp4", EntryKind::File, 1024, None, 0);
    let video_row = Row {
        label: "clip.mp4".into(),
        detail: video_path.display().to_string(),
        file: Some(FileFacts {
            folder: false,
            bytes: 1024,
            modified: None,
        }),
        target: Target::File(video_path),
    };
    let video_keys =
        visuals::media_keys_for_row(&video_row, true, 96, Some(&video_entry), false, |_| true);
    assert_eq!(
        video_keys.first().map(|k| k.kind),
        Some(MediaKind::ShellThumbnail)
    );

    let doc_path = PathBuf::from(r"C:\docs\report.docx");
    let doc_entry = Entry::new("report.docx", EntryKind::File, 512, None, 0);
    let doc_row = Row {
        label: "report.docx".into(),
        detail: doc_path.display().to_string(),
        file: Some(FileFacts {
            folder: false,
            bytes: 512,
            modified: None,
        }),
        target: Target::File(doc_path),
    };
    let doc_keys =
        visuals::media_keys_for_row(&doc_row, true, 96, Some(&doc_entry), false, |_| true);
    assert_eq!(doc_keys.first(), Some(&MediaKey::handler_icon("docx", 96)));

    let app_row = Row {
        label: "Google Chrome".into(),
        detail: "App".into(),
        file: None,
        target: Target::App("Chrome".into()),
    };
    let app_keys = visuals::media_keys_for_row(&app_row, true, 96, None, false, |_| true);
    assert_eq!(
        app_keys,
        vec![MediaKey::shell_icon(
            PathBuf::from(r"shell:AppsFolder\Chrome"),
            96
        )]
    );
}

#[test]
fn all_launcher_system_items_resolve_to_windows_system_icons() {
    for key in [
        "settings",
        "recycle",
        "taskmgr",
        "control",
        "display",
        "network",
        "sound",
        "bluetooth",
        "appsfeatures",
        "update",
        "personalization",
        "privacy",
        "storage",
        "time",
        "power",
        "cmd",
        "powershell",
        "devmgmt",
        "services",
        "regedit",
    ] {
        let row = Row {
            label: key.into(),
            detail: "System".into(),
            file: None,
            target: Target::System(key),
        };
        let keys = visuals::media_keys_for_row(&row, false, 32, None, false, |_| true);
        assert!(
            !keys.is_empty(),
            "system launcher item {key} must resolve to a Windows system icon"
        );
    }

    for key in [
        "lock",
        "sleep",
        "hibernate",
        "signout",
        "restart",
        "shutdown",
    ] {
        let row = Row {
            label: key.into(),
            detail: "System".into(),
            file: None,
            target: Target::System(key),
        };
        let keys = visuals::media_keys_for_row(&row, false, 32, None, false, |_| true);
        assert!(
            keys.is_empty(),
            "power action {key} should use its custom SVG icon instead of a system icon"
        );
    }

    let enable_row = Row {
        label: "Open search settings".into(),
        detail: String::new(),
        file: None,
        target: Target::SearchSettings,
    };
    assert!(
        !visuals::media_keys_for_row(&enable_row, false, 32, None, false, |_| true).is_empty(),
        "Target::SearchSettings must resolve to a Windows system icon"
    );
}

#[test]
fn app_stem_matching_handles_paths_and_aumid_segments() {
    let aumid = Row {
        label: "Google Chrome".into(),
        detail: "App".into(),
        file: None,
        target: Target::App("Google.Chrome.Beta".into()),
    };
    assert!(platform::matches_app_stem(&aumid, "chrome"));
    assert!(platform::matches_app_stem(&aumid, "google"));
    assert!(aumid.alias_tier("chr").is_some());

    let system_exe = std::env::var_os("SystemRoot")
        .map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from)
        .join(r"System32\notepad.exe");
    let quoted = format!("\"{}\" /A", system_exe.display());
    assert_eq!(platform::parse_exe_candidate(&quoted), Some(system_exe));
    assert!(platform::parse_exe_candidate("%SystemRoot%\\System32\\notepad.exe").is_some());
}

#[gpui::test]
fn exact_visible_row_count_fits_without_scrolling(cx: &mut TestAppContext) {
    cx.update(crate::text_input::bind_keys);
    let store = cx.update(SettingsStore::global);
    store.update(cx, |s, cx| {
        s.update(
            |s| {
                s.launcher_results.files = false;
                s.launcher_results.settings = false;
                s.launcher_results.actions = false;
                s.launcher_results.limit = 6;
                s.launcher_results.preview = false;
            },
            cx,
        );
    });
    let (view, cx) = cx.add_window_view(|w, cx| {
        let apps: Vec<_> = (0..7)
            .map(|i| Row {
                label: if i < 6 {
                    format!("ExactApp {i}")
                } else {
                    "OtherTool".into()
                },
                file: None,
                detail: "App".into(),
                target: Target::App(format!("exact-{i}")),
            })
            .collect();
        let catalog = cx.new(|_| Catalog {
            apps,
            refreshed: Some(Instant::now()),
            ..Default::default()
        });
        Launcher::new(catalog, Arc::new(crate::platform::SystemShell), None, w, cx)
    });
    cx.run_until_parked();
    let height = |cx: &mut gpui::VisualTestContext| view.update(cx, |v, _| v.geometry.unwrap().1);
    assert_eq!(height(cx), theme::scaled_px(view::search_height(false)));
    cx.simulate_input("OtherTool");
    cx.run_until_parked();
    assert_eq!(view.update(cx, |v, _| v.rows.len()), 1);
    let one_result = height(cx);
    cx.simulate_input(" zzz");
    cx.run_until_parked();
    assert_eq!(view.update(cx, |v, _| v.rows.len()), 0);
    assert_eq!(height(cx), one_result);
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("ExactApp");
    cx.run_until_parked();
    assert_eq!(view.update(cx, |v, _| v.rows.len()), 6);
    let (width, height) = view.update(cx, |v, _| v.geometry.unwrap());
    assert_eq!(height, one_result);
    cx.update(|window, _| window.resize(gpui::size(width, height)));
    cx.run_until_parked();
    let max_offset = view.update(cx, |v, _| v.scroll.0.borrow().base_handle.max_offset().y);
    assert!(
        max_offset <= gpui::px(0.),
        "6 rows with limit=6 should not overflow: {max_offset:?}"
    );
}

#[gpui::test]
fn alt_number_shortcuts_respect_visible_row_limit(cx: &mut TestAppContext) {
    let store = cx.update(SettingsStore::global);
    store.update(cx, |s, cx| {
        s.update(
            |s| {
                s.launcher_results.files = false;
                s.launcher_results.settings = false;
                s.launcher_results.actions = false;
                s.launcher_results.limit = 4;
            },
            cx,
        );
    });
    let (view, cx) = cx.add_window_view(|w, cx| {
        let apps: Vec<_> = (0..11)
            .map(|i| Row {
                label: format!("Quick {i}"),
                file: None,
                detail: "App".into(),
                target: Target::App(format!("quick-{i}")),
            })
            .collect();
        let catalog = cx.new(|_| Catalog {
            apps,
            refreshed: Some(Instant::now()),
            ..Default::default()
        });
        Launcher::new(catalog, Arc::new(crate::platform::SystemShell), None, w, cx)
    });
    cx.simulate_input("Quick");
    cx.run_until_parked();
    let (width, six_rows) = view.update(cx, |v, _| {
        assert_eq!(v.rows.len(), 11);
        assert_eq!(v.visible_limit(), 6);
        v.geometry.unwrap()
    });
    cx.simulate_keystrokes("alt-7 alt-0");
    assert_eq!(view.update(cx, |v, _| v.selected), 0);
    store.update(cx, |s, cx| {
        s.update(|s| s.launcher_results.limit = 11, cx);
    });
    cx.run_until_parked();
    let ten_rows = view.update(cx, |v, _| {
        assert_eq!(v.visible_limit(), 10);
        Arc::make_mut(&mut v.rows[9]).target = Target::System("restart");
        v.geometry.unwrap().1
    });
    assert_eq!(ten_rows - six_rows, theme::scaled_px(200.));
    cx.update(|window, _| window.resize(gpui::size(width, ten_rows)));
    cx.simulate_keystrokes("alt-0");
    assert!(view.update(cx, |v, _| v.selected == 9 && v.confirm.is_some()));
}

#[gpui::test]
fn max_results_caps_when_configured_and_allows_all_by_default(cx: &mut TestAppContext) {
    let store = cx.update(SettingsStore::global);
    store.update(cx, |s, cx| {
        s.update(|s| s.launcher_results.files = false, cx);
    });
    let (view, cx) = cx.add_window_view(|w, cx| {
        let apps: Vec<_> = (0..12)
            .map(|i| Row {
                label: format!("Tool {i:02}"),
                file: None,
                detail: "App".into(),
                target: Target::App(format!("tool-{i}")),
            })
            .collect();
        let catalog = cx.new(|_| Catalog {
            apps,
            refreshed: Some(Instant::now()),
            ..Default::default()
        });
        Launcher::new(catalog, Arc::new(crate::platform::SystemShell), None, w, cx)
    });
    cx.simulate_input("Tool");
    assert_eq!(view.update(cx, |v, _| v.rows.len()), 12);
    store.update(cx, |s, cx| {
        s.update(|s| s.launcher_results.max_results = 5, cx);
    });
    cx.run_until_parked();
    assert_eq!(view.update(cx, |v, _| v.rows.len()), 5);
}

#[test]
fn literal_app_names_and_system_aliases_keep_their_priority() {
    let app = Row {
        label: "GJ".into(),
        target: Target::App("GJ".into()),
        detail: String::new(),
        file: None,
    };
    let command = Row {
        label: "关机".into(),
        target: Target::System("shutdown"),
        detail: String::new(),
        file: None,
    };
    assert!(app.priority("gj", None) < command.priority("gj", None));
    assert!(command.priority("shutdown", None) < app.priority("shutdown", None));
}

#[gpui::test]
fn launcher_confirmation_requires_a_fresh_press_and_focuses_confirm(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|w, cx| {
        let catalog = cx.new(|_| Catalog::default());
        Launcher::new(catalog, Arc::new(crate::platform::SystemShell), None, w, cx)
    });
    // Use an inert target for both cancellation and acceptance.
    let open = |cx: &mut gpui::VisualTestContext| {
        cx.update(|w, cx| {
            view.update(cx, |v, cx| {
                v.confirm_action(
                    Arc::new(Row {
                        label: "Test".into(),
                        detail: String::new(),
                        target: Target::SearchSettings,
                        file: None,
                    }),
                    w,
                    cx,
                );
            });
        });
    };
    open(cx);
    cx.run_until_parked();
    assert!(cx.update(|w, cx| {
        view.read(cx)
            .confirm
            .as_ref()
            .unwrap()
            .confirm
            .is_focused(w)
    }));
    cx.simulate_event(gpui::KeyDownEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
        is_held: true,
        prefer_character_input: false,
    });
    assert!(view.update(cx, |v, _| v.confirm.is_some()));
    cx.simulate_keystrokes("tab enter");
    assert!(view.update(cx, |v, _| v.confirm.is_none()));
    assert!(cx.update(|w, cx| view.read(cx).input.read(cx).focus_handle(cx).is_focused(w)));
    open(cx);
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(cx.cx.update(|cx| cx.windows().is_empty()));
}

#[gpui::test]
fn launcher_query_pin_moves_item_to_top_and_unpins_cleanly(cx: &mut TestAppContext) {
    let store = cx.update(SettingsStore::global);
    store.update(cx, |s, cx| {
        s.update(|s| s.launcher_results.files = false, cx);
    });
    let (view, cx) = cx.add_window_view(|w, cx| {
        let catalog = cx.new(|_| Catalog {
            apps: vec![
                Row {
                    label: "Alpha Tool".into(),
                    detail: String::new(),
                    file: None,
                    target: Target::App("alpha.app".into()),
                },
                Row {
                    label: "Beta Tool".into(),
                    detail: String::new(),
                    file: None,
                    target: Target::App("beta.app".into()),
                },
            ],
            refreshed: Some(Instant::now()),
            ..Default::default()
        });
        Launcher::new(catalog, Arc::new(crate::platform::SystemShell), None, w, cx)
    });
    cx.simulate_input("Tool");
    cx.run_until_parked();
    assert_eq!(
        view.update(cx, |v, _| v
            .rows
            .iter()
            .map(|r| r.label.clone())
            .collect::<Vec<_>>()),
        vec!["Alpha Tool", "Beta Tool"]
    );
    // Select Beta Tool and invoke context menu command 5 (pin to top for current query).
    cx.update(|w, cx| {
        view.update(cx, |v, cx| {
            v.select(1, cx);
            v.menu_action(5, w, cx);
        });
    });
    cx.run_until_parked();
    assert_eq!(
        view.update(cx, |v, _| v
            .rows
            .iter()
            .map(|r| r.label.clone())
            .collect::<Vec<_>>()),
        vec!["Beta Tool", "Alpha Tool"]
    );
    assert_eq!(
        cx.update(|_, cx| {
            store
                .read(cx)
                .settings
                .launcher_query_pin_rank("tool", "app:beta.app")
        }),
        Some(0)
    );
    // Toggle pin off again: original order returns.
    cx.update(|w, cx| {
        view.update(cx, |v, cx| {
            v.select(0, cx);
            v.menu_action(5, w, cx);
        });
    });
    cx.run_until_parked();
    assert_eq!(
        view.update(cx, |v, _| v
            .rows
            .iter()
            .map(|r| r.label.clone())
            .collect::<Vec<_>>()),
        vec!["Alpha Tool", "Beta Tool"]
    );
    assert_eq!(
        cx.update(|_, cx| {
            store
                .read(cx)
                .settings
                .launcher_query_pin_rank("tool", "app:beta.app")
        }),
        None
    );
}

/// A second index may become searchable while the first one is already showing
/// hits. No new keystroke, focus change or directory walk should be necessary.
#[gpui::test]
fn launcher_adds_a_late_index_to_the_current_query(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        crate::text_input::bind_keys(cx);
        bind_keys(cx);
    });
    let fs = FakeFs::new();
    let net = PathBuf::from(r"\\nas\team");
    let item = |name: &str| Entry::new(name, EntryKind::File, 1, None, 0);
    fs.insert_dir(r"C:\docs", vec![item("weekly-local.txt")]);
    fs.insert_dir(&net, vec![item("weekly-network.txt")]);
    fs.hang(&net);
    cx.update(|cx| {
        SettingsStore::global(cx).update(cx, |store, cx| {
            store.update(
                |s| {
                    s.global_search = true;
                    s.search_network_auto = false;
                    s.search_network = vec![net.clone()];
                },
                cx,
            );
        });
        GlobalSearch::init(
            Arc::clone(&fs) as Arc<dyn iris_core::Fs>,
            Arc::new(crate::platform::SystemShell),
            crate::global_search::Roots::Fixed(vec![PathBuf::from(r"C:\docs")]),
            None,
            cx,
        );
    });
    let (view, cx) = cx.add_window_view(|w, cx| {
        let catalog = cx.new(|_| Catalog {
            refreshed: Some(Instant::now()),
            ..Default::default()
        });
        Launcher::new(catalog, Arc::new(crate::platform::SystemShell), None, w, cx)
    });
    cx.simulate_input("weekly");
    let deadline = Instant::now() + Duration::from_secs(15);
    for count in [1, 2] {
        loop {
            cx.run_until_parked();
            cx.executor().advance_clock(Duration::from_millis(100));
            if view.update(cx, |v, _| v.files.len() == count && v.status.is_empty()) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "missing launcher results at step {count}"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        if count == 1 {
            assert!(view.update(cx, |v, _| {
                v.rows.iter().any(|r| r.label == "weekly-local.txt")
            }));
            // Revisions during the debounce must not restart its timer.
            // Keep the local result visible until the network result arrives.
            let (global, before) = view.update(cx, |v, cx| {
                v.load_files("weekly".to_owned(), cx);
                (GlobalSearch::global(cx).unwrap(), v.index_ready.unwrap())
            });
            for _ in 0..5 {
                global.update(cx, |g, cx| {
                    g.results_version = g.results_version.wrapping_add(1);
                    cx.notify();
                });
                cx.run_until_parked();
                view.update(cx, |v, _| {
                    assert!(v.job.is_some());
                    assert_eq!(v.index_ready, Some(before));
                    assert_eq!(v.files.len(), 1);
                });
            }
            fs.release_all();
        }
    }
    assert!(view.update(cx, |v, _| {
        v.rows.iter().any(|r| r.label == "weekly-network.txt")
    }));
}
