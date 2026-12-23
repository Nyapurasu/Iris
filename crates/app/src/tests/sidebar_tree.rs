//! GPUI tests for the folder tree in the sidebar (`workspace/sidebar.rs`): double-clicking a row
//! expands it, as in File Explorer's navigation pane; the tree follows the current folder (#241);
//! This PC collapses to its heading.

use std::sync::Arc;

use gpui::{Modifiers, MouseButton, MouseDownEvent, MouseUpEvent};

use super::*;
use crate::settings::SettingsStore;
use crate::shell::{Place, PlaceKind};

/// The file system the tree is drawn from: `C:\` with `music` and `work\reports\2026`.
fn fs() -> Arc<FakeFs> {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\", vec![dir("music"), dir("work")]);
    fs.insert_dir(r"C:\work", vec![dir("reports"), file("a.txt", 1)]);
    fs.insert_dir(r"C:\work\reports", vec![dir("2026")]);
    fs.insert_dir(r"C:\work\reports\2026", vec![file("q4.pdf", 1)]);
    fs.insert_dir(r"C:\music", Vec::new());
    fs
}

/// A window on `start`, with the drive `C:` under This PC and the tree following the folder
/// (off by default since #416, these tests are about it).
fn window_at<'a>(
    cx: &'a mut TestAppContext,
    fs: Arc<FakeFs>,
    start: &str,
) -> (Entity<Workspace>, &'a mut VisualTestContext) {
    window_following(cx, fs, start, true)
}

/// A window on `start`, with the drive `C:` under This PC, with the tree following the folder or
/// not from the first frame.
fn window_following<'a>(
    cx: &'a mut TestAppContext,
    fs: Arc<FakeFs>,
    start: &str,
    follow: bool,
) -> (Entity<Workspace>, &'a mut VisualTestContext) {
    window_with_places(cx, fs, start, follow, Vec::new())
}

/// [`window_following`] with more places next to the drive `C:` (a mapped network drive, say).
fn window_with_places<'a>(
    cx: &'a mut TestAppContext,
    fs: Arc<FakeFs>,
    start: &str,
    follow: bool,
    more: Vec<Place>,
) -> (Entity<Workspace>, &'a mut VisualTestContext) {
    cx.update(|cx| {
        SettingsStore::global(cx).update(cx, |s, cx| {
            s.update(
                |st| {
                    st.sidebar_follow = follow;
                    if !more.is_empty() {
                        st.hidden_sections
                            .push(crate::settings::SidebarSection::Network);
                    }
                },
                cx,
            );
        });
    });
    let shell = Arc::new(FakeShell::default());
    shell.extra_places.lock().push(Place {
        label: "Local Disk (C:)".into(),
        path: PathBuf::from(r"C:\"),
        kind: PlaceKind::Drive {
            remote: false,
            locked: false,
            space: None,
        },
    });
    shell.extra_places.lock().extend(more);
    let (ws, cx) = setup_workspace_with(cx, fs, shell, start);
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", |v| {
        loaded(start)(v) && v.places.len() > 1
    });
    cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(900.)));
    refresh(cx);
    (ws, cx)
}

/// A window on `C:\work`.
fn window(cx: &mut TestAppContext) -> (Entity<Workspace>, &mut VisualTestContext) {
    window_at(cx, fs(), r"C:\work")
}

fn refresh(cx: &mut VisualTestContext) {
    for _ in 0..3 {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }
}

