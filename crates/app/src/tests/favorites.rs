//! GPUI tests for sidebar favorite rows and Home favorite layouts.

use gpui::{Bounds, Modifiers, MouseButton, Pixels, Point, point, px};

use super::*;
use crate::settings::{Settings, SettingsStore};

/// Too long for a tile.
const LONG: &str = "Quarterly reports for the board";

fn p(name: &str) -> PathBuf {
    PathBuf::from(r"C:\w").join(name)
}

fn change(cx: &mut VisualTestContext, f: impl FnOnce(&mut Settings) + 'static) {
    cx.update(|_, cx| SettingsStore::global(cx).update(cx, |s, cx| s.update(f, cx)));
    cx.run_until_parked();
}

fn current(cx: &mut VisualTestContext) -> Settings {
    cx.update(|_, cx| SettingsStore::global(cx).read(cx).settings.clone())
}

fn refresh(cx: &mut VisualTestContext) {
    for _ in 0..3 {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }
}

fn drawn(cx: &mut VisualTestContext, selector: &str) -> bool {
    let id: &'static str = Box::leak(selector.to_owned().into_boxed_str());
    cx.debug_bounds(id).is_some()
}

/// A window on `C:\w`, whose folders `a` to `d` and [`LONG`] can be favorites, and the shell that
/// would run any file operation.
fn window_and_shell(
    cx: &mut TestAppContext,
) -> (Entity<Workspace>, Arc<FakeShell>, &mut VisualTestContext) {
    let fs = FakeFs::new();
    let names = ["a", "b", "c", "d", LONG];
    fs.insert_dir(r"C:\w", names.iter().map(|n| dir(n)).collect());
    for name in names {
        fs.insert_dir(p(name), Vec::new());
    }
    let shell = Arc::new(FakeShell::default());
    let (ws, cx) = setup_workspace_with(cx, fs, Arc::clone(&shell), r"C:\w");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(r"C:\w"));
    cx.simulate_resize(gpui::size(px(1200.), px(900.)));
    change(cx, |st| {
        st.tab_layout = crate::settings::TabLayout::Horizontal;
    });
    refresh(cx);
    (ws, shell, cx)
}

/// A window on `C:\w`, whose folders `a` to `d` and [`LONG`] can be favorites.
fn window(cx: &mut TestAppContext) -> (Entity<Workspace>, &mut VisualTestContext) {
    let (ws, _, cx) = window_and_shell(cx);
    (ws, cx)
}

/// Over the file list, outside the sidebar: its blank space below the folders, where nothing
/// takes a favorite.
fn over_the_content() -> Point<Pixels> {
    point(px(700.), px(600.))
}

fn click(cx: &mut VisualTestContext, at: Point<Pixels>) {
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    refresh(cx);
}

/// Drags what was picked up out over the content and lets go there: it shows it would be removed
/// first.
fn drop_outside(cx: &mut VisualTestContext) {
    assert!(
        !drawn(cx, "pin-remove-cue"),
        "over the sidebar: nothing yet"
    );
    let out = over_the_content();
    cx.simulate_mouse_move(out, Some(MouseButton::Left), Modifiers::none());
    refresh(cx);
    assert!(drawn(cx, "pin-remove-cue"), "outside: it shows it would go");
    cx.simulate_mouse_up(out, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    refresh(cx);
    cx.update(|_, cx| assert!(!cx.has_active_drag()));
}

fn bounds(cx: &mut VisualTestContext, selector: &str) -> Bounds<Pixels> {
    let id: &'static str = Box::leak(selector.to_owned().into_boxed_str());
    cx.debug_bounds(id)
        .unwrap_or_else(|| panic!("{selector} is drawn"))
}

#[gpui::test]
fn favorites_use_folder_rows_and_home_follows_density(cx: &mut TestAppContext) {
    use crate::settings::Density;
    let (_, cx) = window(cx);
    cx.simulate_resize(gpui::size(px(1500.), px(900.)));
    change(cx, |st| {
        st.favorites = Some(vec![p("a"), p("b"), p("c")]);
        st.pinned = vec![p("d")];
    });
    refresh(cx);
    let first = bounds(cx, "pin-row-0");
    let last = bounds(cx, "pin-row-3");
    assert_eq!(first.left(), last.left());
    assert!(first.size.height <= crate::theme::h_row_side());
    assert!(last.top() >= first.bottom());

    open_home(cx, false);
    let rows = |cx: &mut VisualTestContext, density| {
        change(cx, move |st| st.density = density);
        refresh(cx);
        [
            bounds(cx, "home-favorite-row-0"),
            bounds(cx, "home-favorite-row-1"),
        ]
    };
    let compact = rows(cx, Density::Compact);
    let standard = rows(cx, Density::Standard);
    let comfortable = rows(cx, Density::Comfortable);
    assert!(compact[0].size.height < standard[0].size.height);
    assert!(standard[0].size.height < comfortable[0].size.height);
    assert_eq!(compact[0].top(), compact[1].top());
    assert_eq!(standard[0].top(), standard[1].top());
    assert!(comfortable[1].top() > comfortable[0].top());
    assert_eq!(comfortable[0].left(), comfortable[1].left());
}

#[gpui::test]
fn sidebar_favorite_groups_open_from_the_heading(cx: &mut TestAppContext) {
    let (_, cx) = window(cx);
    change(cx, |st| {
        st.favorites = Some(vec![p("a")]);
        st.create_favorite_group("Projects");
    });
    let groups = bounds(cx, "favorites-groups").center();
    click(cx, groups);
    assert!(drawn(cx, "favorites-more-menu"));
    assert!(drawn(cx, "pin-row-0"));
}

#[gpui::test]
fn only_the_compact_rail_moves_extra_favorites_to_more(cx: &mut TestAppContext) {
    let (ws, cx) = window(cx);
    change(cx, |st| {
        st.favorites = Some((0..12).map(|n| p(&format!("Favorite {n}"))).collect());
    });
    cx.simulate_resize(gpui::size(px(1200.), px(300.)));
    refresh(cx);
    assert!(drawn(cx, "pin-row-5"));
    assert!(drawn(cx, "pin-row-11"));
    assert!(!drawn(cx, "favorites-groups"));
    let sidebar = ws.update(cx, |ws, _| ws.sidebar().clone());
    assert!(sidebar.update(cx, |s, _| s.places_overflow()) > px(0.));
    cx.simulate_resize(gpui::size(px(1200.), px(1020.)));
    refresh(cx);
    assert!(drawn(cx, "pin-row-11"));
    assert!(!drawn(cx, "favorites-groups"));

    cx.simulate_keystrokes("ctrl-b");
    cx.simulate_resize(gpui::size(px(1200.), px(450.)));
    refresh(cx);
    assert!(drawn(cx, "rail Favorite 5"));
    assert!(!drawn(cx, "rail Favorite 11"));
    let more = bounds(cx, "favorites-groups").center();
    cx.simulate_mouse_move(more, None, Modifiers::none());
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(80));
    refresh(cx);
    assert!(drawn(cx, "favorites-more-menu"));
    assert!(drawn(cx, "fav-more-item-11"));
    assert!(!drawn(cx, "sidebar-peek"));
}

