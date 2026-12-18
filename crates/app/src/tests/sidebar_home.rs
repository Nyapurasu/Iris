//! GPUI tests: the sidebar and the Home page.

use super::*;

#[gpui::test]
fn pinned_folders_open_directly_from_favorites(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\p", vec![dir("a"), dir("b"), file("f.txt", 1)]);
    fs.insert_dir(
        r"C:\p\b",
        vec![dir("y"), dir("x"), dir("Z"), file("g.txt", 1)],
    );
    fs.insert_dir(r"C:\p\b\x", vec![dir("deep")]);
    fs.insert_many(r"C:\p\a", 1);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\p");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(r"C:\p"));
    wait_until(cx, &view, "sidebar", |v| !v.places.is_empty());
    let b = PathBuf::from(r"C:\p\b");

    // Folder context menu: add to the sidebar's favorites.
    right_click(&view, cx, Some(1));
    let labels = menu_labels(&view, cx).expect("menu should be open");
    assert!(
        labels.contains(&t!("sidebar.add_favorite").into_owned()),
        "{labels:?}"
    );
    run_command(&view, cx, MenuCommand::TogglePin);
    // One entry: goes to a free tile (one after the default Desktop), not the list.
    assert_eq!(
        labels
            .iter()
            .filter(|l| l.to_lowercase().contains("favorite"))
            .count(),
        1,
        "a single \"Add to favorites\" item: {labels:?}"
    );
    assert_eq!(
        settings(cx).favorites,
        Some(vec![PathBuf::from(r"C:\home\Desktop"), b.clone()])
    );
    assert!(settings(cx).pinned.is_empty());
    // Already a favorite: the menu shows "Remove from favorites", which takes it off the tiles.
    right_click(&view, cx, Some(1));
    let labels = menu_labels(&view, cx).unwrap();
    assert!(
        labels.contains(&t!("sidebar.remove_favorite").into_owned()),
        "{labels:?}"
    );
    run_command(&view, cx, MenuCommand::TogglePin);
    assert_eq!(
        settings(cx).favorites,
        Some(vec![PathBuf::from(r"C:\home\Desktop")])
    );

    // This folder has children, but a favorite opens it directly and has no chevron.
    let pin = b.clone();
    cx.update(|_, cx| {
        crate::settings::SettingsStore::global(cx).update(cx, |s, cx| {
            s.update(
                move |st| {
                    st.tab_layout = crate::settings::TabLayout::Horizontal;
                    st.pinned = vec![pin];
                },
                cx,
            );
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("sidebar b").is_some());
    assert!(cx.debug_bounds(r"fchev-0-C:\p\b").is_none());
    click_drawn(cx, "sidebar b");
    wait_until(cx, &view, "favorite opens", loaded(r"C:\p\b"));
    assert!(cx.debug_bounds(r"fchev-0-C:\p\b").is_none());
    assert!(!ws.update(cx, |ws, cx| ws.sidebar().read(cx).tree().is_open(&b, true)));

    // Entering a folder records it in Recent (for Ctrl+T).
    view.update(cx, |v, cx| {
        v.navigate(PathBuf::from(r"C:\p\a"), NavKind::New, cx);
    });
    wait_until(cx, &view, "load", loaded(r"C:\p\a"));
    assert_eq!(settings(cx).recent.first(), Some(&PathBuf::from(r"C:\p\a")));
}

pub(super) fn click_recent_in_wide_home(cx: &mut VisualTestContext, deadline: Instant) {
    // Home measures its width on the first frame. Wait for the two columns to
    // move side by side before clicking the tab at its final position.
    loop {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        if let (Some(folders), Some(tab)) = (
            cx.debug_bounds("home-folders-column"),
            cx.debug_bounds("home-files-recent-tab"),
        ) && tab.left() >= folders.right()
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "Recent tab never moved into place"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    click_drawn(cx, "home-files-recent-tab");
}

/// Home lists only the ten most recent files, newest first, even if the shell returns more.
#[gpui::test]
fn home_lists_the_ten_most_recent_files(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\t", vec![file("a.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    let now = SystemTime::now();
    *shell.recent.lock() = (0..15)
        .map(|i| crate::home::RecentFile {
            path: PathBuf::from(format!(r"C:\docs\file{i}.txt")),
            used: now - Duration::from_secs(60 * i),
        })
        .collect();
    let (_ws, cx) = setup_workspace_with(cx, fs, Arc::clone(&shell), r"C:\t");
    // Tall enough that every row is on the page.
    cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(1600.)));
    screen::connect(cx);
    open_home(cx, false);
    let deadline = Instant::now() + Duration::from_secs(20);
    click_recent_in_wide_home(cx, deadline);
    // The recent files as Home lists them, by name ("file0.txt, docs": name, folder).
    let rows = |cx: &mut VisualTestContext| -> Vec<String> {
        screen::Screen::read(cx)
            .in_order()
            .into_iter()
            .filter(|n| {
                n.role() == "Button"
                    && n.made_as("home-recent")
                    && !n.made_as("home-pin")
                    && !n.made_as("home-reveal")
            })
            .map(|n| n.label().split(", ").next().unwrap_or_default().to_owned())
            .collect()
    };
    let listed = loop {
        let listed = rows(cx);
        if !listed.is_empty() {
            break listed;
        }
        assert!(Instant::now() < deadline, "recent files never loaded");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(*shell.recent_limit.lock(), Some(crate::home::RECENT_MAX));
    assert_eq!(listed.len(), 10, "{listed:?}");
    assert_eq!(listed[0], "file0.txt");
    assert_eq!(listed[9], "file9.txt");
}

/// #330: a drive plugged in while Iris runs shows in the sidebar of every window right away,
/// not only after a restart, and goes away when pulled out.
#[gpui::test]
fn a_drive_plugged_in_shows_in_the_sidebar(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\d", vec![file("a.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    let (ws, cx) = setup_workspace_with(cx, fs, Arc::clone(&shell), r"C:\d");
    cx.run_until_parked();
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    let has_usb = |v: &Explorer| v.places.iter().any(|p| p.path == Path::new(r"E:\"));
    assert!(!view.update(cx, |v, _| has_usb(v)));

    shell.extra_places.lock().push(Place {
        label: "USB Drive (E:)".into(),
        path: PathBuf::from(r"E:\"),
        kind: PlaceKind::Drive {
            remote: false,
            locked: false,
            space: None,
        },
    });
    cx.cx.update(crate::workspace::reload_places_everywhere);
    wait_until(cx, &view, "the new drive", has_usb);

    shell.extra_places.lock().clear();
    cx.cx.update(crate::workspace::reload_places_everywhere);
    wait_until(cx, &view, "the drive gone", |v| !has_usb(v));
}

/// A folder opened from Home that can't be listed (a phone that doesn't answer, a server that is
/// away) leaves Home where it was, with the reason on it: the folder under Home was never gone
/// to, and the history has no step for it.
#[gpui::test]
#[cfg_attr(not(windows), ignore = "written with Windows paths")]
fn a_folder_that_fails_to_open_from_home_leaves_home(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\w", vec![dir("a")]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\w");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(r"C:\w"));
    cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(900.)));
    open_home(cx, false);
    assert!(cx.debug_bounds("home-path-row").is_some(), "Home opens");
    view.update(cx, |v, cx| {
        v.navigate(PathBuf::from(r"C:\gone\deep"), NavKind::New, cx);
    });
    wait_until(cx, &view, "the failure", |v| v.error.is_some());
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("home-path-row").is_some(),
        "Home is still here"
    );
    view.update(cx, |v, _| {
        assert_eq!(v.page(), Some(iris_core::NavPage::Home));
        assert_eq!(
            v.history_menu(true),
            [iris_core::Location::Folder(PathBuf::from(r"C:\w"))]
        );
    });
}