/// Draws frames until `done`: the tree follows the folder after a frame and lists folders in the
/// background.
fn settle(
    cx: &mut VisualTestContext,
    what: &str,
    mut done: impl FnMut(&mut VisualTestContext) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done(cx) {
        assert!(Instant::now() < deadline, "timed out waiting for: {what}");
        refresh(cx);
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Where the sidebar draws the row with this label.
fn row(cx: &mut VisualTestContext, label: &str) -> gpui::Point<gpui::Pixels> {
    refresh(cx);
    let id: &'static str = Box::leak(format!("sidebar {label}").into_boxed_str());
    cx.debug_bounds(id)
        .unwrap_or_else(|| panic!("no sidebar row {label}"))
        .center()
}

/// The sidebar draws a row with this label.
fn shows(cx: &mut VisualTestContext, label: &str) -> bool {
    let id: &'static str = Box::leak(format!("sidebar {label}").into_boxed_str());
    cx.debug_bounds(id).is_some()
}

/// The rows the sidebar marks as the current folder ("selected" for a screen reader).
fn marked(cx: &mut VisualTestContext) -> Vec<String> {
    screen::connect(cx);
    screen::Screen::read(cx)
        .with_role("TreeItem")
        .filter(|n| n.selected() == Some(true))
        .map(|n| n.label().to_owned())
        .collect()
}

/// A click on the chevron drawn as `selector` (`chev-<depth>-<path>`, `fchev-` under the
/// favorites list), once the row is drawn.
fn click_chevron(cx: &mut VisualTestContext, selector: &str) {
    let selector: &'static str = selector.to_owned().leak();
    settle(cx, selector, |cx| cx.debug_bounds(selector).is_some());
    click_drawn(cx, selector);
}

fn expanded(ws: &Entity<Workspace>, cx: &mut VisualTestContext, path: &str) -> bool {
    ws.update(cx, |ws, cx| {
        ws.sidebar().read(cx).tree().is_open(Path::new(path), false)
    })
}

/// Opens `path` in the active pane, as going there in any way does.
fn open(ws: &Entity<Workspace>, cx: &mut VisualTestContext, path: &str) {
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    view.update(cx, |v, cx| {
        v.navigate(PathBuf::from(path), NavKind::New, cx);
    });
    wait_until(cx, &view, path, loaded(path));
}

fn click(cx: &mut VisualTestContext, at: gpui::Point<gpui::Pixels>, click_count: usize) {
    cx.simulate_event(MouseDownEvent {
        button: MouseButton::Left,
        position: at,
        modifiers: Modifiers::none(),
        click_count,
        first_mouse: false,
    });
    cx.simulate_event(MouseUpEvent {
        button: MouseButton::Left,
        position: at,
        modifiers: Modifiers::none(),
        click_count,
    });
    cx.run_until_parked();
}

fn double_click(cx: &mut VisualTestContext, at: gpui::Point<gpui::Pixels>) {
    click(cx, at, 1);
    click(cx, at, 2);
}

fn this_pc_collapsed(cx: &mut VisualTestContext) -> bool {
    cx.update(|_, cx| {
        SettingsStore::global(cx)
            .read(cx)
            .settings
            .is_collapsed(crate::settings::SidebarSection::ThisPc)
    })
}

/// #242: a double-click on a tree row expands it (and a second one collapses it); the first click
/// still opens the folder, and a single click doesn't expand anything.
#[gpui::test]
fn double_clicking_a_tree_row_expands_it(cx: &mut TestAppContext) {
    // On the drive itself, so following the folder (#241) has nothing to open.
    let (ws, cx) = window_at(cx, fs(), r"C:\");
    let drive = PathBuf::from(r"C:\");
    refresh(cx);
    assert!(!expanded(&ws, cx, r"C:\"), "the drive itself starts closed");

    let at = row(cx, "Local Disk (C:)");
    double_click(cx, at);
    refresh(cx);
    assert!(expanded(&ws, cx, r"C:\"), "a double-click expands it");
    let deadline = Instant::now() + Duration::from_secs(20);
    while ws
        .update(cx, |ws, cx| {
            ws.sidebar()
                .read(cx)
                .tree()
                .children(&drive)
                .cloned()
                .flatten()
        })
        .is_none()
    {
        assert!(Instant::now() < deadline, "subfolders not listed");
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
    // Its subfolders are rows now.
    let _ = row(cx, "work");

    let at = row(cx, "Local Disk (C:)");
    double_click(cx, at);
    refresh(cx);
    assert!(
        !expanded(&ws, cx, r"C:\"),
        "another double-click collapses it"
    );
}

/// #241 #2192: the tree opens down to the folder the active pane shows and marks it; what it
/// opened stays open once the folder is elsewhere, as do the folders the user opened.
#[gpui::test]
fn the_tree_follows_the_current_folder(cx: &mut TestAppContext) {
    // `music` has a subfolder, so its row has a chevron to open it with.
    let fs = fs();
    fs.insert_dir(r"C:\music\jazz", Vec::new());
    let (ws, cx) = window_at(cx, fs, r"C:\work");
    settle(cx, "the drive opens to work", |cx| {
        expanded(&ws, cx, r"C:\") && shows(cx, "work")
    });
    assert!(
        !expanded(&ws, cx, r"C:\work"),
        "the current folder itself stays closed"
    );
    assert_eq!(marked(cx), ["work"], "and is the one marked");

    open(&ws, cx, r"C:\work\reports\2026");
    settle(cx, "the tree opens down to 2026", |cx| {
        expanded(&ws, cx, r"C:\work") && expanded(&ws, cx, r"C:\work\reports") && shows(cx, "2026")
    });

    // A folder the user opens is theirs.
    click_chevron(cx, r"chev-1-C:\music");
    assert!(expanded(&ws, cx, r"C:\music"));

    // Back on a folder right under the drive: what the tree opened for 2026 stays open.
    open(&ws, cx, r"C:\music");
    for _ in 0..5 {
        refresh(cx);
    }
    assert!(expanded(&ws, cx, r"C:\work"), "the followed branch stays");
    assert!(expanded(&ws, cx, r"C:\work\reports"));
    assert!(expanded(&ws, cx, r"C:\"), "music is under the drive");
    assert!(
        expanded(&ws, cx, r"C:\music"),
        "the user's folder stays open"
    );
    assert!(shows(cx, "2026"));
}

/// #2192: going to a folder in the tree that is not a sibling of the followed one (a click on its
/// row) leaves what following opened for the earlier folder open.
#[gpui::test]
#[cfg_attr(not(windows), ignore = "Windows drive letters")]
fn clicking_a_tree_folder_keeps_the_followed_branch_open(cx: &mut TestAppContext) {
    let (ws, cx) = window_at(cx, fs(), r"C:\work");
    open(&ws, cx, r"C:\work\reports\2026");
    settle(cx, "the tree opens down to 2026", |cx| {
        expanded(&ws, cx, r"C:\work\reports") && shows(cx, "2026")
    });
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    let at = row(cx, "music");
    click(cx, at, 1);
    wait_until(cx, &view, "music opens", loaded(r"C:\music"));
    for _ in 0..5 {
        refresh(cx);
    }
    assert!(expanded(&ws, cx, r"C:\work"));
    assert!(expanded(&ws, cx, r"C:\work\reports"));
    assert!(shows(cx, "2026"));
}

/// #2193: leaving a mapped network drive for a local folder keeps the branch following opened
/// under it.
#[gpui::test]
#[cfg_attr(not(windows), ignore = "Windows drive letters")]
fn a_network_branch_stays_open_after_leaving_it(cx: &mut TestAppContext) {
    let fs = fs();
    fs.insert_dir(r"Z:\", vec![dir("share")]);
    fs.insert_dir(r"Z:\share", vec![dir("docs")]);
    fs.insert_dir(r"Z:\share\docs", vec![file("a.txt", 1)]);
    let net = Place {
        label: "share (Z:)".into(),
        path: PathBuf::from(r"Z:\"),
        kind: PlaceKind::Drive {
            remote: true,
            locked: false,
            space: None,
        },
    };
    let (ws, cx) = window_with_places(cx, fs, r"Z:\share\docs", true, vec![net]);
    settle(cx, "the network drive opens to docs", |cx| {
        expanded(&ws, cx, r"Z:\") && expanded(&ws, cx, r"Z:\share")
    });
    open(&ws, cx, r"C:\music");
    for _ in 0..5 {
        refresh(cx);
    }
    assert!(expanded(&ws, cx, r"Z:\"), "the network drive stays open");
    assert!(expanded(&ws, cx, r"Z:\share"));
}

/// A branch the tree opened by itself and the user then closed stays closed while the folder
/// doesn't change, and is the user's from then on.
#[gpui::test]
fn closing_a_followed_branch_is_left_alone(cx: &mut TestAppContext) {
    let (ws, cx) = window(cx);
    settle(cx, "the drive opens", |cx| expanded(&ws, cx, r"C:\"));
    click_chevron(cx, r"chev-0-C:\");
    for _ in 0..5 {
        refresh(cx);
    }
    assert!(
        !expanded(&ws, cx, r"C:\"),
        "not opened again behind the user"
    );
}

/// The This PC heading collapses the section (remembered); while it is collapsed the tree doesn't
/// follow, and expanded again it catches up.
#[gpui::test]
fn this_pc_collapses_and_stops_following(cx: &mut TestAppContext) {
    let (ws, cx) = window(cx);
    settle(cx, "the drive opens", |cx| expanded(&ws, cx, r"C:\"));
    assert!(shows(cx, "Local Disk (C:)"));

    let header = cx
        .debug_bounds("this-pc-header")
        .expect("This PC has a heading")
        .center();
    click(cx, header, 1);
    refresh(cx);
    assert!(this_pc_collapsed(cx), "kept in the settings");
    assert!(!shows(cx, "Local Disk (C:)"), "the drives are hidden");

    open(&ws, cx, r"C:\work\reports");
    for _ in 0..5 {
        refresh(cx);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        !expanded(&ws, cx, r"C:\work"),
        "nothing is opened while This PC is collapsed"
    );

    let header = cx.debug_bounds("this-pc-header").unwrap().center();
    click(cx, header, 1);
    assert!(!this_pc_collapsed(cx));
    settle(cx, "the tree catches up with reports", |cx| {
        expanded(&ws, cx, r"C:\work") && shows(cx, "reports")
    });
    assert!(shows(cx, "Local Disk (C:)"));
}

/// The row of a folder deep in a long list is scrolled into view when the tree opens to it.
#[gpui::test]
fn the_current_folder_is_scrolled_into_view(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\", vec![dir("work")]);
    let mut many: Vec<Entry> = (1..=40).map(|i| dir(&format!("d{i:02}"))).collect();
    many.push(dir("zeta"));
    fs.insert_dir(r"C:\work", many);
    fs.insert_dir(r"C:\work\zeta", vec![dir("deep")]);
    fs.insert_dir(r"C:\work\zeta\deep", Vec::new());
    let (ws, cx) = window_at(cx, fs, r"C:\");
    cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(480.)));
    refresh(cx);

    open(&ws, cx, r"C:\work\zeta\deep");
    settle(cx, "the row of deep is in view", |cx| {
        let (Some(frame), Some(row)) = (
            cx.debug_bounds("sidebar-places-frame"),
            cx.debug_bounds("sidebar deep"),
        ) else {
            return false;
        };
        row.top() >= frame.top() - gpui::px(1.) && row.bottom() <= frame.bottom() + gpui::px(1.)
    });
    assert!(
        ws.update(cx, |ws, cx| ws.sidebar().read(cx).places_overflow()) > gpui::px(0.),
        "the places had to scroll"
    );
}

/// A long `C:\work` with `zeta\deep` at its end, the window short: following `deep` has to scroll.
fn deep_window(cx: &mut TestAppContext) -> (Entity<Workspace>, &mut VisualTestContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\", vec![dir("work")]);
    let mut many: Vec<Entry> = (1..=40).map(|i| dir(&format!("d{i:02}"))).collect();
    many.push(dir("zeta"));
    fs.insert_dir(r"C:\work", many);
    fs.insert_dir(r"C:\work\zeta", vec![dir("deep")]);
    fs.insert_dir(r"C:\work\zeta\deep", Vec::new());
    let (ws, cx) = window_at(cx, fs, r"C:\");
    cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(480.)));
    refresh(cx);
    (ws, cx)
}

fn change(cx: &mut VisualTestContext, f: impl FnOnce(&mut crate::settings::Settings) + 'static) {
    cx.update(|_, cx| SettingsStore::global(cx).update(cx, |s, cx| s.update(f, cx)));
    cx.run_until_parked();
}

/// #424 (it was #307: stay on the favorite): working in a folder inside a favorite, the tree
/// opens under This PC and the sidebar scrolls to the folder's row there, as File Explorer does.
#[gpui::test]
fn inside_a_favorite_the_sidebar_scrolls_to_the_folder(cx: &mut TestAppContext) {
    let (ws, cx) = deep_window(cx);
    change(cx, |st| {
        st.favorites = Some(vec![PathBuf::from(r"C:\work")]);
    });
    open(&ws, cx, r"C:\work\zeta\deep");
    settle(cx, "the tree opens to deep", |cx| {
        expanded(&ws, cx, r"C:\work\zeta")
    });
    for _ in 0..5 {
        refresh(cx);
    }
    assert!(
        ws.update(cx, |ws, cx| ws.sidebar().read(cx).places_overflow()) > gpui::px(0.),
        "the places overflow"
    );
    assert!(
        ws.update(cx, |ws, cx| ws.sidebar().read(cx).places_offset()) < gpui::px(0.),
        "the sidebar scrolled"
    );
    settle(cx, "deep is in view", |cx| {
        let frame = cx.debug_bounds("sidebar-places-frame");
        let deep = cx.debug_bounds("sidebar deep");
        matches!(
            (frame, deep),
            (Some(f), Some(d)) if d.top() >= f.top() && d.bottom() <= f.bottom()
        )
    });
}

/// #299: following the folder turned off, the tree opens only where the user opens it.
#[gpui::test]
fn following_the_folder_can_be_turned_off(cx: &mut TestAppContext) {
    let (ws, cx) = window(cx);
    settle(cx, "the drive opens to work", |cx| {
        expanded(&ws, cx, r"C:\")
    });
    change(cx, |st| st.sidebar_follow = false);
    open(&ws, cx, r"C:\work\reports\2026");
    for _ in 0..5 {
        refresh(cx);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!expanded(&ws, cx, r"C:\work"), "nothing more is opened");
    assert!(expanded(&ws, cx, r"C:\"), "what was open stays open");
}

/// The favorite rows are drawn whole under Home while the tree opens to the current folder on
/// start: following the folder doesn't scroll them away or leave them cut.
#[gpui::test]
fn favorite_rows_stay_in_view_while_the_tree_follows(cx: &mut TestAppContext) {
    let (_ws, cx) = window_at(cx, fs(), r"C:\work\reports\2026");
    cx.update(|_, cx| {
        SettingsStore::global(cx).update(cx, |s, cx| {
            s.update(
                |st| {
                    st.favorites =
                        Some(vec![PathBuf::from(r"C:\music"), PathBuf::from(r"C:\work")]);
                },
                cx,
            );
        });
    });
    settle(cx, "the tree opened to 2026", |cx| shows(cx, "2026"));
    refresh(cx);
    let frame = cx
        .debug_bounds("sidebar-places-frame")
        .expect("the places are drawn");
    for slot in ["pin-row-0", "pin-row-1"] {
        let tile = cx.debug_bounds(slot).expect("a favorite row");
        assert!(
            tile.top() >= frame.top() - gpui::px(1.)
                && tile.bottom() <= frame.bottom() + gpui::px(1.),
            "{slot} {tile:?} in {frame:?}"
        );
    }
}

fn right_click(cx: &mut VisualTestContext, at: gpui::Point<gpui::Pixels>) {
    cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    cx.run_until_parked();
}

/// Opens the menu of the sidebar's empty space, below the last place.
fn open_space_menu(cx: &mut VisualTestContext) {
    refresh(cx);
    let at = cx
        .debug_bounds("sidebar-places-frame")
        .expect("the sidebar places are drawn")
        .bottom_left()
        + gpui::point(gpui::px(8.), gpui::px(-8.));
    right_click(cx, at);
}

/// The open menu's row for "Expand to open folder": its place and whether it is checked.
fn follow_row(ws: &Entity<Workspace>, cx: &mut VisualTestContext) -> (usize, bool) {
    let label = t!("sidebar.follow_folder").into_owned();
    let labels = ws
        .update(cx, |ws, _| ws.menu_labels())
        .expect("a menu is open");
    let ix = labels
        .iter()
        .position(|l| *l == label)
        .unwrap_or_else(|| panic!("no {label:?} in {labels:?}"));
    let checks = ws
        .update(cx, |ws, _| ws.menu_checks())
        .expect("a menu is open");
    (ix, checks[ix])
}

fn follow_setting(cx: &mut VisualTestContext) -> bool {
    cx.update(|_, cx| SettingsStore::global(cx).read(cx).settings.sidebar_follow)
}

/// #416: a new install doesn't open the tree to the current folder; the menu of the sidebar's
/// empty space has the item, unchecked, and choosing it turns following on, opens the tree to
/// the folder and saves the setting.
#[gpui::test]
fn the_tree_does_not_follow_until_the_menu_turns_it_on(cx: &mut TestAppContext) {
    let (ws, cx) = window_following(cx, fs(), r"C:\work\reports\2026", false);
    for _ in 0..5 {
        refresh(cx);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!expanded(&ws, cx, r"C:\work"), "nothing opened by itself");
    assert!(!follow_setting(cx));

    open_space_menu(cx);
    let (ix, checked) = follow_row(&ws, cx);
    assert!(!checked, "off, so no check");
    side_menus::pick_row(cx, ix);
    settle(cx, "the tree opens to 2026", |cx| {
        expanded(&ws, cx, r"C:\work\reports")
    });
    assert!(follow_setting(cx));
    assert!(expanded(&ws, cx, r"C:\"), "the drive is open too");
    // What is written is what is read back.
    let saved = cx.update(|_, cx| SettingsStore::global(cx).read(cx).settings.clone());
    let bytes = serde_json::to_vec(&saved).expect("settings serialize");
    let back: crate::settings::Settings = serde_json::from_slice(&bytes).expect("settings read");
    assert!(back.sidebar_follow);

    open_space_menu(cx);
    assert!(follow_row(&ws, cx).1, "on, so checked");
}

/// #416: turned off from the menu, the tree stays as it is: nothing closes.
#[gpui::test]
fn turning_following_off_from_the_menu_leaves_the_tree(cx: &mut TestAppContext) {
    let (ws, cx) = window_at(cx, fs(), r"C:\work\reports\2026");
    settle(cx, "the tree opens to 2026", |cx| {
        expanded(&ws, cx, r"C:\work\reports")
    });
    open_space_menu(cx);
    let (ix, checked) = follow_row(&ws, cx);
    assert!(checked, "on, so checked");
    side_menus::pick_row(cx, ix);
    refresh(cx);
    assert!(!follow_setting(cx));
    assert!(expanded(&ws, cx, r"C:\work") && expanded(&ws, cx, r"C:\work\reports"));
    assert!(expanded(&ws, cx, r"C:\"));

    open_space_menu(cx);
    assert!(!follow_row(&ws, cx).1, "off, so no check");
}

fn favorite_expanded(ws: &Entity<Workspace>, cx: &mut VisualTestContext, path: &str) -> bool {
    ws.update(cx, |ws, cx| {
        ws.sidebar().read(cx).tree().is_open(Path::new(path), true)
    })
}

/// #424: following the folder opens the tree under This PC only. A favorite that holds the
/// current folder stays closed, as the user left it.
#[gpui::test]
fn following_a_folder_in_a_favorite_leaves_the_favorite_closed(cx: &mut TestAppContext) {
    let (ws, cx) = window_at(cx, fs(), r"C:\work");
    change(cx, |st| st.pinned = vec![PathBuf::from(r"C:\work")]);
    open(&ws, cx, r"C:\work\reports\2026");
    settle(cx, "the tree opens to 2026", |cx| {
        expanded(&ws, cx, r"C:\work\reports")
    });
    assert!(expanded(&ws, cx, r"C:\work"), "This PC's row opened");
    assert!(
        !favorite_expanded(&ws, cx, r"C:\work"),
        "the favorite's row stays closed"
    );
    assert!(!favorite_expanded(&ws, cx, r"C:\work\reports"));
}

/// #424: the current folder is a favorite: its own row is the selected one and nothing opens
/// for it, neither under the favorite nor under This PC.
#[gpui::test]
fn a_favorite_that_is_the_current_folder_is_selected_as_it_is(cx: &mut TestAppContext) {
    // Following is off while the window goes to the favorite, so the tree is still closed.
    let (ws, cx) = window_following(cx, fs(), r"C:\music", false);
    change(cx, |st| st.pinned = vec![PathBuf::from(r"C:\work\reports")]);
    open(&ws, cx, r"C:\work\reports");
    refresh(cx);
    change(cx, |st| st.sidebar_follow = true);
    for _ in 0..5 {
        refresh(cx);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!expanded(&ws, cx, r"C:\"), "nothing opened under This PC");
    assert!(!expanded(&ws, cx, r"C:\work"));
    assert!(!favorite_expanded(&ws, cx, r"C:\work\reports"));
    assert!(
        ws.update(cx, |ws, cx| ws.sidebar().read(cx).favorite_selected()),
        "the favorite's row is the selected one"
    );
}

/// #424: the favorite that was the current folder is unpinned: the tree opens to the folder, as
/// it does for any folder.
#[gpui::test]
fn unpinning_the_current_folder_follows_it(cx: &mut TestAppContext) {
    let (ws, cx) = window_following(cx, fs(), r"C:\music", false);
    change(cx, |st| st.pinned = vec![PathBuf::from(r"C:\work\reports")]);
    open(&ws, cx, r"C:\work\reports");
    refresh(cx);
    change(cx, |st| st.sidebar_follow = true);
    for _ in 0..5 {
        refresh(cx);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!expanded(&ws, cx, r"C:\work"), "a favorite: nothing opens");
    // Frames at a favorite schedule nothing: there is nothing to follow.
    let scheduled = ws.update(cx, |ws, cx| ws.sidebar().read(cx).follows_scheduled());
    for _ in 0..5 {
        refresh(cx);
    }
    assert_eq!(
        ws.update(cx, |ws, cx| ws.sidebar().read(cx).follows_scheduled()),
        scheduled
    );

    change(cx, |st| st.pinned = Vec::new());
    settle(cx, "the tree opens to reports", |cx| {
        expanded(&ws, cx, r"C:\work")
    });
    assert!(expanded(&ws, cx, r"C:\"));
}

/// Only rows that reached the viewport get checked. Hidden directories do not
/// count, and the first directory can be well past the first batch of files.
#[gpui::test]
fn only_visible_branches_get_chevrons(cx: &mut TestAppContext) {
    let fs = fs();
    fs.insert_dir(r"C:\a-empty", vec![]);
    let files = || {
        (0..64)
            .map(|i| file(&format!("f{i}"), 1))
            .collect::<Vec<_>>()
    };
    fs.insert_dir(r"C:\b-files", files());
    fs.insert_dir(
        r"C:\c-hidden",
        vec![Entry::new("secret", EntryKind::Dir, 0, None, 0x12)],
    );
    fs.insert_dir(r"C:\d-nested", files());
    fs.insert_dir(r"C:\d-nested\child", vec![]);
    for i in 0..100 {
        fs.insert_dir(format!(r"C:\z{i:03}"), vec![]);
    }
    fs.insert_dir(r"C:\z099\child", vec![]);
    let (ws, cx) = window_following(cx, Arc::clone(&fs), r"C:\music", false);
    change(cx, |s| s.show_hidden = false);
    click_chevron(cx, r"chev-0-C:\");
    settle(cx, "visible folders checked", |cx| {
        cx.debug_bounds(r"chev-1-C:\d-nested").is_some()
    });
    for name in ["a-empty", "b-files", "c-hidden"] {
        assert!(shows(cx, name));
        let id: &'static str = format!(r"chev-1-C:\{name}").leak();
        assert!(
            cx.debug_bounds(id).is_none(),
            "{name} has no visible subfolder"
        );
        assert_eq!(fs.listings_of(Path::new(r"C:\").join(name).as_path()), 1);
    }
    assert_eq!(fs.listings_of(Path::new(r"C:\z099")), 0);
    change(cx, |s| s.show_hidden = true);
    settle(cx, "hidden folder becomes visible", |cx| {
        cx.debug_bounds(r"chev-1-C:\c-hidden").is_some()
    });
    let sidebar = ws.read_with(cx, |ws, _| ws.sidebar().clone());
    sidebar.update(cx, |s, cx| s.scroll_places(s.places_overflow(), cx));
    settle(cx, "newly visible branch checked", |cx| {
        cx.debug_bounds(r"chev-1-C:\z099").is_some()
    });
    assert_eq!(fs.listings_of(Path::new(r"C:\z050")), 0);
}

/// A shortcut in Favorites leaves the regular This PC tree free to expand.
#[gpui::test]
fn a_favorite_row_has_no_chevron_but_its_twin_can_expand(cx: &mut TestAppContext) {
    let (ws, cx) = window_following(cx, fs(), r"C:\music", false);
    change(cx, |st| {
        st.tab_layout = crate::settings::TabLayout::Horizontal;
        st.pinned = vec![PathBuf::from(r"C:\work")];
    });
    refresh(cx);
    assert!(cx.debug_bounds(r"fchev-0-C:\work").is_none());
    if !expanded(&ws, cx, r"C:\") {
        click_chevron(cx, r"chev-0-C:\");
    }
    settle(cx, "the normal folder row", |cx| {
        cx.debug_bounds(r"chev-1-C:\work").is_some()
    });
    click_chevron(cx, r"chev-1-C:\work");
    assert!(expanded(&ws, cx, r"C:\work"));
    assert!(!favorite_expanded(&ws, cx, r"C:\work"));
}

#[gpui::test]
fn expanding_a_branch_keeps_favorites_and_grows_the_new_row(cx: &mut TestAppContext) {
    let (ws, cx) = window_following(cx, fs(), r"C:\music", false);
    change(cx, |st| {
        st.tab_layout = crate::settings::TabLayout::Horizontal;
        st.favorites = Some(
            (0..9)
                .map(|i| PathBuf::from(format!(r"C:\pin{i}")))
                .collect(),
        );
    });
    refresh(cx);
    if !expanded(&ws, cx, r"C:\") {
        click_chevron(cx, r"chev-0-C:\");
    }
    settle(cx, "work under the drive", |cx| {
        cx.debug_bounds(r"chev-1-C:\work").is_some()
    });
    cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(510.)));
    refresh(cx);
    let sidebar = ws.read_with(cx, |ws, _| ws.sidebar().clone());
    sidebar.update(cx, |s, cx| s.scroll_places(s.places_overflow(), cx));
    refresh(cx);
    let target = cx.debug_bounds(r"chev-1-C:\work").unwrap().center();
    assert!(
        cx.debug_bounds("sidebar-places-frame")
            .unwrap()
            .contains(&target)
    );
    let last = cx.debug_bounds("pin-row-8").unwrap();
    crate::motion::force_for_test(true);
    cx.update(|_, cx| cx.set_reduce_motion(false));
    click_chevron(cx, r"chev-1-C:\work");
    assert!(expanded(&ws, cx, r"C:\work"));
    settle(cx, "first frame of the branch", |cx| shows(cx, "reports"));
    cx.executor().advance_clock(Duration::from_millis(60));
    refresh(cx);
    let mid = cx.debug_bounds("sidebar reports").unwrap().size.height;
    assert!(
        mid > gpui::px(0.) && mid < crate::theme::h_row_side(),
        "{mid:?}"
    );
    assert_eq!(cx.debug_bounds("pin-row-8"), Some(last));
    cx.executor().advance_clock(Duration::from_millis(150));
    refresh(cx);
    assert_eq!(
        cx.debug_bounds("sidebar reports").unwrap().size.height,
        crate::theme::h_row_side()
    );
    assert_eq!(cx.debug_bounds("pin-row-8"), Some(last));
    crate::motion::force_for_test(false);
}

/// #673: a drive's usage bar stays inside its row at every density. A compact row was shorter
/// than the line, the gap and the bar, so the bar hung below the row and the last drive's was cut
/// off where the places end.
#[gpui::test]
fn a_drives_usage_bar_stays_inside_its_row(cx: &mut TestAppContext) {
    use crate::settings::Density;
    let shell = Arc::new(FakeShell::default());
    shell.extra_places.lock().push(Place {
        label: "Local Disk (C:)".into(),
        path: PathBuf::from(r"C:\"),
        kind: PlaceKind::Drive {
            remote: false,
            locked: false,
            space: Some((40, 100)),
        },
    });
    let (ws, cx) = setup_workspace_with(cx, fs(), shell, r"C:\work");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", |v| {
        loaded(r"C:\work")(v) && v.places.len() > 1
    });
    cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(900.)));
    for density in [Density::Compact, Density::Standard, Density::Comfortable] {
        cx.update(|_, cx| {
            SettingsStore::global(cx).update(cx, |s, cx| s.update(|st| st.density = density, cx));
        });
        refresh(cx);
        let row = cx
            .debug_bounds("sidebar Local Disk (C:)")
            .expect("the drive's row is drawn");
        let bar = cx
            .debug_bounds("drive usage bar")
            .expect("the drive's usage bar is drawn");
        assert!(
            bar.top() > row.top() && bar.bottom() <= row.bottom(),
            "{density:?}: the bar {bar:?} is inside its row {row:?}"
        );
    }
}