#[gpui::test]
fn favorites_fold_only_from_the_heading_and_not_on_resize(cx: &mut TestAppContext) {
    let (_, cx) = window(cx);
    change(cx, |st| {
        st.favorites = Some((0..12).map(|n| p(&format!("Favorite {n}"))).collect());
    });
    cx.simulate_resize(gpui::size(px(1200.), px(1020.)));
    refresh(cx);
    assert!(drawn(cx, "pin-row-11"));
    crate::motion::force_for_test(true);
    let advance = |cx: &mut VisualTestContext, millis| {
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(millis));
        refresh(cx);
    };
    let height = bounds(cx, "pin-row-0").size.height;
    let mid = |cx: &mut VisualTestContext| {
        let folding = bounds(cx, "favorite-folding").size.height;
        assert!(folding > px(0.) && folding < height, "{folding:?}");
    };

    cx.simulate_resize(gpui::size(px(1200.), px(300.)));
    refresh(cx);
    advance(cx, 75);
    assert!(!drawn(cx, "favorite-folding"));
    assert!(drawn(cx, "pin-row-11"));
    assert!(!drawn(cx, "favorites-groups"));

    cx.simulate_resize(gpui::size(px(1200.), px(1020.)));
    refresh(cx);
    advance(cx, 75);
    assert!(drawn(cx, "pin-row-11"));
    assert!(!drawn(cx, "favorite-folding"));
    assert!(!drawn(cx, "favorites-more-menu"));

    let heading = bounds(cx, "pin-list-label").center();
    click(cx, heading);
    advance(cx, 75);
    mid(cx);
    assert!(
        !drawn(cx, "pin-row-0"),
        "closing rows have no interactive surface"
    );
    click(cx, heading);
    advance(cx, 75);
    mid(cx);
    advance(cx, 120);
    assert!(drawn(cx, "pin-row-11"));
    assert!(!drawn(cx, "favorite-folding"));
    crate::motion::force_for_test(false);
}

fn near(a: Pixels, b: Pixels) -> bool {
    (a - b).abs() < px(2.)
}

fn pick_up(cx: &mut VisualTestContext, cell: Bounds<Pixels>) {
    cx.simulate_mouse_down(cell.center(), MouseButton::Left, Modifiers::none());
    for nudge in [6., 8.] {
        cx.simulate_mouse_move(
            cell.center() + point(px(nudge), px(4.)),
            Some(MouseButton::Left),
            Modifiers::none(),
        );
        refresh(cx);
    }
    cx.update(|_, cx| assert!(cx.has_active_drag()));
}

/// Rests the mouse at `at` long enough for gpui to show the tooltip there.
fn hover_for_tooltip(cx: &mut VisualTestContext, at: Point<Pixels>) {
    cx.simulate_mouse_move(at, None, Modifiers::none());
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(800));
    refresh(cx);
}

/// Picks "Rename" in a favorite's menu, opened with a right click on what is drawn as `selector`
/// (its tile or list row).
fn rename_from_menu(cx: &mut VisualTestContext, selector: &str) {
    side_menus::right_click(cx, selector);
    side_menus::pick(cx, &t!("menu.rename"));
    refresh(cx);
}

