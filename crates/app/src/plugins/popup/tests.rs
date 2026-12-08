use super::*;
use crate::explorer::Services;
use crate::global_search::{GlobalSearch, Roots};
use crate::plugins::{
    Lifecycle, PluginPreferences, loading, manifest, package, permissions::Approval, send_command,
};
use crate::tests::FakeShell;
use gpui::TestAppContext;
use iris_core::{Entry, EntryKind, fake::FakeFs};
use std::time::Instant;

fn wait_for<T>(
    cx: &TestAppContext,
    description: &str,
    mut check: impl FnMut(&mut App) -> Option<T>,
) -> T {
    let stop = Instant::now() + Duration::from_secs(8);
    loop {
        // The dispatcher yields on a GPUI timer between batches from the real child process.
        cx.executor().advance_clock(Duration::from_millis(1));
        cx.run_until_parked();
        if let Some(value) = cx.update(&mut check) {
            return value;
        }
        assert!(Instant::now() < stop, "timed out waiting for {description}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn fixture_services(root: &Path, file: &Path, excluded: &Path) -> (Arc<FakeShell>, Services) {
    let fs = FakeFs::new();
    fs.insert_dir(
        root,
        Vec::from([file, excluded].map(|path| {
            Entry::new(
                path.file_name().unwrap().to_string_lossy().into_owned(),
                EntryKind::File,
                12,
                None,
                0,
            )
        })),
    );
    fs.set_content(file, b"Iris preview".to_vec());
    let shell = Arc::new(FakeShell::default());
    let services = Services {
        fs,
        shell: Arc::<FakeShell>::clone(&shell),
        remotes: crate::remote_shell::test_remotes(),
    };
    (shell, services)
}

#[gpui::test]
fn popup_schedules_file_preview_before_list_metadata(cx: &mut TestAppContext) {
    let root = Path::new(r"C:\");
    let file = root.join("preview.txt");
    let (_, services) = fixture_services(root, &file, &root.join("excluded.txt"));
    let shell = Arc::clone(&services.shell);
    cx.executor().allow_parking();
    let window = cx.update(|cx| {
        SettingsStore::init(None, cx);
        cx.set_global(Host {
            services: Some(services),
            ..Host::default()
        });
        cx.open_window(WindowOptions::default(), |window, cx| {
            cx.new(|cx| {
                let options = Options {
                    preview: true,
                    show_empty: true,
                    ..Options::default()
                };
                let mut popup =
                    Popup::new("org.arke.test", 0, options, None, shell, None, window, cx);
                popup.rows.push(Arc::new(Row {
                    id: 1,
                    label: "preview.txt".into(),
                    detail: String::new(),
                    file: Some(iris_plugin_api::popup::FileFacts {
                        folder: false,
                        bytes: 12,
                        modified: None,
                    }),
                    target: Target::File(file.clone()),
                    actions: Vec::new(),
                }));
                assert!(popup.visuals.is_none());
                popup.sync_embedded(window, cx);
                assert_eq!(
                    popup.embedded.as_ref().map(|(path, _, _)| path),
                    Some(&file)
                );
                popup
            })
        })
        .unwrap()
    });
    wait_for(cx, "preview without waiting on row metadata", |cx| {
        let (_, preview, _) = window.read(cx).ok()?.embedded.as_ref()?;
        preview.read(cx).active().then_some(())
    });
}

#[gpui::test]
#[ignore = "requires ARKE_FULL_LAUNCHER_PACKAGE and a non-elevated Windows desktop"]
#[expect(
    clippy::too_many_lines,
    reason = "steps of the installed native package integration test"
)]
fn sandboxed_launcher_supplies_popup_rows_from_hotkey(cx: &mut TestAppContext) {
    let source = std::env::var_os("ARKE_FULL_LAUNCHER_PACKAGE").unwrap();
    let install = tempfile::tempdir().unwrap();
    let id = package::install(install.path(), Path::new(&source)).unwrap();
    assert_eq!(id, "org.arke.launcher");
    let scan = manifest::discover(install.path()).unwrap();
    let installed = &scan.plugins[0];
    let approval = Approval {
        package: installed.package.clone(),
        permissions: installed.manifest.permissions.clone(),
        reviewed: true,
    };
    let root = PathBuf::from(r"C:\");
    let file = root.join("visible-full-launcher-fixture.txt");
    let excluded = root.join("excluded-full-launcher-fixture.txt");
    let (shell, services) = fixture_services(&root, &file, &excluded);
    cx.executor().allow_parking();
    cx.update(|cx| {
        let store = SettingsStore::init(None, cx);
        store.update(cx, |store, cx| {
            store.update(
                |s| {
                    s.global_search = true;
                    s.plugins.enabled = true;
                    s.plugins.entries.insert(
                        id.clone(),
                        PluginPreferences {
                            enabled: true,
                            approval: Some(approval),
                            settings: [
                                ("excluded_files".into(), json!([excluded])),
                                ("apps".into(), json!(false)),
                                ("preview".into(), json!(true)),
                            ]
                            .into(),
                            ..PluginPreferences::default()
                        },
                    );
                },
                cx,
            );
        });
        GlobalSearch::init(
            Arc::clone(&services.fs),
            Arc::clone(&services.shell),
            Roots::Fixed(vec![root]),
            None,
            cx,
        );
        crate::text_input::bind_keys(cx);
        bind_keys(cx);
        cx.set_global(Host {
            resident: true,
            lifecycle: Lifecycle::Running,
            services: Some(services),
            scan: Some(scan),
            startup_ids: [id.clone()].into(),
            ..Host::default()
        });
        cx.on_window_closed(|cx, id| window_closed(id, cx)).detach();
        loading::start(cx);
    });
    wait_for(cx, "the index and launcher plugin", |cx| {
        let host = cx.global::<Host>();
        assert!(host.failures.is_empty(), "{:?}", host.failures);
        (crate::plugins::services::index_status(cx) == "ready" && host.loaded.contains_key(&id))
            .then_some(())
    });
    cx.update(|cx| {
        assert!(cx.windows().is_empty());
        assert!(!crate::plugins::is_running(&id, cx.global::<Host>()));
        send_command(&id, json!({"id": "toggle", "source": "hotkey"}), None, cx);
    });
    let window = wait_for(cx, "the launcher window", |cx| {
        let host = cx.global::<Host>();
        assert!(host.failures.is_empty(), "{:?}", host.failures);
        cx.windows()
            .into_iter()
            .find_map(|handle| handle.downcast::<Popup>())
    });
    cx.simulate_input(window.into(), "full-launcher-fixture");
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(36));
    wait_for(cx, "indexed results", |cx| {
        let host = cx.global::<Host>();
        assert!(host.failures.is_empty(), "{:?}", host.failures);
        let popup = window.read(cx).unwrap();
        let result = popup.rows.first()?;
        assert_eq!(popup.rows.len(), 1);
        assert!(matches!(&result.target, Target::File(path) if path == &file));
        Some(())
    });
    wait_for(cx, "the preview of the selected result", |cx| {
        window
            .update(cx, |popup, window, cx| {
                let ready = popup
                    .embedded
                    .as_ref()
                    .is_some_and(|(_, preview, _)| preview.read(cx).active());
                if !ready {
                    window.refresh();
                }
                ready.then_some(())
            })
            .unwrap()
    });
    cx.simulate_keystrokes(window.into(), "enter");
    wait_for(cx, "the selected file to open", |_cx| {
        (shell.opened.lock().as_slice() == std::slice::from_ref(&file)).then_some(())
    });
    check_power_confirmation(&id, cx);
}

fn check_power_confirmation(id: &str, cx: &mut TestAppContext) {
    cx.update(|cx| send_command(id, json!({"id": "toggle", "source": "hotkey"}), None, cx));
    let window = wait_for(cx, "another popup", |cx| {
        let host = cx.global::<Host>();
        assert!(host.failures.is_empty(), "{:?}", host.failures);
        cx.windows()
            .into_iter()
            .find_map(|handle| handle.downcast::<Popup>())
    });
    cx.simulate_input(window.into(), "shutdown");
    cx.run_until_parked();
    cx.executor()
        .advance_clock(QUERY_DELAY + Duration::from_millis(1));
    wait_for(cx, "the power result", |cx| {
        let view = window.read(cx).ok()?;
        let row = view.rows.first()?;
        if matches!(&row.target, Target::System(key) if key == "shutdown") {
            assert_eq!(row.label, t!("plugins.desktop.shutdown"));
            Some(())
        } else {
            None
        }
    });
    cx.simulate_keystrokes(window.into(), "enter");
    wait_for(cx, "the power confirmation", |cx| {
        window.read(cx).ok()?.confirm.as_ref().map(|_| ())
    });
    cx.simulate_keystrokes(window.into(), "escape");
    wait_for(cx, "the power confirmation to dismiss", |cx| {
        (!window.read(cx).ok()?.confirm.is_open()).then_some(())
    });
}