/// Starts renaming the favorite at `path`, drawn as `selector`, from its menu, types `name` and
/// presses Enter.
fn rename(
    ws: &Entity<Workspace>,
    cx: &mut VisualTestContext,
    path: &Path,
    selector: &str,
    name: &str,
) {
    rename_from_menu(cx, selector);
    let input = ws
        .update(cx, |ws, cx| ws.sidebar().read(cx).favorite_rename_box(path))
        .expect("the box is open");
    input.update(cx, |input, cx| input.set_text(name.to_owned(), cx));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    refresh(cx);
}

/// Like an app dragged off the macOS Dock: a tile dragged out of the sidebar and let go there
/// leaves the favorites (its name with it), and nothing else happens to the folder. The toast's
/// Undo puts it back in its slot, name and all.
#[gpui::test]
fn a_home_favorite_dropped_outside_the_sidebar_is_removed_until_undone(cx: &mut TestAppContext) {
    let (_ws, shell, cx) = window_and_shell(cx);
    change(cx, |st| {
        st.favorites = Some(vec![p("a"), p("b"), p("c"), p("d")]);
        st.favorite_names
            .insert(crate::place_names::key(&p("b")), "Bee".to_owned());
    });
    refresh(cx);
    let at = bounds(cx, "pin-row-1");
    pick_up(cx, at);
    drop_outside(cx);
    let settings = current(cx);
    assert_eq!(settings.favorites, Some(vec![p("a"), p("c"), p("d")]));
    assert!(settings.favorite_names.is_empty());
    assert!(
        shell.ops().is_empty(),
        "nothing moved or copied into the list's folder"
    );
    assert!(drawn(cx, "toast-notice-action-0"), "a toast says so");

    let at = bounds(cx, "toast-notice-action-0").center();

    click(cx, at);
    let settings = current(cx);
    assert_eq!(
        settings.favorites,
        Some(vec![p("a"), p("b"), p("c"), p("d")]),
        "back in its slot"
    );
    assert_eq!(settings.favorite_name(&p("b")), Some("Bee"));
    assert!(!drawn(cx, "toast-notice-action-0"));
}

/// The same for an entry of the Favorites list.
#[gpui::test]
fn a_list_entry_dropped_outside_the_sidebar_is_removed_until_undone(cx: &mut TestAppContext) {
    let (_ws, shell, cx) = window_and_shell(cx);
    change(cx, |st| {
        st.favorites = Some(vec![p("a")]);
        st.pinned = vec![p("c"), p("d")];
    });
    refresh(cx);
    let row = bounds(cx, "pin-row-1");
    cx.simulate_mouse_down(row.center(), MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(
        row.center() + point(px(6.), px(4.)),
        Some(MouseButton::Left),
        Modifiers::none(),
    );
    refresh(cx);
    cx.update(|_, cx| assert!(cx.has_active_drag()));
    drop_outside(cx);
    assert_eq!(current(cx).pinned, vec![p("d")]);
    assert!(shell.ops().is_empty(), "nothing moved or copied");
    let at = bounds(cx, "toast-notice-action-0").center();
    click(cx, at);
    assert_eq!(
        current(cx).pinned,
        vec![p("c"), p("d")],
        "back in its place"
    );
}

/// Dragged out and back over the sidebar, a favorite stops showing it would go and stays.
#[gpui::test]
fn a_favorite_dragged_out_and_back_stays(cx: &mut TestAppContext) {
    let (_ws, shell, cx) = window_and_shell(cx);
    change(cx, |st| st.favorites = Some(vec![p("a"), p("b"), p("c")]));
    refresh(cx);
    let first = bounds(cx, "pin-row-0");
    pick_up(cx, first);
    cx.simulate_mouse_move(
        over_the_content(),
        Some(MouseButton::Left),
        Modifiers::none(),
    );
    refresh(cx);
    assert!(drawn(cx, "pin-remove-cue"));
    // Back over its own (empty) slot.
    let back = first.center() + point(px(8.), px(4.));
    cx.simulate_mouse_move(back, Some(MouseButton::Left), Modifiers::none());
    refresh(cx);
    assert!(!drawn(cx, "pin-remove-cue"), "back over the sidebar");
    cx.simulate_mouse_up(back, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    refresh(cx);
    assert_eq!(current(cx).favorites, Some(vec![p("a"), p("b"), p("c")]));
    assert!(!drawn(cx, "toast-notice-action-0"), "nothing was removed");
    assert!(shell.ops().is_empty());
}

/// With the tabs on top, a favorite let go over the tab strip is not dragged off the sidebar: the
/// strip takes no favorite, so it goes back where it was and nothing says it was removed (#548).
/// Let go over the file list, it is still removed.
#[gpui::test]
fn a_favorite_let_go_over_the_tab_strip_goes_back(cx: &mut TestAppContext) {
    let (_ws, shell, cx) = window_and_shell(cx);
    change(cx, |st| {
        st.tab_layout = crate::settings::TabLayout::Horizontal;
        st.favorites = Some(vec![p("a"), p("b"), p("c")]);
    });
    refresh(cx);
    let strip = bounds(cx, "tab-strip");
    let sidebar = bounds(cx, "pin-row-0");
    assert!(
        strip.center().x > sidebar.right(),
        "the strip is outside the sidebar's columns"
    );
    pick_up(cx, sidebar);
    cx.simulate_mouse_move(strip.center(), Some(MouseButton::Left), Modifiers::none());
    refresh(cx);
    assert!(
        !drawn(cx, "pin-remove-cue"),
        "over the strip it doesn't show it would go"
    );
    cx.simulate_mouse_up(strip.center(), MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    refresh(cx);
    cx.update(|_, cx| assert!(!cx.has_active_drag()));
    assert_eq!(current(cx).favorites, Some(vec![p("a"), p("b"), p("c")]));
    assert!(!drawn(cx, "toast-notice-action-0"), "nothing was removed");

    // Over the file list it is removed as before.
    let first = bounds(cx, "pin-row-0");
    pick_up(cx, first);
    drop_outside(cx);
    assert_eq!(current(cx).favorites, Some(vec![p("b"), p("c")]));
    assert!(drawn(cx, "toast-notice-action-0"), "a toast says so");
    assert!(shell.ops().is_empty());
}

/// A favorite let go on a folder of the file list stays (#16): the folder looks like it takes the
/// drop, so removing the favorite there would be a surprise. Nothing goes into the folder either.
#[gpui::test]
fn a_favorite_let_go_on_a_folder_stays(cx: &mut TestAppContext) {
    let (_ws, shell, cx) = window_and_shell(cx);
    change(cx, |st| st.favorites = Some(vec![p("a"), p("b"), p("c")]));
    refresh(cx);
    let folder = bounds(cx, "row-3").center();
    let tile = bounds(cx, "pin-row-1");
    pick_up(cx, tile);
    cx.simulate_mouse_move(folder, Some(MouseButton::Left), Modifiers::none());
    refresh(cx);
    assert!(
        !drawn(cx, "pin-remove-cue"),
        "over a folder it doesn't show it would go"
    );
    cx.simulate_mouse_up(folder, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    refresh(cx);
    cx.update(|_, cx| assert!(!cx.has_active_drag()));
    assert_eq!(current(cx).favorites, Some(vec![p("a"), p("b"), p("c")]));
    assert!(!drawn(cx, "toast-notice-action-0"), "nothing was removed");
    assert!(shell.ops().is_empty(), "nothing moved into the folder");

    // Past the folders, over the list's blank space, it is removed.
    let tile = bounds(cx, "pin-row-1");
    pick_up(cx, tile);
    drop_outside(cx);
    assert_eq!(current(cx).favorites, Some(vec![p("a"), p("c")]));
}

/// A dragged tile is lifted under the pointer, a little bigger, held where it was taken; its slot
/// is left empty and moves with it, the other tiles sliding around it (across rows too). Let go,
/// it keeps that slot and glides in from where its lifted copy was.
#[gpui::test]
fn a_favorite_row_being_renamed_has_no_tooltip(cx: &mut TestAppContext) {
    let (_ws, cx) = window(cx);
    change(cx, |st| st.favorites = Some(vec![p("a"), p("b")]));
    refresh(cx);
    let tile = bounds(cx, "pin-row-0");
    // Over the icon, clear of the name and its box.
    let at = point(tile.center().x, tile.top() + px(6.));
    hover_for_tooltip(cx, at);
    assert!(drawn(cx, "tooltip-card"), "the path, on hover");
    cx.simulate_mouse_move(point(px(900.), px(600.)), None, Modifiers::none());
    refresh(cx);

    rename_from_menu(cx, "pin-row-0");
    assert!(drawn(cx, "place-rename-box"));
    hover_for_tooltip(cx, at);
    assert!(!drawn(cx, "tooltip-card"), "not over the box");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
}

/// A favorite with a name too long for its tile is still a tile (cut off, its tooltip has the
/// path): where a folder goes, the tiles or the list, is the user's. Up to 0.8 it was drawn as a
/// row (#174), which looked like the list but wasn't: dragging it to the tiles did nothing.
#[gpui::test]
fn a_favorite_is_renamed_where_it_shows(cx: &mut TestAppContext) {
    let (ws, cx) = window(cx);
    change(cx, |st| {
        st.favorites = Some(vec![p("a"), p("b")]);
        st.pinned = vec![p("c")];
    });
    refresh(cx);
    // A tile, then a list row.
    for (path, drawn_as) in [(p("a"), "sidebar a"), (p("c"), "sidebar c")] {
        side_menus::right_click(cx, drawn_as);
        let labels = side_menus::labels(cx).expect("its menu opens");
        assert!(
            labels.contains(&t!("menu.rename").into_owned()),
            "{path:?}: {labels:?}"
        );
        assert!(
            labels.contains(&t!("sidebar.remove_favorite").into_owned()),
            "{path:?}: {labels:?}"
        );
    }

    // The box takes the tile's name, which it starts with.
    rename_from_menu(cx, "pin-row-0");
    let input = ws
        .update(cx, |ws, cx| {
            ws.sidebar().read(cx).favorite_rename_box(&p("a"))
        })
        .expect("the box is open");
    assert_eq!(input.read_with(cx, |i, _| i.text().to_owned()), "a");
    assert!(drawn(cx, "place-rename-box"), "in the tile");
    input.update(cx, |input, cx| input.set_text("Alpha", cx));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    refresh(cx);
    let settings = current(cx);
    assert_eq!(
        settings.favorite_names.into_iter().collect::<Vec<_>>(),
        vec![(r"c:\w\a".to_owned(), "Alpha".to_owned())]
    );
    assert!(
        settings.place_names.is_empty(),
        "tab titles and the path bar keep the folder's name"
    );
    assert!(drawn(cx, "sidebar Alpha"));
    assert!(!drawn(cx, "place-rename-box"));

    // The folder's own tab still says `a`.
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    view.update(cx, |v, cx| v.navigate(p("a"), NavKind::New, cx));
    wait_until(cx, &view, "a", loaded(r"C:\w\a"));
    assert_eq!(view.read_with(cx, |v, _| v.tab_title().to_string()), "a");

    // A list entry too.
    rename(&ws, cx, &p("c"), "sidebar c", "Gamma");
    assert!(drawn(cx, "sidebar Gamma"));
    assert!(!drawn(cx, "sidebar c"));

    // Empty brings the folder's name back.
    rename(&ws, cx, &p("a"), "pin-row-0", "");
    assert!(drawn(cx, "sidebar a"));
    assert_eq!(current(cx).favorite_names.len(), 1);

    // Taken off the favorites, it forgets its name.
    change(cx, |st| st.unpin(&p("c"), &[]));
    assert!(current(cx).favorite_names.is_empty());
}

/// Escape leaves a favorite's name as it was.
#[gpui::test]
fn escape_keeps_the_favorites_name(cx: &mut TestAppContext) {
    let (ws, cx) = window(cx);
    change(cx, |st| st.favorites = Some(vec![p("a")]));
    refresh(cx);
    rename_from_menu(cx, "pin-row-0");
    let input = ws
        .update(cx, |ws, cx| {
            ws.sidebar().read(cx).favorite_rename_box(&p("a"))
        })
        .unwrap();
    input.update(cx, |input, cx| input.set_text("Nope", cx));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(current(cx).favorite_names.is_empty());
    assert!(ws.update(cx, |ws, cx| {
        ws.sidebar().read(cx).favorite_rename_box(&p("a")).is_none()
    }));
    refresh(cx);
    assert!(drawn(cx, "sidebar a"));
}

/// #31: taking the Recycle Bin off the sidebar says where it is now.
#[gpui::test]
fn unpinning_the_recycle_bin_says_it_is_on_home(cx: &mut TestAppContext) {
    let (ws, cx) = window(cx);
    assert!(current(cx).recycle_pinned);
    side_menus::right_click(cx, "recycle-drop");
    side_menus::pick(cx, &t!("sidebar.remove_favorite"));
    assert!(!current(cx).recycle_pinned);
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    assert_eq!(
        view.read_with(cx, |v, _| v.notice.text.clone()),
        Some(t!("sidebar.recycle_on_home").into_owned())
    );
}

/// A pinned list entry dragged up over the tiles becomes a tile on the way, its cell left empty
/// under the pointer as a dragged tile's, and let go it stays there.
#[gpui::test]
fn list_rows_swap_past_the_middle_only(cx: &mut TestAppContext) {
    let (ws, cx) = window(cx);
    crate::motion::force_for_test(true);
    change(cx, |st| {
        st.favorites = Some(Vec::new());
        st.pinned = vec![p("b"), p("c"), p("d")];
    });
    refresh(cx);
    let rows: Vec<Bounds<Pixels>> = (0..3)
        .map(|ix| bounds(cx, &format!("pin-row-{ix}")))
        .collect();
    pick_up(cx, rows[0]);
    let at = |cx: &mut VisualTestContext, y: Pixels| {
        cx.simulate_mouse_move(
            point(rows[1].center().x, y),
            Some(MouseButton::Left),
            Modifiers::none(),
        );
        refresh(cx);
        current(cx).pinned
    };
    // Into the next row but short of its middle: nothing moves.
    assert_eq!(at(cx, rows[1].top() + px(3.)), vec![p("b"), p("c"), p("d")]);
    // Past it: they trade places once.
    assert_eq!(
        at(cx, rows[1].center().y + px(3.)),
        vec![p("c"), p("b"), p("d")]
    );
    assert!(
        ws.update(cx, |ws, cx| ws
            .sidebar()
            .read(cx)
            .list_row_slide_from(Some(&p("c"))))
            .is_some()
    );
    crate::motion::force_for_test(false);
    refresh(cx);
    // Wobbling around that line now stays put.
    for y in [
        rows[1].top() + px(2.),
        rows[1].center().y - px(2.),
        rows[1].top() - px(1.),
    ] {
        assert_eq!(at(cx, y), vec![p("c"), p("b"), p("d")], "at {y:?}");
    }
    let end = rows[1].center();
    cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
}

/// The unified sidebar automatically shares space with the tabs. The old
/// draggable divider is gone. Clicking the fold must not save a manual height.
#[gpui::test]
fn a_click_on_the_line_above_the_tabs_changes_nothing(cx: &mut TestAppContext) {
    let (ws, cx) = window(cx);
    change(cx, |st| {
        st.tab_layout = crate::settings::TabLayout::Vertical;
    });
    ws.update_in(cx, |ws, window, cx| {
        for i in 1..=24 {
            ws.open_tab(p(&format!("tab{i}")), i, false, window, cx);
        }
    });
    refresh(cx);
    let fold = bounds(cx, "more-locations-fold");
    assert!(!drawn(cx, "sidebar-split"));
    click(cx, fold.center());
    assert_eq!(current(cx).sidebar_split, 0.);
    assert_eq!(current(cx).tab_layout, crate::settings::TabLayout::Vertical);
}

/// Only an overflowing list uses extra window height. Short lists follow New Tab.
#[gpui::test]
fn vertical_locations_follow_tabs_until_the_sidebar_is_full(cx: &mut TestAppContext) {
    let (ws, cx) = window(cx);
    change(cx, |st| {
        st.tab_layout = crate::settings::TabLayout::Vertical;
    });
    let resize = |cx: &mut VisualTestContext, h| {
        cx.simulate_resize(gpui::size(px(1200.), px(h)));
        refresh(cx);
        let tabs = bounds(cx, "fusion-tab-list");
        let places = bounds(cx, "more-locations");
        assert!(
            tabs.bottom() <= places.top() + px(1.),
            "{tabs:?} {places:?}"
        );
        tabs.size.height
    };
    let initial = resize(cx, 700.);
    let places_height = |cx: &mut VisualTestContext| bounds(cx, "more-locations").size.height;
    let available = places_height(cx);
    assert!(near(resize(cx, 900.), initial));
    assert!(near(places_height(cx), available + px(200.)));
    assert!(!drawn(cx, "more-locations-fold"));
    let gap = |cx: &mut VisualTestContext| {
        bounds(cx, "open-workspaces").top() - bounds(cx, "vertical-new-tab").bottom()
    };
    assert!(near(gap(cx), crate::theme::h_row_side()));
    ws.update_in(cx, |ws, window, cx| {
        for i in 1..=24 {
            ws.open_tab(p(&format!("tab{i}")), i, false, window, cx);
        }
    });
    let crowded = resize(cx, 700.);
    assert!(crowded > initial);
    assert!(places_height(cx) < available);
    assert!(drawn(cx, "more-locations-fold"));
    assert!(resize(cx, 900.) > crowded);
    assert!(near(resize(cx, 700.), crowded));
    ws.update_in(cx, |ws, window, cx| {
        for i in (1..=24).rev() {
            ws.close_tab(i, window, cx);
        }
    });
    assert!(near(resize(cx, 700.), initial));
    assert!(near(places_height(cx), available));
    assert!(near(gap(cx), crate::theme::h_row_side()));
    assert_eq!(current(cx).sidebar_split, 0.);
}

/// Let go over the sidebar where nothing takes it (This PC), a list entry stays where the drag
/// left it and nothing the drag showed stays behind.
#[gpui::test]
fn a_favorite_goes_back_where_its_drag_started(cx: &mut TestAppContext) {
    let (_ws, _shell, cx) = window_and_shell(cx);
    change(cx, |st| {
        st.favorites = Some(vec![p("a"), p("b")]);
        st.pinned = vec![p("c")];
    });
    refresh(cx);
    let tile = bounds(cx, "pin-row-0");
    pick_up(cx, tile);
    let row = bounds(cx, "pin-row-2");
    cx.simulate_mouse_move(
        row.center() + point(px(0.), px(3.)),
        Some(MouseButton::Left),
        Modifiers::none(),
    );
    refresh(cx);
    assert_eq!(
        current(cx).pinned,
        vec![p("a")],
        "moved to the last row during the drag"
    );
    drop_outside(cx);
    assert_eq!(current(cx).favorites, Some(vec![p("b")]));
    assert_eq!(current(cx).pinned, vec![p("c")]);
    let at = bounds(cx, "toast-notice-action-0").center();
    click(cx, at);
    assert_eq!(
        current(cx).favorites,
        Some(vec![p("a"), p("b")]),
        "back on the tiles"
    );
    assert_eq!(current(cx).pinned, vec![p("c")]);

    // Over the list, then let go below it (This PC): back on the tiles.
    refresh(cx);
    let tile = bounds(cx, "pin-row-0");
    pick_up(cx, tile);
    let row = bounds(cx, "pin-row-2");
    cx.simulate_mouse_move(
        row.center() + point(px(0.), px(3.)),
        Some(MouseButton::Left),
        Modifiers::none(),
    );
    refresh(cx);
    let below = row.center() + point(px(0.), px(240.));
    cx.simulate_mouse_move(below, Some(MouseButton::Left), Modifiers::none());
    refresh(cx);
    cx.simulate_mouse_up(below, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    refresh(cx);
    assert_eq!(current(cx).favorites, Some(vec![p("a"), p("b")]));
    assert_eq!(current(cx).pinned, vec![p("c")]);
}

/// Esc during a favorite drag (no drop at all): the favorites go back the way they were,
/// including where the drag moved them on the way.
#[gpui::test]
fn esc_puts_dragged_favorites_back(cx: &mut TestAppContext) {
    let (_ws, _shell, cx) = window_and_shell(cx);
    change(cx, |st| {
        st.favorites = Some(vec![p("a"), p("b")]);
        st.pinned = vec![p("c")];
    });
    refresh(cx);
    let tile = bounds(cx, "pin-row-0");
    pick_up(cx, tile);
    let row = bounds(cx, "pin-row-2");
    cx.simulate_mouse_move(
        row.center() + point(px(0.), px(3.)),
        Some(MouseButton::Left),
        Modifiers::none(),
    );
    refresh(cx);
    assert_eq!(current(cx).pinned, vec![p("a")], "moved on the way");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    refresh(cx);
    assert_eq!(current(cx).favorites, Some(vec![p("a"), p("b")]));
    assert_eq!(current(cx).pinned, vec![p("c")]);
    cx.simulate_mouse_up(row.center(), MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(
        current(cx).favorites,
        Some(vec![p("a"), p("b")]),
        "nothing on release"
    );
    assert_eq!(current(cx).pinned, vec![p("c")]);
}

/// A folder's menu as drawn, from translation keys: `key` for a row, `key|shortcut` for a row
/// with its key on the right (`shortcut` a translation key too), `-` for a line between groups.
fn drawn_rows(keys: &[&str]) -> Vec<String> {
    keys.iter()
        .map(|k| match k.split_once('|') {
            _ if *k == "-" => "-".to_owned(),
            Some((label, key)) => format!("{} [{}]", t!(label), t!(key)),
            None => t!(*k).into_owned(),
        })
        .collect()
}

/// The folder actions after the favorites' rows, the same for every folder on this PC.
const FOLDER_TAIL: [&str; 6] = [
    "-",
    "menu.open_terminal",
    "menu.open_in_explorer",
    "menu.copy",
    "menu.copy_path",
    "menu.properties",
];

/// Shared favorites and sidebar-only favorites show the corresponding visibility actions.
#[gpui::test]
fn folder_menus_match_wherever_the_folder_is(cx: &mut TestAppContext) {
    let (_ws, cx) = window(cx);
    change(cx, |st| {
        st.favorites = Some(vec![p("a"), p("b")]);
        st.pinned = vec![p("c"), PathBuf::from(r"C:\w")];
    });
    refresh(cx);
    // The menu a right click on what is drawn as `selector` opens, as drawn.
    let menu = |cx: &mut VisualTestContext, selector: &str| {
        side_menus::right_click(cx, selector);
        // A menu still open from before may take the press to close.
        if side_menus::labels(cx).is_none() {
            side_menus::right_click(cx, selector);
        }
        side_menus::drawn(cx).expect("a menu opens")
    };
    let open = [
        "sidebar.open_in_new_tab|menu.ctrl_click",
        "menu.open_in_split",
        "menu.open_new_window",
        "-",
    ];
    let with = |rows: &[&str]| {
        let all: Vec<&str> = open
            .iter()
            .chain(rows)
            .chain(FOLDER_TAIL.iter())
            .copied()
            .collect();
        drawn_rows(&all)
    };
    let tile = with(&[
        "sidebar.remove_favorite",
        "sidebar.show_favorite_only_here",
        "menu.rename",
    ]);
    assert_eq!(menu(cx, "pin-row-0"), tile, "a tile");
    assert_eq!(
        menu(cx, "sidebar c"),
        with(&[
            "sidebar.remove_favorite",
            "sidebar.show_favorite_on_home",
            "menu.rename",
        ]),
        "a list row"
    );
    open_home(cx, false);
    refresh(cx);
    assert_eq!(
        menu(cx, "home-favorite a"),
        with(&[
            "sidebar.remove_favorite",
            "sidebar.show_favorite_only_here",
            "menu.rename",
        ]),
        "a card on Home, which has no list below"
    );

    // A right click on the tile opens that menu (built then, not when the tile is drawn).
    // The last menu closes first, as a click elsewhere closes it.
    click(cx, over_the_content());
    assert_eq!(side_menus::labels(cx), None);
    let at = bounds(cx, "pin-row-0").center();
    cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(side_menus::drawn(cx), Some(tile));
}

/// A favorite whose folder is gone still has "Remove from favorites" in its menu, wherever it is
/// shown: a tile, a list row, a card on Home and a button of the collapsed sidebar, whether or not
/// the pane has tried to open it.
#[gpui::test]
#[cfg_attr(not(windows), ignore = "written with Windows paths")]
fn a_favorite_with_its_folder_gone_can_be_removed_everywhere(cx: &mut TestAppContext) {
    let (ws, cx) = window(cx);
    // Neither folder is in the fake file system.
    change(cx, |st| {
        st.favorites = Some(vec![p("gone1")]);
        st.pinned = vec![p("gone2")];
    });
    refresh(cx);
    let remove = t!("sidebar.remove_favorite").into_owned();
    let has_remove = |cx: &mut VisualTestContext, selector: &str| {
        // The last menu closes first, as a click elsewhere closes it.
        click(cx, over_the_content());
        side_menus::right_click(cx, selector);
        if side_menus::labels(cx).is_none() {
            side_menus::right_click(cx, selector);
        }
        let labels = side_menus::labels(cx).unwrap_or_else(|| panic!("{selector}: no menu"));
        labels.contains(&remove)
    };
    assert!(has_remove(cx, "pin-row-0"), "a tile");
    assert!(has_remove(cx, "sidebar gone2"), "a list row");

    // The pane failed to open the folder (its error page is up): the same.
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    view.update(cx, |v, cx| {
        // Iris keeps the previous pane on a failed navigation. Model a restored
        // tab whose start folder is missing, the case that has an error page.
        v.failed = Some(crate::explorer::FailedNav {
            path: p("gone1"),
            reason: "not found".into(),
        });
        cx.notify();
    });
    refresh(cx);
    assert!(has_remove(cx, "pin-row-0"), "a tile, after it failed");
    assert!(
        has_remove(cx, "sidebar gone2"),
        "a list row, after it failed"
    );

    open_home(cx, false);
    refresh(cx);
    assert!(has_remove(cx, "home-favorite gone1"), "a card on Home");

    change(cx, |st| st.sidebar_collapsed = true);
    refresh(cx);
    assert!(
        has_remove(cx, "rail gone1"),
        "a button of the collapsed sidebar"
    );
    assert!(has_remove(cx, "rail gone2"), "a list button of it");
}

/// The tab menu shows its keys on the right, as the file list's menu does, instead of in the
/// label: Ctrl+W on the active tab only, where it works.
#[gpui::test]
fn the_tab_menu_shows_its_keys_on_the_right(cx: &mut TestAppContext) {
    let (ws, cx) = window(cx);
    // Home in a tab of its own, the active one.
    open_home(cx, true);
    cx.run_until_parked();
    assert_eq!(ws.update(cx, |ws, _| ws.active), 1);
    let close = t!("sidebar.close_tab").into_owned();
    let active = side_menus::tab_menu_drawn(cx, 1);
    assert!(active.contains(&format!("{close} [Ctrl+W]")), "{active:?}");
    let other = side_menus::tab_menu_drawn(cx, 0);
    assert!(other.contains(&close), "{other:?}");
    assert!(!other.iter().any(|row| row.contains("(Ctrl")), "{other:?}");
}

/// The dragged height is an upper limit (#453): when the places get shorter than it (Favorites
/// collapsed), the line moves up under them; expanded again, it goes back down to the dragged
/// height. The saved height stays what the drag set.
#[gpui::test]
fn the_dragged_places_height_is_only_an_upper_limit(cx: &mut TestAppContext) {
    let (_ws, cx) = window(cx);
    change(cx, |st| {
        st.tab_layout = crate::settings::TabLayout::Vertical;
        st.sidebar_split = 450.;
        st.favorites = Some(vec![p("a"), p("b"), p("c"), p("d")]);
    });
    refresh(cx);
    let height = bounds(cx, "fusion-tab-list").size.height;
    change(cx, |st| {
        st.collapsed_sections
            .push(crate::settings::SidebarSection::Favorites);
    });
    refresh(cx);
    assert!(bounds(cx, "fusion-tab-list").size.height >= height);
    assert_eq!(current(cx).sidebar_split, 450.);
    change(cx, |st| st.collapsed_sections.clear());
    refresh(cx);
    assert!(near(bounds(cx, "fusion-tab-list").size.height, height));
    assert_eq!(current(cx).sidebar_split, 450.);
}

/// #761: a favorite's custom icon is asked for at the window's scale whatever page is shown. The
/// active view only learns the scale while it draws a list, so on a page of a view that never
/// drew one (Home or Settings in a new tab) it was 1 and the icon came small and stretched.
#[gpui::test]
fn favorite_icons_are_asked_for_at_the_window_scale_on_a_page(cx: &mut TestAppContext) {
    let (ws, cx) = window(cx);
    let scale = cx.update(|window, _| window.scale_factor());
    assert!(scale > 1., "the test window is scaled");
    let size = px(32.);
    let wanted = crate::media::icon_source_px(32., scale);
    assert!(wanted > crate::media::icon_source_px(32., 1.));
    let asked = |cx: &mut VisualTestContext| {
        ws.update(cx, |ws, cx| ws.sidebar().read(cx).favorite_icon_px(size))
    };
    assert_eq!(asked(cx), wanted, "on a folder");
    for selector in ["open-home", "open-settings"] {
        // Ctrl+middle click: the page opens in a new tab, which is shown.
        cx.run_until_parked();
        let at = bounds(cx, selector).center();
        cx.simulate_mouse_down(at, MouseButton::Middle, Modifiers::control());
        cx.simulate_mouse_up(at, MouseButton::Middle, Modifiers::control());
        cx.run_until_parked();
        assert_eq!(asked(cx), wanted, "on the page of {selector}");
    }
}

/// #807: a space typed in a favorite's rename box is part of the name; it doesn't open the row,
/// as Space does in the sidebar otherwise.
#[gpui::test]
fn a_favorite_name_can_have_a_space(cx: &mut TestAppContext) {
    let (ws, cx) = window(cx);
    change(cx, |st| {
        st.favorites = Some(vec![p("a"), p("b")]);
        st.pinned = vec![p("c")];
    });
    refresh(cx);
    for (path, drawn_as) in [(p("a"), "sidebar a"), (p("c"), "sidebar c")] {
        rename_from_menu(cx, drawn_as);
        ws.update(cx, |ws, cx| {
            ws.sidebar().read(cx).favorite_rename_box(&path)
        })
        .expect("the box is open");
        cx.simulate_keystrokes("ctrl-a x space y enter");
        cx.run_until_parked();
        refresh(cx);
        let names = current(cx).favorite_names;
        assert_eq!(
            names
                .get(&crate::place_names::key(&path))
                .map(String::as_str),
            Some("x y"),
            "{path:?}: {names:?}"
        );
    }
}
