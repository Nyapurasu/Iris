//! GPUI tests for tabs and dual pane: tab cycling, pinned tabs, saved workspaces, synchronized
//! browsing and folder compare (`workspace.rs`, `workspace/saved.rs`, `explorer/compare.rs`).

use iris_core::compare::Mark;
use std::sync::Arc;

use super::*;
use crate::saved_workspaces::WorkspaceStore;
use crate::workspace::{CompareFolders, OpenWorkspaces, SelectDifferences, ToggleSyncBrowsing};

fn active(ws: &Entity<Workspace>, cx: &mut VisualTestContext) -> usize {
    ws.update(cx, |ws, _| ws.active)
}

fn sorted(mut names: Vec<String>) -> Vec<String> {
    names.sort();
    names
}

fn p(path: &str) -> PathBuf {
    PathBuf::from(path)
}

/// Opens tabs on `paths` after the first one and waits for each to list.
fn open_tabs(ws: &Entity<Workspace>, cx: &mut VisualTestContext, paths: &[&str]) {
    for path in paths {
        ws.update_in(cx, |ws, window, cx| {
            let at = ws.tab_views().count();
            ws.open_tab(p(path), at, true, window, cx);
        });
        let view = ws.update(cx, |ws, _| ws.active_view().clone());
        wait_until(cx, &view, path, loaded(path));
    }
}

/// Splits the active tab and sends the right pane to `right`; returns both panes.
pub(super) fn split_to(
    ws: &Entity<Workspace>,
    cx: &mut VisualTestContext,
    right: &str,
) -> (Entity<Explorer>, Entity<Explorer>) {
    let left = ws.update(cx, |ws, _| ws.active_view().clone());
    left.update(cx, |_, cx| cx.emit(ExplorerEvent::ToggleSplit));
    cx.run_until_parked();
    let right_view = ws.update(cx, |ws, _| ws.pane_views()[1].clone());
    // The new side opens where the left one is: let it get there first. On a busy machine its
    // listing thread was still running when the navigation below replaced it, so that folder
    // never made it into the right side's history.
    wait_until(cx, &right_view, "the new side's first folder", |v| {
        v.model.as_ref().is_some_and(|m| m.complete)
    });
    right_view.update(cx, |e, cx| e.navigate(p(right), NavKind::New, cx));
    wait_until(cx, &right_view, right, loaded(right));
    cx.run_until_parked();
    (left, right_view)
}

#[gpui::test]
fn ctrl_tab_and_ctrl_shift_tab_cycle_in_tab_order_and_wrap(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    for dir in [r"C:\a", r"C:\b", r"C:\c"] {
        fs.insert_many(dir, 1);
    }
    let (ws, cx) = setup_workspace(cx, fs, r"C:\a");
    change(cx, |st| {
        st.tab_layout = crate::settings::TabLayout::Vertical;
    });
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "load", loaded(r"C:\a"));
    open_tabs(&ws, cx, &[r"C:\b", r"C:\c"]);
    cx.simulate_keystrokes("ctrl-1");
    cx.run_until_parked();
    assert_eq!(active(&ws, cx), 0);

    // Back from the first tab wraps to the last, like a browser.
    cx.simulate_keystrokes("ctrl-shift-tab");
    cx.run_until_parked();
    assert_eq!(active(&ws, cx), 2);
    cx.simulate_keystrokes("ctrl-shift-tab");
    cx.run_until_parked();
    assert_eq!(active(&ws, cx), 1);
    cx.simulate_keystrokes("ctrl-tab");
    cx.run_until_parked();
    assert_eq!(active(&ws, cx), 2);
    cx.simulate_keystrokes("ctrl-tab");
    cx.run_until_parked();
    assert_eq!(
        active(&ws, cx),
        0,
        "forward from the last wraps to the first"
    );
    cx.simulate_keystrokes("ctrl-pageup");
    cx.run_until_parked();
    assert_eq!(active(&ws, cx), 2);
    cx.simulate_keystrokes("ctrl-pagedown");
    cx.run_until_parked();
    assert_eq!(active(&ws, cx), 0);

    // Order is the tab list's, also after a reorder.
    drag_tab_up(cx, 2, 0);
    ws.update(cx, |ws, cx| {
        assert_eq!(ws.active, 1, "the active tab moved one down");
        assert_eq!(tab_paths(ws, cx)[0], Some(p(r"C:\c")));
    });
    cx.simulate_keystrokes("ctrl-shift-tab");
    cx.run_until_parked();
    ws.update(cx, |ws, cx| {
        assert_eq!(tab_paths(ws, cx)[ws.active], Some(p(r"C:\c")));
    });
}

#[gpui::test]
fn pinned_tabs_stay_first_and_survive_bulk_closes(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    for dir in [r"C:\a", r"C:\b", r"C:\c", r"C:\d"] {
        fs.insert_many(dir, 1);
    }
    let (ws, cx) = setup_workspace(cx, fs, r"C:\a");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "load", loaded(r"C:\a"));
    open_tabs(&ws, cx, &[r"C:\b", r"C:\c"]);

    // Pinning c moves it to the top.
    ws.update(cx, |ws, cx| ws.toggle_pin(2, cx));
    cx.run_until_parked();
    ws.update(cx, |ws, cx| {
        assert_eq!(pinned_tabs(ws, cx), [true, false, false]);
        assert_eq!(
            tab_paths(ws, cx),
            [Some(p(r"C:\c")), Some(p(r"C:\a")), Some(p(r"C:\b"))]
        );
        assert_eq!(ws.active, 0, "the active tab is still c");
    });

    // A new tab asked for at the very top goes below the pinned one; drags can't cross either.
    ws.update_in(cx, |ws, window, cx| {
        ws.open_tab(p(r"C:\d"), 0, false, window, cx);
    });
    cx.run_until_parked();
    ws.update(cx, |ws, cx| {
        assert_eq!(tab_paths(ws, cx)[1], Some(p(r"C:\d")));
    });
    drag_tab_up(cx, 3, 0);
    ws.update(cx, |ws, cx| {
        assert_eq!(
            tab_paths(ws, cx)[1],
            Some(p(r"C:\b")),
            "stops below the pin"
        );
    });
    // A pinned tab dragged below the group is unpinned there instead of staying on top
    // (`dragging_a_tab_onto_the_pin_zone_pins_it`), so no drag can move it down while pinned.

    // Close other tabs keeps the pinned tab too; close all keeps only the pinned tab.
    ws.update_in(cx, |ws, window, cx| ws.close_other_tabs(2, window, cx));
    cx.run_until_parked();
    ws.update(cx, |ws, cx| {
        assert_eq!(tab_paths(ws, cx), [Some(p(r"C:\c")), Some(p(r"C:\d"))]);
    });
    ws.update_in(cx, Workspace::close_all_tabs);
    cx.run_until_parked();
    ws.update(cx, |ws, cx| {
        assert_eq!(tab_paths(ws, cx), [Some(p(r"C:\c"))]);
        assert!(ws.session_snapshot(cx).tabs[0].pinned);
    });

    // Reopening a closed pinned tab brings it back pinned.
    ws.update_in(cx, |ws, window, cx| {
        ws.open_tab(p(r"C:\a"), 1, true, window, cx);
        ws.toggle_pin(1, cx);
        ws.close_tab(1, window, cx);
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("ctrl-shift-t");
    cx.run_until_parked();
    ws.update(cx, |ws, cx| {
        assert_eq!(pinned_tabs(ws, cx), [true, true]);
        assert_eq!(tab_paths(ws, cx)[1], Some(p(r"C:\a")));
        // Unpinning moves it just below the pinned group.
        ws.toggle_pin(0, cx);
        assert_eq!(pinned_tabs(ws, cx), [true, false]);
        assert_eq!(tab_paths(ws, cx)[1], Some(p(r"C:\c")));
    });
}

/// Presses on tab `ix` and moves a little so the tab drag starts; returns where it was pressed.
fn start_tab_drag(cx: &mut VisualTestContext, ix: usize) -> gpui::Point<gpui::Pixels> {
    use gpui::{Modifiers, MouseButton, point, px};
    let start = cx
        .debug_bounds(format!("tab-{ix}").leak())
        .expect("the tab should be drawn")
        .center();
    cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(
        start + point(px(12.), px(1.)),
        Some(MouseButton::Left),
        Modifiers::none(),
    );
    cx.run_until_parked();
    start
}

/// Moves the dragged tab to `to` and releases it there.
fn drop_tab_at(cx: &mut VisualTestContext, to: gpui::Point<gpui::Pixels>) {
    use gpui::{Modifiers, MouseButton};
    cx.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::none());
    cx.run_until_parked();
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
}

/// Drags tab `from` up over the top edge of tab `onto` (past its midline, so it takes that
/// place) and lets go there: the only way to reorder tabs, there is no key or menu for it.
fn drag_tab_up(cx: &mut VisualTestContext, from: usize, onto: usize) {
    start_tab_drag(cx, from);
    let target = cx
        .debug_bounds(format!("tab-{onto}").leak())
        .expect("the tab should be drawn");
    drop_tab_at(
        cx,
        gpui::point(target.center().x, target.top() + gpui::px(4.)),
    );
}

#[gpui::test]
fn dragging_a_tab_onto_the_pin_zone_pins_it(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    for dir in [r"C:\a", r"C:\b", r"C:\c"] {
        fs.insert_many(dir, 1);
    }
    let (ws, cx) = setup_workspace(cx, fs, r"C:\a");
    // This test targets the pin zone in the vertical sidebar's caption.
    cx.update(|_, cx| {
        crate::settings::SettingsStore::global(cx).update(cx, |s, cx| {
            s.update(
                |st| st.tab_layout = crate::settings::TabLayout::Vertical,
                cx,
            );
        });
    });
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "load", loaded(r"C:\a"));
    open_tabs(&ws, cx, &[r"C:\b", r"C:\c"]);
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("tab-pin-drop").is_none(),
        "no pin zone without a drag"
    );

    // The pin target appears inside the sidebar caption, without moving the list.
    let header = cx.debug_bounds("title-row").expect("window caption");
    assert!(cx.debug_bounds("tabs-header").is_none());
    let tab_a = cx.debug_bounds("tab-0").expect("tab a");
    start_tab_drag(cx, 2);
    let zone = cx
        .debug_bounds("tab-pin-drop")
        .expect("dragging an unpinned tab should show the pin zone");
    assert!(
        zone.top() >= header.top() - gpui::px(0.5)
            && zone.bottom() <= header.bottom() + gpui::px(0.5),
        "the zone fits in the caption: {zone:?} in {header:?}"
    );
    assert_eq!(cx.debug_bounds("tab-0"), Some(tab_a), "the tabs don't move");
    drop_tab_at(cx, zone.center());
    ws.update(cx, |ws, cx| {
        assert_eq!(pinned_tabs(ws, cx), [true, false, false]);
        assert_eq!(tab_paths(ws, cx)[0], Some(p(r"C:\c")));
    });
    assert!(
        cx.debug_bounds("tab-pin-drop").is_none(),
        "the zone goes away after the drop"
    );

    // A pinned tab gets no pin zone; dragged onto the tab below the pinned group, it is unpinned
    // there.
    start_tab_drag(cx, 0);
    assert!(
        cx.debug_bounds("tab-pin-drop").is_none(),
        "a pinned tab can't be pinned again"
    );
    let below = cx.debug_bounds("tab-1").expect("tab a should be drawn");
    let lower_half = gpui::point(below.center().x, below.bottom() - gpui::px(4.));
    drop_tab_at(cx, lower_half);
    ws.update(cx, |ws, cx| {
        assert_eq!(pinned_tabs(ws, cx), [false, false, false]);
        assert_eq!(
            tab_paths(ws, cx),
            [Some(p(r"C:\a")), Some(p(r"C:\c")), Some(p(r"C:\b"))]
        );
    });
}

/// New Tab belongs to the scrolling tab list, with Workspaces fixed at the bottom.
#[gpui::test]
fn new_tab_follows_the_last_vertical_tab(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton};
    let fs = FakeFs::new();
    fs.insert_many(r"C:\a", 1);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\a");
    change(cx, |st| {
        st.tab_layout = crate::settings::TabLayout::Vertical;
    });
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "load", loaded(r"C:\a"));
    cx.run_until_parked();
    assert!(cx.debug_bounds("tabs-header").is_none());
    let plus = cx
        .debug_bounds("vertical-new-tab")
        .expect("the New tab button");
    let tab = cx.debug_bounds("tab-0").expect("the first tab");
    let paper = cx.debug_bounds("paper").expect("the file card");
    assert!(
        cx.debug_bounds("vertical-tab-active-bar").is_none(),
        "active vertical tab should not show a left accent line"
    );
    assert_eq!(tab.top(), paper.top());
    assert!(plus.top() >= tab.bottom() && plus.top() - tab.bottom() <= crate::theme::s_12());
    assert!(
        (plus.size.width - tab.size.width).abs() <= gpui::px(1.),
        "Chrome-style vertical New tab button matches tab width: {plus:?} vs {tab:?}"
    );
    assert!(
        (plus.center().x - tab.center().x).abs() <= gpui::px(1.),
        "New tab button is horizontally centered: plus={plus:?}, tab={tab:?}"
    );
    let workspace = cx
        .debug_bounds("open-workspaces")
        .expect("the Workspaces button");
    let capsules = cx
        .debug_bounds("fused-capsules")
        .expect("the disk capsules row");
    let more_locations = cx
        .debug_bounds("more-locations")
        .expect("the More locations button");
    let settings = cx
        .debug_bounds("open-settings")
        .expect("the Settings button");
    assert!(
        (settings.left() - more_locations.left()).abs() <= gpui::px(1.),
        "Settings aligns with More locations: settings={settings:?}, more={more_locations:?}"
    );
    assert_eq!(workspace.top() - plus.bottom(), crate::theme::h_row_side());
    assert!(
        workspace.bottom() <= capsules.top() + gpui::px(0.5),
        "Workspaces sits above the disk capsules: {workspace:?} vs {capsules:?}"
    );
    assert!(
        (workspace.left() - capsules.left()).abs() <= gpui::px(1.),
        "Workspaces is left-aligned with the disk capsules: {workspace:?} vs {capsules:?}"
    );
    assert!(
        workspace.bottom() < settings.top(),
        "Workspaces sits above Settings rather than at the bottom-left corner"
    );
    assert!(ws.update(cx, |ws, _| ws.palette.open.is_none()));
    cx.simulate_mouse_down(plus.center(), MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(plus.center(), MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert!(
        ws.update(cx, |ws, _| ws.palette.open.is_some()),
        "the + opens the go-to box"
    );
}

#[gpui::test]
fn horizontal_tabs_pin_by_drag_too(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    for dir in [r"C:\a", r"C:\b"] {
        fs.insert_many(dir, 1);
    }
    let (ws, cx) = setup_workspace(cx, fs, r"C:\a");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "load", loaded(r"C:\a"));
    open_tabs(&ws, cx, &[r"C:\b"]);
    cx.update(|_, cx| {
        crate::settings::SettingsStore::global(cx).update(cx, |s, cx| {
            s.update(
                |st| st.tab_layout = crate::settings::TabLayout::Horizontal,
                cx,
            );
        });
    });
    cx.run_until_parked();

    start_tab_drag(cx, 1);
    let zone = cx
        .debug_bounds("tab-pin-drop")
        .expect("the pin zone shows under the tab strip");
    drop_tab_at(cx, zone.center());
    ws.update(cx, |ws, cx| {
        assert_eq!(pinned_tabs(ws, cx), [true, false]);
        assert_eq!(tab_paths(ws, cx)[0], Some(p(r"C:\b")));
    });
}

/// Whether each tab browses in sync with its other side, as the session saves them.
fn synced_tabs(ws: &Workspace, cx: &App) -> Vec<bool> {
    ws.session_snapshot(cx)
        .tabs
        .iter()
        .map(|t| t.synced)
        .collect()
}

/// Whether the Workspaces panel is open, as a screen reader finds it.
fn workspaces_panel_shown(cx: &mut VisualTestContext) -> bool {
    screen::connect(cx);
    let title = t!("workspaces.title");
    screen::Screen::read(cx)
        .with_role("Dialog")
        .any(|n| n.label() == title)
}

/// The problem the Workspaces panel reads out about the name typed, if any.
fn workspaces_error(cx: &mut VisualTestContext) -> Option<String> {
    screen::connect(cx);
    screen::Screen::read(cx)
        .with_role("Alert")
        .map(|n| n.label().to_owned())
        .next()
}

/// Types `name` over what the focused name box of the Workspaces panel holds (the suggested
/// name, or a row's name being renamed) and presses Enter.
fn save_workspace_as(cx: &mut VisualTestContext, name: &str) {
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input(name);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
}

/// Clicks a saved workspace's row action (`ws-rename-0`, `ws-delete-1`), which shows
/// only while the pointer is over its row: the pointer goes there first.
fn click_row_button(cx: &mut VisualTestContext, selector: &'static str) {
    use gpui::Modifiers;
    cx.run_until_parked();
    let row: &'static str = format!("ws-row-{}", selector.rsplit('-').next().unwrap()).leak();
    let over = cx
        .debug_bounds(row)
        .unwrap_or_else(|| panic!("{row} should be laid out"))
        .center();
    cx.simulate_mouse_move(over, None, Modifiers::none());
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let at = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} should be laid out"))
        .center();
    cx.simulate_mouse_move(at, None, Modifiers::none());
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.simulate_click(at, Modifiers::none());
    cx.run_until_parked();
}

/// The saved workspace the window shows, as a screen reader hears it with the tabs ("Tabs,
/// Work"); `None` when it shows none.
fn shown_workspace(cx: &mut VisualTestContext) -> Option<String> {
    screen::connect(cx);
    let tabs = t!("sidebar.tabs");
    let screen = screen::Screen::read(cx);
    let list = screen
        .with_role("TabList")
        .find(|l| l.label().starts_with(&*tabs))?;
    list.label()
        .strip_prefix(&*tabs)?
        .strip_prefix(", ")
        .map(str::to_owned)
}

#[gpui::test]
fn saved_workspaces_save_open_and_show_in_ctrl_t(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\t", vec![dir("one"), dir("two")]);
    fs.insert_many(r"C:\t\one", 1);
    fs.insert_many(r"C:\t\two", 2);
    fs.insert_many(r"C:\x", 1);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\t");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "load", loaded(r"C:\t"));
    open_tabs(&ws, cx, &[r"C:\t\one"]);
    split_to(&ws, cx, r"C:\t\two");
    ws.update(cx, |ws, cx| ws.toggle_pin(0, cx));

    // Save through the panel.
    cx.dispatch_action(OpenWorkspaces);
    cx.run_until_parked();
    assert!(workspaces_panel_shown(cx), "panel open");
    save_workspace_as(cx, "  ");
    assert_eq!(
        workspaces_error(cx),
        Some(t!("workspaces.name_empty").into_owned())
    );
    save_workspace_as(cx, "Work");
    assert!(!workspaces_panel_shown(cx), "saving closes the panel");
    let saved = cx.update(|_, cx| {
        WorkspaceStore::global(cx)
            .read(cx)
            .workspaces()
            .get("work")
            .cloned()
    });
    let saved = saved.expect("saved");
    assert_eq!(saved.tabs.len(), 2);
    assert!(saved.tabs[0].pinned);
    assert_eq!(saved.tabs[1].panes, [p(r"C:\t\one"), p(r"C:\t\two")]);

    // Somewhere else entirely, then open it again: the pinned tab isn't doubled.
    ws.update_in(cx, |ws, window, cx| {
        ws.open_tab(p(r"C:\x"), 2, true, window, cx);
        ws.close_tab(1, window, cx);
    });
    cx.run_until_parked();
    ws.update_in(cx, |ws, window, cx| {
        ws.open_saved_workspace("Work", window, cx);
    });
    cx.run_until_parked();
    ws.update(cx, |ws, cx| {
        assert_eq!(
            all_pane_paths(ws, cx),
            [
                vec![p(r"C:\t")],
                vec![p(r"C:\x")],
                vec![p(r"C:\t\one"), p(r"C:\t\two")]
            ]
        );
        assert_eq!(pinned_tabs(ws, cx), [true, false, false]);
        assert_eq!(ws.active, 2);
    });
    cx.simulate_keystrokes("ctrl-w");
    settle(cx);
    assert_eq!(shown_workspace(cx), None);
    cx.simulate_keystrokes("ctrl-shift-t");
    settle(cx);
    assert_eq!(shown_workspace(cx).as_deref(), Some("Work"));
    ws.update(cx, |ws, cx| {
        assert_eq!(all_pane_paths(ws, cx)[1], [p(r"C:\x")]);
        assert_eq!(ws.pane_views().len(), 2);
    });

    // Ctrl+T lists it by name.
    cx.simulate_keystrokes("ctrl-t");
    cx.run_until_parked();
    let palette = ws.update(cx, |ws, _| ws.palette.open.as_ref().map(|(p, _)| p.clone()));
    let palette = palette.expect("palette open");
    cx.simulate_input("Work");
    cx.run_until_parked();
    let labels = palette.update(cx, |p, _| p.row_labels());
    assert_eq!(
        labels.first().map(String::as_str),
        Some("Work"),
        "{labels:?}"
    );
}

fn choose_saved(cx: &mut VisualTestContext, row: &'static str) {
    cx.dispatch_action(OpenWorkspaces);
    settle(cx);
    click_group(cx, row);
}

#[gpui::test]
fn the_tabs_show_the_workspace_name(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_many(r"C:\w", 1);
    fs.insert_many(r"C:\x", 1);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\w");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "load", loaded(r"C:\w"));
    let shown = shown_workspace;
    assert_eq!(shown(cx), None);
    assert!(cx.debug_bounds("tabs-workspace").is_none());

    cx.dispatch_action(OpenWorkspaces);
    cx.run_until_parked();
    assert!(workspaces_panel_shown(cx), "panel open");
    save_workspace_as(cx, "Work");
    assert_eq!(shown(cx), None);
    assert!(cx.debug_bounds("tab-1").is_none());
    assert!(cx.debug_bounds("workspace-pills").is_none());
    choose_saved(cx, "ws-row-0");
    assert_eq!(shown(cx).as_deref(), Some("Work"));
    assert!(cx.debug_bounds("tab-1").is_some());
    assert!(cx.debug_bounds("tabs-workspace").is_none());

    // Renamed in the panel: the name follows.
    cx.dispatch_action(OpenWorkspaces);
    cx.run_until_parked();
    assert!(workspaces_panel_shown(cx), "panel open");
    click_row_button(cx, "ws-rename-0");
    save_workspace_as(cx, "Office");
    assert_eq!(shown(cx).as_deref(), Some("Office"));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();

    ws.update_in(cx, |ws, window, cx| {
        ws.open_tab(p(r"C:\x"), 1, true, window, cx);
        ws.open_saved_workspace("office", window, cx);
        assert_eq!(ws.active, 2);
        assert_eq!(ws.tab_views().count(), 3);
        ws.close_tab(2, window, cx);
    });
    settle(cx);
    assert_eq!(shown(cx), None);
    choose_saved(cx, "ws-row-0");
    assert_eq!(shown(cx).as_deref(), Some("Office"));
    assert_eq!(
        first,
        ws.update(cx, |ws, _| ws.tab_views().next().unwrap().clone())
    );
    assert!(cx.debug_bounds("tabs-workspace").is_none());
}
#[gpui::test]
fn workspace_label_and_preview_follow_changes_without_jumping(cx: &mut TestAppContext) {
    use gpui::Modifiers;
    let fs = FakeFs::new();
    fs.insert_many(r"C:\w", 1);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\w");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "load", loaded(r"C:\w"));
    change(cx, |st| {
        st.tab_layout = crate::settings::TabLayout::Horizontal;
    });
    settle(cx);
    crate::motion::force_for_test(true);
    let tick = |cx: &mut VisualTestContext, ms| {
        cx.executor().advance_clock(Duration::from_millis(ms));
        settle(cx);
    };
    let button = |cx: &mut VisualTestContext| cx.debug_bounds("open-workspaces").unwrap();
    let small = button(cx).size.width;
    cx.dispatch_action(OpenWorkspaces);
    settle(cx);
    save_workspace_as(cx, "Workspace One");
    settle(cx);
    tick(cx, 50);
    let partial = button(cx).size.width;
    tick(cx, 220);
    let full = button(cx).size.width;
    assert_eq!([partial, full], [small, small]);
    cx.update(|_, cx| {
        WorkspaceStore::global(cx).update(cx, |s, cx| s.update(|w| w.take("Workspace One"), cx));
    });
    settle(cx);
    tick(cx, 50);
    let shrinking = button(cx).size.width;
    assert_eq!(shrinking, small);
    assert!(cx.debug_bounds("tabs-workspace").is_none());
    tick(cx, 220);
    assert_eq!(button(cx).size.width, small);
    assert!(cx.debug_bounds("tabs-workspace").is_none());
    for name in ["One", "Two"] {
        cx.dispatch_action(OpenWorkspaces);
        settle(cx);
        save_workspace_as(cx, name);
        settle(cx);
        tick(cx, 240);
    }
    let hover = |cx: &mut VisualTestContext, id| {
        let pos = cx.debug_bounds(id).unwrap().center();
        cx.simulate_mouse_move(pos, None, Modifiers::none());
        settle(cx);
    };
    hover(cx, "open-workspaces");
    tick(cx, 380);
    tick(cx, 180);
    let menu = cx.debug_bounds("workspace-quick").unwrap();
    hover(cx, "ws-row-0");
    tick(cx, 170);
    let preview = |cx: &mut VisualTestContext| cx.debug_bounds("workspace-preview").unwrap();
    let entering = preview(cx);
    tick(cx, 240);
    let top = preview(cx);
    assert_eq!(top.top(), menu.top());
    assert_ne!(entering.left(), top.left());
    hover(cx, "ws-row-1");
    assert_eq!(preview(cx), top);
    tick(cx, 55);
    let moving = preview(cx);
    assert!(moving.top() > top.top());
    hover(cx, "ws-row-0");
    assert_eq!(preview(cx), moving);
    tick(cx, 240);
    assert_eq!(preview(cx), top);
    crate::motion::force_for_test(false);
}

#[gpui::test]
fn workspace_switcher_animates_in_and_out(cx: &mut TestAppContext) {
    use gpui::{Modifiers, point, px};
    let fs = FakeFs::new();
    fs.insert_many(r"C:\w", 1);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\w");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "load", loaded(r"C:\w"));
    change(cx, |st| {
        st.tab_layout = crate::settings::TabLayout::Horizontal;
    });
    settle(cx);
    crate::motion::force_for_test(true);
    let button = cx.debug_bounds("open-workspaces").unwrap();
    cx.simulate_mouse_move(button.center(), None, Modifiers::none());
    settle(cx);
    cx.executor().advance_clock(Duration::from_millis(365));
    settle(cx);
    let entering = cx.debug_bounds("workspace-quick").unwrap();
    cx.executor().advance_clock(Duration::from_millis(180));
    settle(cx);
    let open = cx.debug_bounds("workspace-quick").unwrap();
    assert!(open.top() > entering.top());
    cx.simulate_mouse_move(point(px(4.), px(4.)), None, Modifiers::none());
    settle(cx);
    cx.executor().advance_clock(Duration::from_millis(210));
    settle(cx);
    cx.executor().advance_clock(Duration::from_millis(45));
    settle(cx);
    assert!(cx.debug_bounds("workspace-quick").unwrap().top() < open.top());
    cx.executor().advance_clock(Duration::from_millis(160));
    settle(cx);
    assert!(cx.debug_bounds("workspace-quick").is_none());
    crate::motion::force_for_test(false);
}

#[gpui::test]
fn workspace_quick_lists_scroll_independently(cx: &mut TestAppContext) {
    use gpui::{Modifiers, ScrollDelta, ScrollEvent, point, px};
    let fs = FakeFs::new();
    fs.insert_many(r"C:\w", 1);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\w");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "load", loaded(r"C:\w"));
    change(cx, |st| {
        st.tab_layout = crate::settings::TabLayout::Horizontal;
    });
    let mut tab = ws.update(cx, |ws, cx| ws.session_snapshot(cx).tabs.remove(0));
    tab.panes.push(r"C:\second".into());
    cx.update(|_, cx| {
        WorkspaceStore::global(cx).update(cx, |s, cx| {
            s.update(
                |w| {
                    for i in 0..12 {
                        w.save(&format!("Test {i}"), vec![tab.clone(); 12], 0)
                            .unwrap();
                    }
                },
                cx,
            );
        });
    });
    settle(cx);
    let button = cx.debug_bounds("open-workspaces").unwrap();
    assert_eq!(button.size.width, button.size.height);
    cx.simulate_mouse_move(button.center(), None, Modifiers::none());
    settle(cx);
    cx.executor().advance_clock(Duration::from_millis(380));
    settle(cx);
    let row = cx.debug_bounds("ws-row-0").unwrap();
    cx.simulate_mouse_move(row.center(), None, Modifiers::none());
    settle(cx);
    cx.executor().advance_clock(Duration::from_millis(180));
    settle(cx);
    assert!(cx.debug_bounds("workspace-preview-pane-0-1").is_some());
    for (list, item) in [
        ("workspace-preview-scroll", "workspace-preview-tab-3"),
        ("workspaces-list", "ws-row-3"),
    ] {
        let bounds = cx.debug_bounds(list).unwrap();
        assert!(bounds.size.height < row.size.height * 9.);
        let before = cx.debug_bounds(item).unwrap().top();
        let position = bounds.center();
        cx.simulate_mouse_move(position, None, Modifiers::none());
        settle(cx);
        cx.simulate_event(ScrollEvent {
            position,
            delta: ScrollDelta::Pixels(point(px(0.), px(-80.))),
            ..ScrollEvent::default()
        });
        settle(cx);
        assert!(cx.debug_bounds(item).unwrap().top() < before, "{list}");
        if list == "workspace-preview-scroll" {
            cx.executor().advance_clock(Duration::from_millis(250));
            settle(cx);
            assert!(cx.debug_bounds("workspace-preview").is_some());
            assert_eq!(cx.debug_bounds("ws-row-0"), Some(row));
        }
    }
}

#[gpui::test]
fn workspace_hover_switcher_follows_the_button_in_both_layouts(cx: &mut TestAppContext) {
    use crate::settings::TabLayout;
    use gpui::Modifiers;
    let fs = FakeFs::new();
    fs.insert_many(r"C:\w", 1);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\w");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "load", loaded(r"C:\w"));
    for name in ["One", "Two"] {
        cx.dispatch_action(OpenWorkspaces);
        settle(cx);
        save_workspace_as(cx, name);
    }
    for layout in [TabLayout::Horizontal, TabLayout::Vertical] {
        change(cx, move |st| {
            st.tab_layout = layout;
        });
        settle(cx);
        let button = cx.debug_bounds("open-workspaces").unwrap();
        assert!(cx.debug_bounds("tabs-workspace").is_none());
        let label = button;
        assert!(button.size.width > gpui::px(0.));
        let focus = cx.update(|window, cx| window.focused(cx));
        cx.simulate_mouse_move(label.center(), None, Modifiers::none());
        settle(cx);
        cx.executor().advance_clock(Duration::from_millis(240));
        settle(cx);
        assert!(cx.debug_bounds("workspace-quick").is_none());
        cx.executor().advance_clock(Duration::from_millis(140));
        settle(cx);
        assert_eq!(cx.update(|window, cx| window.focused(cx)), focus);
        let menu = cx.debug_bounds("workspace-quick").expect("hover list");
        if layout == TabLayout::Horizontal {
            assert!(menu.top() >= button.bottom(), "{menu:?} {button:?}");
            assert!(cx.debug_bounds("ws-update-0").unwrap().left() > button.right());
        } else {
            assert!(menu.left() >= button.right(), "{menu:?} {button:?}");
        }
        for action in ["ws-update-0", "ws-rename-0", "ws-delete-0"] {
            assert!(menu.contains(&cx.debug_bounds(action).unwrap().center()));
        }
        let row = cx.debug_bounds("ws-row-0").unwrap().center();
        cx.simulate_mouse_move(row, None, Modifiers::none());
        settle(cx);
        cx.executor().advance_clock(Duration::from_millis(250));
        settle(cx);
        assert!(cx.debug_bounds("workspace-quick").is_some());
        let preview = cx.debug_bounds("workspace-preview").expect("preview");
        assert_eq!(preview.top(), menu.top());
        assert!(preview.right() <= menu.left() || preview.left() >= menu.right());
        assert!(cx.debug_bounds("workspace-preview-pane-0-0").is_some());
        cx.simulate_mouse_move(
            gpui::point(gpui::px(4.), gpui::px(4.)),
            None,
            Modifiers::none(),
        );
        settle(cx);
        cx.executor().advance_clock(Duration::from_millis(250));
        settle(cx);
        assert!(cx.debug_bounds("workspace-quick").is_none());
        cx.simulate_click(label.center(), Modifiers::none());
        settle(cx);
        assert!(workspaces_panel_shown(cx));
        cx.simulate_keystrokes("escape");
        settle(cx);
    }
}

#[gpui::test]
fn workspace_quick_actions_keep_the_menu_until_a_workspace_is_chosen(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_many(r"C:\w", 1);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\w");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "load", loaded(r"C:\w"));
    change(cx, |st| {
        st.tab_layout = crate::settings::TabLayout::Horizontal;
    });
    for name in ["One", "Two"] {
        cx.dispatch_action(OpenWorkspaces);
        settle(cx);
        save_workspace_as(cx, name);
    }
    let hover = |cx: &mut VisualTestContext| {
        let at = cx.debug_bounds("open-workspaces").unwrap().center();
        cx.simulate_mouse_move(at, None, gpui::Modifiers::none());
        settle(cx);
        cx.executor().advance_clock(Duration::from_millis(380));
        settle(cx);
        assert!(cx.debug_bounds("workspace-quick").is_some());
    };
    hover(cx);
    click_row_button(cx, "ws-rename-0");
    save_workspace_as(cx, "Renamed");
    settle(cx);
    assert!(cx.debug_bounds("workspace-quick").is_some());
    click_row_button(cx, "ws-delete-1");
    settle(cx);
    assert!(cx.debug_bounds("workspace-undo").is_some());
    let row = cx.debug_bounds("ws-row-0").unwrap().center();
    cx.simulate_click(row, gpui::Modifiers::none());
    settle(cx);
    assert_eq!(shown_workspace(cx).as_deref(), Some("Renamed"));
    assert!(cx.debug_bounds("workspace-quick").is_none());
    hover(cx);
    cx.simulate_keystrokes("escape");
    settle(cx);
    assert!(cx.debug_bounds("workspace-quick").is_none());
}

/// Deleting keeps the panel open and restores removed entries in reverse order.
#[gpui::test]
fn a_deleted_workspace_comes_back_with_undo(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_many(r"C:\w", 1);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\w");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "load", loaded(r"C:\w"));
    for name in ["One", "Two", "Three"] {
        cx.dispatch_action(OpenWorkspaces);
        cx.run_until_parked();
        assert!(workspaces_panel_shown(cx), "panel open");
        save_workspace_as(cx, name);
    }
    let names = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            WorkspaceStore::global(cx)
                .read(cx)
                .workspaces()
                .list()
                .iter()
                .map(|w| w.preset.name.clone())
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(names(cx), ["One", "Two", "Three"]);

    cx.dispatch_action(OpenWorkspaces);
    cx.run_until_parked();
    assert!(workspaces_panel_shown(cx));
    // Two is the second row.
    click_row_button(cx, "ws-delete-1");
    assert_eq!(names(cx), ["One", "Three"]);
    assert!(workspaces_panel_shown(cx));
    click_row_button(cx, "ws-delete-1");
    assert_eq!(names(cx), ["One"]);
    assert!(workspaces_panel_shown(cx));
    let undo = cx
        .debug_bounds("workspace-undo")
        .expect("inline undo")
        .center();
    cx.simulate_click(undo, gpui::Modifiers::none());
    cx.run_until_parked();
    assert_eq!(names(cx), ["One", "Three"]);
    let undo = cx
        .debug_bounds("workspace-undo")
        .expect("previous undo")
        .center();
    cx.simulate_click(undo, gpui::Modifiers::none());
    cx.run_until_parked();
    assert_eq!(names(cx), ["One", "Two", "Three"], "back in its place");
}

#[gpui::test]
fn updating_a_saved_workspace_replaces_its_tabs_and_can_be_undone(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_many(r"C:\w", 1);
    fs.insert_many(r"C:\other", 1);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\w");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "load", loaded(r"C:\w"));
    cx.dispatch_action(OpenWorkspaces);
    cx.run_until_parked();
    save_workspace_as(cx, "Work");

    ws.update_in(cx, |ws, window, cx| {
        ws.open_tab(PathBuf::from(r"C:\other"), 1, true, window, cx);
    });
    let other = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &other, "load", loaded(r"C:\other"));
    let saved_size = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            WorkspaceStore::global(cx)
                .read(cx)
                .workspaces()
                .get("Work")
                .unwrap()
                .tabs
                .len()
        })
    };
    assert_eq!(saved_size(cx), 1);
    cx.dispatch_action(OpenWorkspaces);
    click_row_button(cx, "ws-update-0");
    assert_eq!(saved_size(cx), 2);
    assert!(!workspaces_panel_shown(cx));
    let undo = cx
        .debug_bounds("toast-notice-action-0")
        .expect("the toast offers Undo")
        .center();
    cx.simulate_click(undo, gpui::Modifiers::none());
    cx.run_until_parked();
    assert_eq!(saved_size(cx), 1);
}

#[gpui::test]
fn the_workspace_name_comes_back_with_the_session(cx: &mut TestAppContext) {
    use crate::settings::{Session, SessionTab};
    let fs = folders(&[r"C:\p", r"C:\q", r"C:\r"]);
    iris_core::fs::mark_ui_thread();
    rust_i18n::set_locale("en");
    cx.executor().allow_parking();
    let tab = |path: &str| SessionTab {
        workspace: None,
        groups: Vec::new(),
        searches: Vec::new(),
        panes: vec![p(path)],
        active_pane: 0,
        ratio: 0.5,
        pinned: false,
        synced: false,
        home: false,
        page: None,
        other: serde_json::Map::new(),
    };
    let mut mixed = tab(r"C:\p");
    mixed.workspace = Some(Arc::new(crate::saved_workspaces::SavedWorkspace {
        name: "Work".to_owned(),
        tabs: vec![tab(r"C:\p"), tab(r"C:\r")],
        active: 0,
    }));
    let session = Session {
        tabs: vec![mixed, tab(r"C:\q")],
        ..Session::default()
    };
    let session: Session = serde_json::from_slice(&serde_json::to_vec(&session).unwrap()).unwrap();
    let services = Services {
        fs,
        shell: Arc::new(FakeShell::default()),
        remotes: crate::remote_shell::test_remotes(),
    };
    let (ws, cx) = cx.add_window_view(move |window, cx| {
        Workspace::new(
            services,
            p(r"C:\p"),
            false,
            Some(session),
            None,
            Instant::now(),
            window,
            cx,
        )
    });
    cx.run_until_parked();
    assert_eq!(shown_workspace(cx).as_deref(), Some("Work"));
    ws.update(cx, |ws, cx| {
        assert_eq!(ws.tab_views().count(), 2);
        let saved = ws.session_snapshot(cx);
        assert_eq!(saved.tabs[0].workspace.as_ref().unwrap().tabs.len(), 2);
        assert!(saved.tabs[1].workspace.is_none());
    });
    ws.update_in(cx, |ws, window, cx| {
        ws.close_tab(0, window, cx);
    });
    cx.run_until_parked();
    assert_eq!(shown_workspace(cx), None);
    ws.update(cx, |ws, cx| {
        assert_eq!(ws.session_snapshot(cx).workspace, None);
    });
}

#[gpui::test]
fn synchronized_browsing_repeats_moves_in_the_other_pane(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\l", vec![dir("sub"), dir("only")]);
    fs.insert_many(r"C:\l\sub", 1);
    fs.insert_many(r"C:\l\only", 1);
    fs.insert_dir(r"C:\r", vec![dir("SUB")]);
    fs.insert_many(r"C:\r\SUB", 2);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\l");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "load", loaded(r"C:\l"));
    let (left, right) = split_to(&ws, cx, r"C:\r");
    cx.dispatch_action(ToggleSyncBrowsing);
    cx.run_until_parked();
    assert_eq!(ws.update(cx, |ws, cx| synced_tabs(ws, cx)), [true]);
    assert_eq!(ws.update(cx, |ws, _| ws.active_pane()), 1);

    // Into a subfolder on the right: the left follows (names match in any case).
    right.update(cx, |e, cx| e.navigate(p(r"C:\r\SUB"), NavKind::New, cx));
    wait_until(cx, &right, "right sub", loaded(r"C:\r\SUB"));
    wait_until(cx, &left, "left follows down", loaded(r"C:\l\sub"));

    // Up on the right: the left goes up too.
    right.update(cx, |e, cx| e.navigate(p(r"C:\r"), NavKind::New, cx));
    wait_until(cx, &right, "right up", loaded(r"C:\r"));
    wait_until(cx, &left, "left follows up", loaded(r"C:\l"));

    // From the left into a folder the right doesn't have: the right stays put.
    left.update(cx, |_, cx| cx.emit(ExplorerEvent::Activated));
    cx.run_until_parked();
    left.update(cx, |e, cx| e.navigate(p(r"C:\l\only"), NavKind::New, cx));
    wait_until(cx, &left, "left only", loaded(r"C:\l\only"));
    cx.run_until_parked();
    std::thread::sleep(Duration::from_millis(50));
    cx.run_until_parked();
    assert_eq!(
        right.update(cx, |e, _| e.current_path().map(Path::to_path_buf)),
        Some(p(r"C:\r"))
    );

    // Off: moves no longer repeat, and the flag is saved with the session.
    assert!(ws.update(cx, |ws, cx| ws.session_snapshot(cx).tabs[0].synced));
    cx.dispatch_action(ToggleSyncBrowsing);
    left.update(cx, |e, cx| e.navigate(p(r"C:\l"), NavKind::New, cx));
    wait_until(cx, &left, "left up", loaded(r"C:\l"));
    cx.run_until_parked();
    assert_eq!(
        right.update(cx, |e, _| e.current_path().map(Path::to_path_buf)),
        Some(p(r"C:\r"))
    );
}

#[gpui::test]
fn compare_folders_marks_and_selects_the_differences(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(
        r"C:\a",
        vec![
            file("same.txt", 1),
            file("changed.txt", 1),
            file("left.txt", 1),
            dir("sub"),
        ],
    );
    fs.insert_dir(
        r"C:\b",
        vec![
            file("same.txt", 1),
            file("Changed.txt", 2),
            file("right.txt", 1),
        ],
    );
    fs.insert_many(r"C:\a\sub", 1);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\a");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "load", loaded(r"C:\a"));
    let (left, right) = split_to(&ws, cx, r"C:\b");

    cx.dispatch_action(CompareFolders);
    cx.update(|window, _| window.refresh());
    wait_until(cx, &left, "left marks", |e| e.compare.is_some());
    wait_until(cx, &right, "right marks", |e| e.compare.is_some());
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(cx.debug_bounds("toast-compare-text").is_some());
    screen::connect(cx);
    let status = tn!("compare.differ", 4);
    assert!(
        screen::Screen::read(cx)
            .labels("Status")
            .iter()
            .any(|label| label == status.as_ref())
    );
    let marks = |view: &Entity<Explorer>, cx: &mut VisualTestContext| {
        view.update(cx, |e, _| {
            let mut m: Vec<(String, Mark)> = e
                .compare
                .as_ref()
                .map_or_default(|m| m.iter().map(|(k, v)| (k.to_string(), *v)).collect());
            m.sort_by(|a, b| a.0.cmp(&b.0));
            m
        })
    };
    assert_eq!(
        marks(&left, cx),
        [
            ("changed.txt".to_owned(), Mark::Differs),
            ("left.txt".to_owned(), Mark::Unique),
            ("sub".to_owned(), Mark::Unique),
        ]
    );
    assert_eq!(
        marks(&right, cx),
        [
            ("Changed.txt".to_owned(), Mark::Differs),
            ("right.txt".to_owned(), Mark::Unique),
        ]
    );

    cx.dispatch_action(SelectDifferences);
    cx.run_until_parked();
    assert_eq!(
        left.update(cx, |e, _| sorted(selected_names(e))),
        ["changed.txt", "left.txt", "sub"]
    );
    assert_eq!(
        right.update(cx, |e, _| sorted(selected_names(e))),
        ["Changed.txt", "right.txt"]
    );

    // Going into a folder ends the comparison on both sides.
    left.update(cx, |e, cx| e.navigate(p(r"C:\a\sub"), NavKind::New, cx));
    wait_until(cx, &left, "sub", loaded(r"C:\a\sub"));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(left.update(cx, |e, _| e.compare.is_none()));
    assert!(right.update(cx, |e, _| e.compare.is_none()));
    assert!(!left.update(cx, |e, _| e.pane.comparing));
    assert!(cx.debug_bounds("toast-compare-text").is_none());
}

/// Alt+C and Alt+M select what arrived in the other pane (like a paste), Shift+Tab switches sides
/// like Tab, and the sync and compare toggles are drawn once, in the right pane.
#[gpui::test]
fn copies_to_the_other_pane_select_what_arrived(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\l", vec![file("a.txt", 1), file("b.txt", 1)]);
    fs.insert_dir(r"C:\r", vec![file("z.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    {
        // Copies and moves land in the fake file system, as the real ones would.
        let fs = Arc::clone(&fs);
        *shell.on_op.lock() = Some(Box::new(move |op| {
            let (FileOp::Copy { sources, dest } | FileOp::Move { sources, dest }) = op else {
                return;
            };
            let names: Vec<&str> = sources
                .iter()
                .map(|p| p.file_name().unwrap().to_str().unwrap())
                .collect();
            for name in &names {
                fs.add_file(dest, name, 1);
            }
            fs.emit_changed(dest, &names);
        }));
    }
    let (ws, cx) = setup_workspace_with(cx, fs, shell, r"C:\l");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "load", loaded(r"C:\l"));
    let (left, right) = split_to(&ws, cx, r"C:\r");
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert_eq!(
        [&left, &right].map(|v| v.update(cx, |e, _| e.pane.pair_toggles)),
        [false, true]
    );

    // Shift+Tab from the right goes to the left (Tab is covered elsewhere).
    assert_eq!(ws.update(cx, |ws, _| ws.active_pane()), 1);
    cx.simulate_keystrokes("shift-tab");
    cx.run_until_parked();
    assert_eq!(ws.update(cx, |ws, _| ws.active_pane()), 0);

    left.update(cx, |e, cx| e.select_index(1, cx));
    assert_eq!(left.update(cx, |e, _| selected_names(e)), ["b.txt"]);
    cx.simulate_keystrokes("alt-c");
    wait_until(cx, &right, "the copy is selected on the right", |e| {
        selected_names(e) == ["b.txt"]
    });
    assert_eq!(
        ws.update(cx, |ws, _| ws.active_pane()),
        0,
        "the left side stays active"
    );
    assert_eq!(left.update(cx, |e, _| selected_names(e)), ["b.txt"]);
}

/// The item menu offers "Copy to/Move to other pane" (Alt+C / Alt+M) only in a split tab, and
/// they copy like the shortcuts do.
#[gpui::test]
fn item_menu_copies_to_the_other_pane_only_when_split(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\l", vec![file("a.txt", 1), file("b.txt", 1)]);
    fs.insert_dir(r"C:\r", vec![file("z.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    {
        let fs = Arc::clone(&fs);
        *shell.on_op.lock() = Some(Box::new(move |op| {
            let FileOp::Copy { sources, dest } = op else {
                return;
            };
            let names: Vec<&str> = sources
                .iter()
                .map(|p| p.file_name().unwrap().to_str().unwrap())
                .collect();
            for name in &names {
                fs.add_file(dest, name, 1);
            }
            fs.emit_changed(dest, &names);
        }));
    }
    let (ws, cx) = setup_workspace_with(cx, fs, Arc::clone(&shell), r"C:\l");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "load", loaded(r"C:\l"));
    let copy = t!("menu.copy_to_other_pane").into_owned();
    let mv = t!("menu.move_to_other_pane").into_owned();

    right_click(&first, cx, Some(1));
    let labels = menu_labels(&first, cx).expect("a menu opens");
    assert!(
        !labels.contains(&copy) && !labels.contains(&mv),
        "one pane: nothing to copy to, {labels:?}"
    );

    let (left, right) = split_to(&ws, cx, r"C:\r");
    right_click(&left, cx, Some(1));
    let labels = menu_labels(&left, cx).expect("a menu opens");
    let at = labels.iter().position(|l| *l == copy).expect("copy item");
    assert_eq!(labels.get(at + 1), Some(&mv), "move right under copy");
    let shortcuts = left.update(cx, |e, _| {
        let menu = e.context_menu.open.as_ref().expect("still open");
        [menu.shortcut_of(&copy), menu.shortcut_of(&mv)]
    });
    assert_eq!(shortcuts, [Some("Alt+C"), Some("Alt+M")]);

    run_command(&left, cx, MenuCommand::CopyToPeer);
    wait_until(cx, &right, "the copy is selected on the right", |e| {
        selected_names(e) == ["b.txt"]
    });
    assert!(
        matches!(shell.ops.lock().as_slice(), [FileOp::Copy { dest, .. }] if dest == Path::new(r"C:\r")),
        "copied into the other pane's folder"
    );
}

/// Unsplit keeps the active pane. Ctrl+Shift+T restores the other folder
/// on its original side. Repeated toggles don't pile up extra tabs (#796).
#[gpui::test]
fn unsplitting_from_the_right_keeps_the_right_pane(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_many(r"C:\l", 1);
    fs.insert_many(r"C:\r", 1);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\l");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "load", loaded(r"C:\l"));
    let (_, right) = split_to(&ws, cx, r"C:\r");
    right.update(cx, |_, cx| cx.emit(ExplorerEvent::ToggleSplit));
    cx.run_until_parked();
    ws.update(cx, |ws, cx| {
        assert_eq!(ws.pane_views(), std::slice::from_ref(&right));
        assert_eq!(tab_paths(ws, cx), [Some(p(r"C:\r"))]);
    });
    cx.simulate_keystrokes("ctrl-shift-t");
    cx.run_until_parked();
    ws.update(cx, |ws, cx| {
        assert_eq!(
            tab_paths(ws, cx),
            [Some(p(r"C:\l")), Some(p(r"C:\r"))],
            "the left side reopens before the surviving tab"
        );
    });
    // Split and unsplit over and over, from either side: the tabs stay as they are.
    for _ in 0..3 {
        let view = ws.update(cx, |ws, _| ws.active_view().clone());
        view.update(cx, |_, cx| cx.emit(ExplorerEvent::ToggleSplit));
        cx.run_until_parked();
        let view = ws.update(cx, |ws, _| ws.active_view().clone());
        view.update(cx, |_, cx| cx.emit(ExplorerEvent::ToggleSplit));
        cx.run_until_parked();
    }
    ws.update(cx, |ws, cx| {
        assert_eq!(ws.pane_views().len(), 1);
        assert_eq!(tab_paths(ws, cx).len(), 2, "no tabs pile up");
    });
}

/// The item the preview shows.
fn previewing(v: &Explorer, cx: &App) -> Option<String> {
    v.preview.read(cx).shown().map(|p| p.entry.name.to_string())
}

/// A split tab has one preview, at its right end, showing the active side's item: switching
/// sides switches it over, and the side left behind drops its own copy. Unsplit, the pane draws
/// its own preview again.
#[gpui::test]
fn split_tab_shares_one_preview_that_follows_the_active_side(cx: &mut TestAppContext) {
    use gpui::px;
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\a", vec![file("left.txt", 4)]);
    fs.set_content(Path::new(r"C:\a\left.txt"), b"left".to_vec());
    fs.insert_dir(r"C:\b", vec![file("right.txt", 5)]);
    fs.set_content(Path::new(r"C:\b\right.txt"), b"right".to_vec());
    let (ws, cx) = setup_workspace(cx, fs, r"C:\a");
    cx.simulate_resize(gpui::size(px(1700.), px(900.)));
    cx.update(|_, cx| {
        crate::settings::SettingsStore::global(cx)
            .update(cx, |s, cx| s.update(|st| st.preview_pane = true, cx));
    });
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "load", loaded(r"C:\a"));
    assert!(first.update(cx, |v, _| v.fit_for_test().0), "own preview");
    assert!(
        ws.update(cx, |ws, _| ws.shared_preview_for_test())
            .is_none()
    );

    let (left, right) = split_to(&ws, cx, r"C:\b");
    let shared = ws
        .update(cx, |ws, _| ws.shared_preview_for_test())
        .expect("the split tab has a shared preview");
    for view in [&left, &right] {
        assert!(
            !view.update(cx, |v, _| v.fit_for_test().0),
            "no side draws its own preview"
        );
    }
    // The panes share what the preview leaves; the right one's top bar runs on above it.
    let (left_paper, left_bar) = left.update(cx, |v, _| v.widths_for_test());
    let (right_paper, right_bar) = right.update(cx, |v, _| v.widths_for_test());
    assert_eq!(left_paper, left_bar);
    assert_eq!(right_bar - right_paper, shared.reserve());
    let content = px(1700.) - crate::theme::sidebar_full_width();
    assert!(
        (f32::from(left_paper + right_paper + shared.reserve()) - f32::from(content)).abs() < 0.5,
        "{left_paper:?} + {right_paper:?} + {shared:?} fill {content:?}"
    );

    // The split opened on the right: its selection is previewed.
    right.update(cx, |e, cx| e.select_index(0, cx));
    wait_until_app(cx, &right, "right previewed", |v, cx| {
        previewing(v, cx).as_deref() == Some("right.txt")
    });
    assert!(right.update(cx, |v, _| v.pane.preview_host.is_some()));
    assert!(left.update(cx, |v, _| v.pane.preview_host.is_none()));

    // Over to the left side: the preview follows it, the right side lets go of its item.
    cx.simulate_keystrokes("shift-tab");
    cx.run_until_parked();
    assert_eq!(ws.update(cx, |ws, _| ws.active_pane()), 0);
    left.update(cx, |e, cx| e.select_index(0, cx));
    wait_until_app(cx, &left, "left previewed", |v, cx| {
        previewing(v, cx).as_deref() == Some("left.txt")
    });
    assert!(left.update(cx, |v, _| v.pane.preview_host.is_some()));
    assert!(right.update(cx, |v, _| v.pane.preview_host.is_none()));
    assert_eq!(right.update(cx, |v, cx| previewing(v, cx)), None);

    // And back by clicking into the right side.
    right.update(cx, |_, cx| cx.emit(ExplorerEvent::Activated));
    wait_until_app(cx, &right, "right previewed again", |v, cx| {
        previewing(v, cx).as_deref() == Some("right.txt")
    });
    assert_eq!(left.update(cx, |v, cx| previewing(v, cx)), None);

    // Unsplit from the right: the right pane resumes its own preview.
    right.update(cx, |_, cx| cx.emit(ExplorerEvent::ToggleSplit));
    wait_until_app(cx, &right, "right preview restored", |v, cx| {
        previewing(v, cx).as_deref() == Some("right.txt")
    });
    assert!(
        ws.update(cx, |ws, _| ws.shared_preview_for_test())
            .is_none()
    );
    assert!(
        right.update(cx, |v, _| v.fit_for_test().0),
        "own preview again"
    );
}

/// Ctrl+W in split view closes only the active side: the other one stays as the tab's pane and
/// takes focus. Pressed again, it closes the tab. Ctrl+Shift+T brings the closed side back.
#[gpui::test]
fn ctrl_w_closes_the_active_side_then_the_tab(cx: &mut TestAppContext) {
    use gpui::Focusable as _;
    let fs = FakeFs::new();
    for dir in [r"C:\a", r"C:\b", r"C:\c"] {
        fs.insert_many(dir, 1);
    }
    let (ws, cx) = setup_workspace(cx, fs, r"C:\c");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "load", loaded(r"C:\c"));
    open_tabs(&ws, cx, &[r"C:\a"]);
    let (_, right) = split_to(&ws, cx, r"C:\b");
    // Make the left side the active one.
    cx.simulate_keystrokes("shift-tab");
    cx.run_until_parked();
    assert_eq!(ws.update(cx, |ws, _| ws.active_pane()), 0);

    cx.simulate_keystrokes("ctrl-w");
    cx.run_until_parked();
    ws.update(cx, |ws, cx| {
        assert_eq!(
            ws.pane_views(),
            std::slice::from_ref(&right),
            "the right side stays"
        );
        assert_eq!(tab_paths(ws, cx), [Some(p(r"C:\c")), Some(p(r"C:\b"))]);
        assert_eq!(ws.active, 1);
    });
    assert!(
        cx.update(|window, cx| right.read(cx).focus_handle(cx).is_focused(window)),
        "the side left takes focus"
    );

    // Not split any more: Ctrl+W closes the tab.
    cx.simulate_keystrokes("ctrl-w");
    cx.run_until_parked();
    ws.update(cx, |ws, cx| {
        assert_eq!(tab_paths(ws, cx), [Some(p(r"C:\c"))]);
    });

    // Reopening brings back the tab, then the closed side as a tab of its own.
    cx.simulate_keystrokes("ctrl-shift-t");
    cx.run_until_parked();
    cx.simulate_keystrokes("ctrl-shift-t");
    cx.run_until_parked();
    ws.update(cx, |ws, cx| {
        assert_eq!(
            tab_paths(ws, cx),
            [Some(p(r"C:\c")), Some(p(r"C:\a")), Some(p(r"C:\b"))]
        );
    });
}

#[gpui::test]
fn a_folder_from_another_app_opens_as_a_tab_and_reuses_one_showing_it(cx: &mut TestAppContext) {
    use iris_core::takeover::Target;
    let fs = FakeFs::new();
    fs.insert_many(r"C:\a", 1);
    fs.insert_many(r"C:\dl", 3);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\a");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "load", loaded(r"C:\a"));

    let one: Arc<str> = "file_000001.txt".into();
    ws.update_in(cx, |ws, window, cx| {
        ws.open_external(
            Target::Folder(p(r"C:\dl")),
            vec![Arc::clone(&one)],
            window,
            cx,
        );
    });
    let dl = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &dl, "dl", loaded(r"C:\dl"));
    cx.run_until_parked();
    assert_eq!(ws.update(cx, |ws, _| ws.tab_views().count()), 2);
    assert_eq!(active(&ws, cx), 1);
    assert_eq!(
        dl.update(cx, |e, _| selected_names(e)),
        vec!["file_000001.txt"]
    );

    // Again for the same folder (other case, trailing backslash) while on the first tab: the tab
    // already showing it comes back with the new item selected, no third tab.
    ws.update_in(cx, |ws, window, cx| ws.activate(0, window, cx));
    let two: Arc<str> = "file_000002.txt".into();
    ws.update_in(cx, |ws, window, cx| {
        ws.open_external(
            Target::Folder(p(r"c:\DL\")),
            vec![Arc::clone(&two)],
            window,
            cx,
        );
    });
    cx.run_until_parked();
    assert_eq!(ws.update(cx, |ws, _| ws.tab_views().count()), 2);
    assert_eq!(active(&ws, cx), 1);
    assert_eq!(
        dl.update(cx, |e, _| selected_names(e)),
        vec!["file_000002.txt"]
    );
    // The folder was already listed: the item also gets the cursor (focus), not just the selection.
    let at_cursor = dl.update(cx, |e, _| {
        e.cursor.and_then(|ix| {
            e.view()
                .and_then(|v| v.get(ix).map(|entry| entry.name.to_string()))
        })
    });
    assert_eq!(at_cursor.as_deref(), Some("file_000002.txt"));
}

/// #1891: every way another program (or the API) opens a folder takes the one-tab-per-folder
/// setting into account: the tab already showing it comes forward with the setting on, a new one
/// opens with it off.
#[gpui::test]
#[cfg_attr(not(windows), ignore = "written with Windows paths")]
fn opening_from_outside_follows_one_tab_per_folder(cx: &mut TestAppContext) {
    use iris_core::takeover::Target;
    let fs = FakeFs::new();
    fs.insert_many(r"C:\a", 1);
    fs.insert_many(r"C:\b", 1);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\a");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "load", loaded(r"C:\a"));
    open_tabs(&ws, cx, &[r"C:\b"]);
    ws.update_in(cx, |ws, window, cx| ws.activate(0, window, cx));

    // On: the tab on b comes forward, from another app and from the API.
    ws.update_in(cx, |ws, window, cx| {
        ws.open_external(Target::Folder(p(r"C:\b")), Vec::new(), window, cx);
    });
    cx.run_until_parked();
    assert_eq!((tab_count(&ws, cx), active(&ws, cx)), (2, 1));
    ws.update_in(cx, |ws, window, cx| ws.activate(0, window, cx));
    ws.update_in(cx, |ws, window, cx| {
        ws.api_open(p(r"C:\b"), true, Vec::new(), window, cx);
    });
    cx.run_until_parked();
    assert_eq!((tab_count(&ws, cx), active(&ws, cx)), (2, 1));

    // Off: each asks for a tab of its own.
    change(cx, |s| s.one_tab_per_folder = false);
    ws.update_in(cx, |ws, window, cx| {
        ws.open_external(Target::Folder(p(r"C:\b")), Vec::new(), window, cx);
    });
    cx.run_until_parked();
    assert_eq!(tab_count(&ws, cx), 3);
    ws.update_in(cx, |ws, window, cx| {
        ws.api_open(p(r"C:\b"), true, Vec::new(), window, cx);
    });
    cx.run_until_parked();
    assert_eq!(tab_count(&ws, cx), 4);
}

/// #875: a shortcut to a folder opens the folder it leads to in a new tab from a middle click and
/// from the menu's "Open in new tab", as a double click opens it in the pane.
#[gpui::test]
#[cfg_attr(not(windows), ignore = "written with Windows paths")]
fn a_folder_shortcut_opens_its_target_in_a_new_tab(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton, point, px};
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\a", vec![file("go.lnk", 1)]);
    fs.insert_many(r"C:\target", 2);
    let shell = Arc::new(FakeShell::default());
    shell
        .shortcuts
        .lock()
        .push((p(r"C:\a\go.lnk"), p(r"C:\target"), true));
    let (ws, cx) = setup_workspace_with(cx, fs, Arc::clone(&shell), r"C:\a");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "load", loaded(r"C:\a"));
    cx.run_until_parked();
    let wait_for_tabs = |cx: &mut VisualTestContext, count: usize| {
        let deadline = Instant::now() + Duration::from_secs(20);
        while tab_count(&ws, cx) != count {
            cx.run_until_parked();
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {count} tabs"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    };

    // The menu: the row is there, and the target opens behind this tab.
    first.update(cx, |v, _| {
        v.selection.select_names(["go.lnk"].map(Arc::<str>::from));
    });
    right_click(&first, cx, Some(0));
    let labels = menu_labels(&first, cx).expect("the menu is open");
    assert!(
        labels.contains(&t!("menu.open_in_new_tab").into_owned()),
        "{labels:?}"
    );
    run_command(&first, cx, MenuCommand::OpenInNewTab);
    wait_for_tabs(cx, 2);
    ws.update(cx, |ws, cx| {
        assert_eq!(tab_paths(ws, cx), [Some(p(r"C:\a")), Some(p(r"C:\target"))]);
    });
    // Iris activates tabs opened through the menu. Middle click stays in the background.
    assert_eq!(active(&ws, cx), 1);
    ws.update_in(cx, |ws, window, cx| ws.activate(0, window, cx));
    cx.run_until_parked();

    // Middle click, with one tab per folder off so a second tab on the target shows it.
    change(cx, |s| s.one_tab_per_folder = false);
    let (bounds, row) = first.update(cx, |v, _| (v.list_bounds_for_test(), v.row_height()));
    let at = point(bounds.left() + px(60.), bounds.top() + row * 0.5);
    cx.simulate_mouse_down(at, MouseButton::Middle, Modifiers::none());
    cx.simulate_mouse_up(at, MouseButton::Middle, Modifiers::none());
    wait_for_tabs(cx, 3);
    ws.update(cx, |ws, cx| {
        assert_eq!(
            tab_paths(ws, cx),
            [
                Some(p(r"C:\a")),
                Some(p(r"C:\target")),
                Some(p(r"C:\target"))
            ]
        );
    });
}

#[gpui::test]
fn closing_the_last_tab_closes_the_window(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_many(r"C:\a", 1);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\a");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "load", loaded(r"C:\a"));

    // Like File Explorer and browsers, not via Home first (#98).
    cx.simulate_keystrokes("ctrl-w");
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| cx.windows().len()), 0);
}

#[gpui::test]
fn mouse_back_and_forward_work_anywhere_in_the_window(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton, MouseUpEvent, NavigationDirection, point, px};
    let fs = FakeFs::new();
    for dir in [r"C:\a", r"C:\b", r"C:\c"] {
        fs.insert_many(dir, 1);
    }
    let (ws, cx) = setup_workspace(cx, fs, r"C:\a");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "a", loaded(r"C:\a"));
    for path in [r"C:\b", r"C:\c"] {
        view.update(cx, |e, cx| e.navigate(p(path), NavKind::New, cx));
        wait_until(cx, &view, path, loaded(path));
    }
    cx.run_until_parked();
    let press = |cx: &mut VisualTestContext, direction, position| {
        cx.simulate_event(MouseUpEvent {
            button: MouseButton::Navigate(direction),
            position,
            modifiers: Modifiers::none(),
            click_count: 1,
        });
        cx.run_until_parked();
    };
    let at = |cx: &mut VisualTestContext| {
        view.update(cx, |e, _| e.current_path().map(Path::to_path_buf))
    };

    // Over the list: the pane handles it.
    let list = view.update(cx, |e, _| e.list_bounds_for_test());
    let over_list = point(list.left() + px(40.), list.top() + px(10.));
    press(cx, NavigationDirection::Back, over_list);
    wait_until(cx, &view, "back to b", loaded(r"C:\b"));
    assert_eq!(at(cx), Some(p(r"C:\b")));

    // Left of the list (the sidebar), outside any pane: still the active tab.
    let beside = point(px(8.), list.top() + px(10.));
    assert!(beside.x < list.left(), "the test point is outside the list");
    press(cx, NavigationDirection::Back, beside);
    wait_until(cx, &view, "back to a", loaded(r"C:\a"));
    assert_eq!(at(cx), Some(p(r"C:\a")));
    press(cx, NavigationDirection::Forward, beside);
    wait_until(cx, &view, "forward to b", loaded(r"C:\b"));
    assert_eq!(at(cx), Some(p(r"C:\b")));
}

/// #497: like File Explorer and browsers, the mouse back/forward buttons act on release. A press
/// alone does nothing (held for any time), the release goes back once, and a release that went
/// to another window (the press guard's cancel) doesn't.
#[gpui::test]
fn mouse_back_and_forward_act_on_release(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, NavigationDirection};
    use gpui::{point, px};
    let fs = FakeFs::new();
    for dir in [r"C:\a", r"C:\b", r"C:\c"] {
        fs.insert_many(dir, 1);
    }
    let (ws, cx) = setup_workspace(cx, fs, r"C:\a");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "a", loaded(r"C:\a"));
    for path in [r"C:\b", r"C:\c"] {
        view.update(cx, |e, cx| e.navigate(p(path), NavKind::New, cx));
        wait_until(cx, &view, path, loaded(path));
    }
    cx.run_until_parked();
    let at = |cx: &mut VisualTestContext| {
        view.update(cx, |e, _| e.current_path().map(Path::to_path_buf))
    };
    let list = view.update(cx, |e, _| e.list_bounds_for_test());
    let over_list = point(list.left() + px(40.), list.top() + px(10.));
    let beside = point(px(8.), list.top() + px(10.));
    let down = |cx: &mut VisualTestContext, direction, position| {
        cx.simulate_event(MouseDownEvent {
            button: MouseButton::Navigate(direction),
            position,
            modifiers: Modifiers::none(),
            click_count: 1,
            first_mouse: false,
        });
        cx.run_until_parked();
    };
    let up = |cx: &mut VisualTestContext, direction, position, click_count| {
        cx.simulate_event(MouseUpEvent {
            button: MouseButton::Navigate(direction),
            position,
            modifiers: Modifiers::none(),
            click_count,
        });
        cx.run_until_parked();
    };

    // A pane: the press alone does nothing, the release goes back once.
    down(cx, NavigationDirection::Back, over_list);
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert_eq!(at(cx), Some(p(r"C:\c")), "a press alone doesn't navigate");
    up(cx, NavigationDirection::Back, over_list, 1);
    wait_until(cx, &view, "back to b", loaded(r"C:\b"));
    assert_eq!(at(cx), Some(p(r"C:\b")), "the release goes back, once");

    // Beside the list (the sidebar): the same.
    down(cx, NavigationDirection::Back, beside);
    assert_eq!(at(cx), Some(p(r"C:\b")), "a press alone doesn't navigate");
    up(cx, NavigationDirection::Back, beside, 1);
    wait_until(cx, &view, "back to a", loaded(r"C:\a"));
    assert_eq!(at(cx), Some(p(r"C:\a")), "the release goes back, once");
    down(cx, NavigationDirection::Forward, beside);
    assert_eq!(at(cx), Some(p(r"C:\a")), "a press alone doesn't navigate");
    up(cx, NavigationDirection::Forward, beside, 1);
    wait_until(cx, &view, "forward to b", loaded(r"C:\b"));
    assert_eq!(at(cx), Some(p(r"C:\b")), "the release goes forward, once");

    // A release that went to another window is a cancel (no click), not a navigation.
    let nowhere = point(px(-100_000.), px(-100_000.));
    up(cx, NavigationDirection::Back, nowhere, 0);
    up(cx, NavigationDirection::Forward, nowhere, 0);
    assert_eq!(
        at(cx),
        Some(p(r"C:\b")),
        "a cancelled press doesn't navigate"
    );
}

/// Precision touchpad phases control when a swipe commits. Mouse wheel messages are separate.
#[gpui::test]
fn touchpad_swipes_go_back_and_forward(cx: &mut TestAppContext) {
    use gpui::{ScrollDelta, ScrollEvent, ScrollSource, TouchPhase, point, px};
    let fs = FakeFs::new();
    for dir in [r"C:\a", r"C:\b", r"C:\c"] {
        fs.insert_many(dir, 1);
    }
    let (ws, cx) = setup_workspace(cx, fs, r"C:\a");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "a", loaded(r"C:\a"));
    for path in [r"C:\b", r"C:\c"] {
        view.update(cx, |e, cx| e.navigate(p(path), NavKind::New, cx));
        wait_until(cx, &view, path, loaded(path));
    }
    let position = cx.debug_bounds("file-list").unwrap().center();
    let send = |cx: &mut VisualTestContext, phase, x, source| {
        cx.simulate_event(ScrollEvent {
            position,
            delta: ScrollDelta::Pixels(point(px(x), px(0.))),
            touch_phase: phase,
            source,
            ..ScrollEvent::default()
        });
        cx.run_until_parked();
    };
    let finger = ScrollSource::PrecisionTouchpad;
    send(cx, TouchPhase::Started, -100., finger);
    assert!(cx.debug_bounds("swipe-preview").is_none());
    assert!(cx.debug_bounds("swipe-armed").is_none());
    send(cx, TouchPhase::Moved, 165., finger);
    assert!(cx.debug_bounds("swipe-preview").is_some());
    send(cx, TouchPhase::Moved, -100., finger);
    assert!(cx.debug_bounds("swipe-preview").is_none());
    assert!(cx.debug_bounds("swipe-armed").is_none());
    send(cx, TouchPhase::Ended, 0., finger);
    let at = |cx: &mut VisualTestContext| {
        view.update(cx, |e, _| e.display_path().map(Path::to_path_buf))
    };
    send(cx, TouchPhase::Started, 10., finger);
    send(cx, TouchPhase::Ended, 0., finger);
    assert_eq!(at(cx), Some(p(r"C:\c")), "a short swipe stays in place");

    send(cx, TouchPhase::Started, 10., finger);
    send(cx, TouchPhase::Moved, 100., finger);
    assert_eq!(
        at(cx),
        Some(p(r"C:\c")),
        "crossing the threshold does not navigate yet"
    );
    assert!(cx.debug_bounds("swipe-armed").is_some());
    send(cx, TouchPhase::Moved, -20., finger);
    assert!(cx.debug_bounds("swipe-preview").is_some());
    send(cx, TouchPhase::Ended, 0., finger);
    assert_eq!(at(cx), Some(p(r"C:\c")), "pulling back disarms the swipe");

    send(cx, TouchPhase::Started, 10., finger);
    send(cx, TouchPhase::Moved, 100., finger);
    send(cx, TouchPhase::Ended, 0., finger);
    wait_until(cx, &view, "right swipe goes back", loaded(r"C:\b"));
    send(
        cx,
        TouchPhase::Moved,
        200.,
        ScrollSource::PrecisionTouchpadMomentum,
    );
    assert_eq!(
        at(cx),
        Some(p(r"C:\b")),
        "inertia cannot go back a second time"
    );

    send(cx, TouchPhase::Started, -120., finger);
    send(cx, TouchPhase::Ended, 0., finger);
    wait_until(cx, &view, "left swipe goes forward", loaded(r"C:\c"));

    cx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Lines(point(20., 0.)),
        ..ScrollEvent::default()
    });
    assert_eq!(
        at(cx),
        Some(p(r"C:\c")),
        "the tilted mouse wheel does not navigate"
    );
    cx.update(|_, cx| {
        crate::settings::SettingsStore::global(cx).update(cx, |s, _| s.settings.swipe_nav = false);
    });
    send(cx, TouchPhase::Started, 120., finger);
    send(cx, TouchPhase::Ended, 0., finger);
    assert_eq!(at(cx), Some(p(r"C:\c")), "the setting is off");
}

/// Home where the tab starts, as when Iris takes File Explorer's Home over: nothing comes
/// before it in the history.
fn start_on_home(ws: &Entity<Workspace>, cx: &mut VisualTestContext) {
    ws.update_in(cx, |ws, window, cx| {
        ws.show_taken_over(iris_core::takeover::Target::Home, Vec::new(), window, cx);
    });
}

/// Opens `path` from its card on Home, as a screen reader's click on the card does. The folder
/// becomes the one favorite first, so Home has a card for it.
fn open_from_home(cx: &mut VisualTestContext, path: &Path) {
    let folder = path.to_path_buf();
    cx.update(|_, cx| {
        crate::settings::SettingsStore::global(cx).update(cx, |s, cx| {
            s.update(|st| st.favorites = Some(vec![folder]), cx);
        });
    });
    cx.run_until_parked();
    let name = path
        .file_name()
        .map_or_default(|n| n.to_string_lossy().into_owned());
    press_as(cx, "Button", &name);
}

/// #70: a folder opened from Home goes back to Home, like a browser. Home where the tab started
/// is as far back as it goes; Home opened over a folder goes back to that folder.
#[gpui::test]
fn back_from_a_folder_opened_from_home_returns_to_home(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton, MouseUpEvent, NavigationDirection, point, px};
    let fs = FakeFs::new();
    for dir in [r"C:\Users\me", r"C:\Users\me\Desktop", r"C:\work"] {
        fs.insert_many(dir, 1);
    }
    let (ws, cx) = setup_workspace(cx, fs, r"C:\Users\me");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "profile", loaded(r"C:\Users\me"));
    let page = shown_page;
    let at = |cx: &mut VisualTestContext| {
        view.update(cx, |e, _| e.current_path().map(Path::to_path_buf))
    };
    let back = |cx: &mut VisualTestContext| {
        // Over the sidebar, as with Home showing there is no list to press over.
        cx.simulate_event(MouseUpEvent {
            button: MouseButton::Navigate(NavigationDirection::Back),
            position: point(px(8.), px(300.)),
            modifiers: Modifiers::none(),
            click_count: 1,
        });
        cx.run_until_parked();
    };
    let home = t!("home.title").into_owned();

    // The reporter's steps: Home at startup, Desktop from Home, then back twice.
    start_on_home(&ws, cx);
    open_from_home(cx, &p(r"C:\Users\me\Desktop"));
    wait_until(cx, &view, "desktop", loaded(r"C:\Users\me\Desktop"));
    assert_eq!(page(cx), None);
    back(cx);
    assert_eq!(
        page(cx).as_deref(),
        Some(home.as_str()),
        "back from Desktop shows Home"
    );
    back(cx);
    assert_eq!(
        page(cx).as_deref(),
        Some(home.as_str()),
        "Home is where the tab started"
    );

    // Home opened over a folder: back from the folder opened from it shows Home, and back
    // again closes Home on the folder it was opened from.
    open_from_home(cx, &p(r"C:\work"));
    wait_until(cx, &view, "work", loaded(r"C:\work"));
    open_home(cx, false);
    open_from_home(cx, &p(r"C:\Users\me\Desktop"));
    wait_until(cx, &view, "desktop again", loaded(r"C:\Users\me\Desktop"));
    back(cx);
    assert_eq!(page(cx).as_deref(), Some(home.as_str()));
    back(cx);
    wait_until(cx, &view, "work", loaded(r"C:\work"));
    assert_eq!(
        page(cx),
        None,
        "back from Home shows the folder it was opened from"
    );
    assert_eq!(at(cx), Some(p(r"C:\work")));
}

/// Mouse Back or Forward over the sidebar, where no list takes it.
fn mouse_step(cx: &mut VisualTestContext, back: bool) {
    use gpui::{Modifiers, MouseButton, MouseUpEvent, NavigationDirection, point, px};
    cx.simulate_event(MouseUpEvent {
        button: MouseButton::Navigate(if back {
            NavigationDirection::Back
        } else {
            NavigationDirection::Forward
        }),
        position: point(px(8.), px(300.)),
        modifiers: Modifiers::none(),
        click_count: 1,
    });
    cx.run_until_parked();
}

/// #490: Home is a step of the history like a folder, in both directions: folder, Home, Desktop
/// goes back to Home, then the folder, and forward to Home before Desktop.
#[gpui::test]
fn back_and_forward_step_through_home(cx: &mut TestAppContext) {
    let fs = folders(&[r"C:\t499", r"C:\Users\me\Desktop"]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\t499");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "t499", loaded(r"C:\t499"));
    let page = shown_page;
    let at = |cx: &mut VisualTestContext| {
        view.update(cx, |e, _| e.current_path().map(Path::to_path_buf))
    };
    let home = t!("home.title").into_owned();

    open_home(cx, false);
    open_from_home(cx, &p(r"C:\Users\me\Desktop"));
    wait_until(cx, &view, "desktop", loaded(r"C:\Users\me\Desktop"));
    assert_eq!(page(cx), None);

    mouse_step(cx, true);
    assert_eq!(page(cx).as_deref(), Some(home.as_str()), "back to Home");
    mouse_step(cx, true);
    wait_until(cx, &view, "t499 again", loaded(r"C:\t499"));
    assert_eq!(page(cx), None, "back from Home to t499");
    assert_eq!(at(cx), Some(p(r"C:\t499")));
    assert!(
        !view.update(cx, |e, _| e.can_go(true)),
        "nothing before t499"
    );

    mouse_step(cx, false);
    assert_eq!(page(cx).as_deref(), Some(home.as_str()), "forward to Home");
    mouse_step(cx, false);
    wait_until(cx, &view, "desktop again", loaded(r"C:\Users\me\Desktop"));
    assert_eq!(page(cx), None, "forward from Home to Desktop");
    assert!(!view.update(cx, |e, _| e.can_go(false)));
}

/// #490: so is the Recycle Bin. A path typed in the path bar while it shows leaves it, and Back and
/// Forward go through it.
#[gpui::test]
fn back_and_forward_step_through_the_recycle_bin(cx: &mut TestAppContext) {
    let fs = folders(&[r"C:\t499", r"C:\t010\rc2"]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\t499");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "t499", loaded(r"C:\t499"));
    let page = shown_page;
    let at = |cx: &mut VisualTestContext| {
        view.update(cx, |e, _| e.current_path().map(Path::to_path_buf))
    };
    let bin = t!("recycle.title").into_owned();

    open_recycle(cx);
    assert_eq!(page(cx).as_deref(), Some(bin.as_str()));
    go(&view, cx, r"C:\t010\rc2");
    assert_eq!(page(cx), None, "the path bar left the Recycle Bin");

    mouse_step(cx, true);
    assert_eq!(page(cx).as_deref(), Some(bin.as_str()), "back to the bin");
    mouse_step(cx, true);
    wait_until(cx, &view, "t499 again", loaded(r"C:\t499"));
    assert_eq!(page(cx), None);
    assert_eq!(at(cx), Some(p(r"C:\t499")));

    mouse_step(cx, false);
    assert_eq!(
        page(cx).as_deref(),
        Some(bin.as_str()),
        "forward to the bin"
    );
    mouse_step(cx, false);
    wait_until(cx, &view, "rc2", loaded(r"C:\t010\rc2"));
    assert_eq!(page(cx), None);
}

/// #490: the history menu lists Home and the Recycle Bin, and a jump to one (or past one) lands
/// in the same place as stepping there.
#[gpui::test]
fn history_menu_jumps_to_and_over_pages(cx: &mut TestAppContext) {
    let fs = folders(&[r"C:\t", r"C:\me\Desktop", r"C:\x", r"C:\y"]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\t");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "t", loaded(r"C:\t"));
    let home = t!("home.title").into_owned();
    open_home(cx, false);
    open_from_home(cx, &p(r"C:\me\Desktop"));
    wait_until(cx, &view, "desktop", loaded(r"C:\me\Desktop"));
    go(&view, cx, r"C:\x");
    go(&view, cx, r"C:\y");
    assert_eq!(
        open_history_menu(&ws, &view, cx, true),
        Some(vec!["x".into(), "Desktop".into(), home.clone(), "t".into()])
    );
    // Jump to Home: the folders passed over wait on the forward side.
    pick_menu_row(cx, 2);
    assert_eq!(shown_page(cx), Some(home.clone()));
    assert_eq!(
        open_history_menu(&ws, &view, cx, false),
        Some(vec!["Desktop".into(), "x".into(), "y".into()])
    );
    // On to the folder under it, then back past Home to t.
    let forward = forward_menu_index(&ws, cx, 0);
    pick_menu_row(cx, forward);
    wait_until(cx, &view, "desktop again", loaded(r"C:\me\Desktop"));
    assert_eq!(shown_page(cx), None);
    assert_eq!(
        open_history_menu(&ws, &view, cx, true),
        Some(vec![home.clone(), "t".into()])
    );
    pick_menu_row(cx, 1);
    wait_until(cx, &view, "t again", loaded(r"C:\t"));
    assert_eq!(
        open_history_menu(&ws, &view, cx, false),
        Some(vec![home, "Desktop".into(), "x".into(), "y".into()])
    );
}

/// Alt+Left or Alt+Right, as typed.
fn key_step(cx: &mut VisualTestContext, back: bool) {
    cx.simulate_keystrokes(if back { "alt-left" } else { "alt-right" });
    cx.run_until_parked();
}

/// A click on the Back or Forward button of the toolbar.
fn click_nav_button(cx: &mut VisualTestContext, back: bool) {
    use gpui::Modifiers;
    if !back {
        key_step(cx, false);
        return;
    }
    let id = "back";
    let bounds = cx
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("{id} should be drawn"));
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
}

/// #490, with the keyboard: Alt+Left and Alt+Right go through Home both ways, also once the page
/// gave way to the folder under it (the list has the keys again).
#[gpui::test]
fn alt_left_and_right_step_through_home(cx: &mut TestAppContext) {
    let fs = folders(&[r"C:\t499", r"C:\Users\me\Desktop"]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\t499");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "t499", loaded(r"C:\t499"));
    let page = shown_page;
    let home = t!("home.title").into_owned();
    open_home(cx, false);
    open_from_home(cx, &p(r"C:\Users\me\Desktop"));
    wait_until(cx, &view, "desktop", loaded(r"C:\Users\me\Desktop"));

    key_step(cx, true);
    assert_eq!(page(cx).as_deref(), Some(home.as_str()), "back to Home");
    key_step(cx, true);
    wait_until(cx, &view, "t499 again", loaded(r"C:\t499"));
    assert_eq!(page(cx), None);
    {
        use gpui::Focusable;
        let list = view.read_with(cx, Explorer::focus_handle);
        assert!(
            cx.update(|window, _| list.is_focused(window)),
            "the list has the keyboard again after the page gave way"
        );
    }
    key_step(cx, false);
    assert_eq!(page(cx).as_deref(), Some(home.as_str()), "forward to Home");
    key_step(cx, false);
    wait_until(cx, &view, "desktop again", loaded(r"C:\Users\me\Desktop"));
    assert_eq!(page(cx), None);
}

/// #490, with the keyboard, through the Recycle Bin.
#[gpui::test]
fn alt_left_and_right_step_through_the_recycle_bin(cx: &mut TestAppContext) {
    let fs = folders(&[r"C:\t499", r"C:\t010\rc2"]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\t499");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "t499", loaded(r"C:\t499"));
    let page = shown_page;
    let bin = t!("recycle.title").into_owned();
    open_recycle(cx);
    go(&view, cx, r"C:\t010\rc2");

    key_step(cx, true);
    assert_eq!(page(cx).as_deref(), Some(bin.as_str()), "back to the bin");
    key_step(cx, true);
    wait_until(cx, &view, "t499 again", loaded(r"C:\t499"));
    assert_eq!(page(cx), None);
    key_step(cx, false);
    assert_eq!(
        page(cx).as_deref(),
        Some(bin.as_str()),
        "forward to the bin"
    );
    key_step(cx, false);
    wait_until(cx, &view, "rc2", loaded(r"C:\t010\rc2"));
    assert_eq!(page(cx), None);
}

/// #490, with the toolbar buttons: the same steps as the mouse and the keys.
#[gpui::test]
fn toolbar_back_and_forward_step_through_home(cx: &mut TestAppContext) {
    let fs = folders(&[r"C:\t499", r"C:\Users\me\Desktop"]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\t499");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "t499", loaded(r"C:\t499"));
    let page = shown_page;
    let home = t!("home.title").into_owned();
    open_home(cx, false);
    open_from_home(cx, &p(r"C:\Users\me\Desktop"));
    wait_until(cx, &view, "desktop", loaded(r"C:\Users\me\Desktop"));

    click_nav_button(cx, true);
    assert_eq!(page(cx).as_deref(), Some(home.as_str()), "back to Home");
    click_nav_button(cx, true);
    wait_until(cx, &view, "t499 again", loaded(r"C:\t499"));
    assert_eq!(page(cx), None);
    click_nav_button(cx, false);
    assert_eq!(page(cx).as_deref(), Some(home.as_str()), "forward to Home");
    click_nav_button(cx, false);
    wait_until(cx, &view, "desktop again", loaded(r"C:\Users\me\Desktop"));
    assert_eq!(page(cx), None);
}

/// A few frames, so the workspace has noticed a page that closed.
fn settle(cx: &mut VisualTestContext) {
    for _ in 0..3 {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }
}

/// #490: closing Home (its button, Esc, Settings) over the folder it was opened from is a step
/// back: Forward opens it again, and Back from there is the folder.
#[gpui::test]
fn closing_a_page_onto_the_folder_it_came_from_is_back(cx: &mut TestAppContext) {
    let fs = folders(&[r"C:\a", r"C:\b"]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\a");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "a", loaded(r"C:\a"));
    go(&view, cx, r"C:\b");
    let home = t!("home.title").into_owned();
    let page = shown_page;

    open_home(cx, false);
    // Home's Back button: with the folder behind it, a step back.
    click_nav_button(cx, true);
    settle(cx);
    assert_eq!(page(cx), None);
    assert!(
        view.update(cx, |e, _| e.can_go(true)),
        "a is still behind b"
    );
    assert!(view.update(cx, |e, _| e.can_go(false)), "Home is ahead");

    click_nav_button(cx, false);
    assert_eq!(
        page(cx).as_deref(),
        Some(home.as_str()),
        "forward reopens Home"
    );
    let center = cx
        .debug_bounds("home-folders-column")
        .expect("Home shown")
        .center();
    cx.simulate_mouse_down(
        center,
        gpui::MouseButton::Navigate(gpui::NavigationDirection::Back),
        gpui::Modifiers::none(),
    );
    cx.simulate_event(gpui::MouseUpEvent {
        button: gpui::MouseButton::Navigate(gpui::NavigationDirection::Back),
        position: center,
        modifiers: gpui::Modifiers::none(),
        click_count: 1,
    });
    cx.run_until_parked();
    assert_eq!(page(cx), None);
    assert_eq!(
        view.update(cx, |e, _| e.current_path().map(Path::to_path_buf)),
        Some(p(r"C:\b"))
    );
}

/// #490: Back or Forward on a pane that isn't the active one, onto a page, makes it the active
/// pane and shows the page there.
#[gpui::test]
fn back_to_a_page_from_the_other_side_of_a_split_shows_it_there(cx: &mut TestAppContext) {
    let fs = folders(&[r"C:\a", r"C:\b", r"C:\c"]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\a");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "a", loaded(r"C:\a"));
    let (left, right) = split_to(&ws, cx, r"C:\b");
    let active = |cx: &mut VisualTestContext| ws.update(cx, |ws, _| ws.active_view().entity_id());

    // Home over the left side, then a folder from it: the left side's history has Home.
    left.update(cx, |_, cx| cx.emit(ExplorerEvent::Activated));
    cx.run_until_parked();
    open_home(cx, false);
    open_from_home(cx, &p(r"C:\c"));
    wait_until(cx, &left, "c", loaded(r"C:\c"));
    right.update(cx, |_, cx| cx.emit(ExplorerEvent::Activated));
    cx.run_until_parked();
    assert_eq!(active(cx), right.entity_id());

    cx.update(|window, cx| {
        left.update(cx, |e, cx| e.go_back(&crate::explorer::GoBack, window, cx));
    });
    cx.run_until_parked();
    assert_eq!(active(cx), left.entity_id(), "the left side came forward");
    // The split tab is named after both sides ("Home | b"): the left one shows Home.
    let names = tab_names(cx);
    assert_eq!(
        names.first().and_then(|n| n.split(" | ").next()),
        Some(&*t!("home.title")),
        "{names:?}"
    );
}

/// Home opened in one side of a split tab takes only that side: the folder in the other side is
/// still drawn beside it (#1031). It used to cover the whole tab.
#[gpui::test]
fn home_in_a_split_tab_takes_only_its_side(cx: &mut TestAppContext) {
    let fs = folders(&[r"C:\a", r"C:\b"]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\a");
    cx.simulate_resize(gpui::size(gpui::px(1700.), gpui::px(900.)));
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "a", loaded(r"C:\a"));
    let (left, right) = split_to(&ws, cx, r"C:\b");
    left.update(cx, |_, cx| cx.emit(ExplorerEvent::Activated));
    cx.run_until_parked();

    open_home(cx, false);
    cx.run_until_parked();
    // The split tab is named after both sides ("Home | b"): the left one shows Home.
    let names = tab_names(cx);
    assert_eq!(
        names.first().and_then(|n| n.split(" | ").next()),
        Some(&*t!("home.title")),
        "{names:?}"
    );
    let list = cx
        .debug_bounds("file-list")
        .expect("the right side's folder is drawn");
    assert!(
        list.origin.x > gpui::px(850.),
        "the folder drawn is the right side's: {list:?}"
    );

    // Home from the other side opens there too: the Home the left side shows is in this tab
    // already, so going to it did nothing (#1031).
    right.update(cx, |_, cx| cx.emit(ExplorerEvent::Activated));
    cx.run_until_parked();
    open_home(cx, false);
    cx.run_until_parked();
    let home = t!("home.title").into_owned();
    assert_eq!(
        tab_names(cx).first().cloned(),
        Some(format!("{home} | {home}")),
        "both sides show Home"
    );
}

/// #490: Home where the tab starts has nothing before it, so Back stops there.
#[gpui::test]
fn back_stops_at_home_where_the_tab_starts(cx: &mut TestAppContext) {
    let fs = folders(&[r"C:\t", r"C:\me\Desktop"]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\t");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "t", loaded(r"C:\t"));
    start_on_home(&ws, cx);
    assert!(!view.update(cx, |e, _| e.can_go(true)));
    mouse_step(cx, true);
    assert_eq!(shown_page(cx), Some(t!("home.title").into_owned()));
    assert_eq!(
        view.update(cx, |e, _| e.current_path().map(Path::to_path_buf)),
        Some(p(r"C:\t"))
    );
}

/// Tab A goes a → b; a new tab B opens at c and goes to d. Returns the two list views.
fn two_tabs_with_history(
    ws: &Entity<Workspace>,
    cx: &mut VisualTestContext,
) -> (Entity<Explorer>, Entity<Explorer>) {
    let a = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &a, "a", loaded(r"C:\a"));
    a.update(cx, |e, cx| e.navigate(p(r"C:\b"), NavKind::New, cx));
    wait_until(cx, &a, "b", loaded(r"C:\b"));
    open_tabs(ws, cx, &[r"C:\c"]);
    let b = ws.update(cx, |ws, _| ws.active_view().clone());
    b.update(cx, |e, cx| e.navigate(p(r"C:\d"), NavKind::New, cx));
    wait_until(cx, &b, "d", loaded(r"C:\d"));
    cx.run_until_parked();
    (a, b)
}

fn four_folders() -> Arc<FakeFs> {
    let fs = FakeFs::new();
    for dir in [r"C:\a", r"C:\b", r"C:\c", r"C:\d"] {
        fs.insert_many(dir, 1);
    }
    fs
}

#[gpui::test]
fn back_crosses_tabs_in_the_order_you_went_and_forward_retraces_it(cx: &mut TestAppContext) {
    let (ws, cx) = setup_workspace(cx, four_folders(), r"C:\a");
    let (a, b) = two_tabs_with_history(&ws, cx);
    let step = |cx: &mut VisualTestContext, keys: &str| {
        cx.simulate_keystrokes(keys);
        cx.run_until_parked();
    };

    step(cx, "alt-left");
    wait_until(cx, &b, "B back to c", loaded(r"C:\c"));
    assert_eq!(active(&ws, cx), 1, "still in tab B");
    // B is at its first folder: back returns to tab A as it was left.
    step(cx, "alt-left");
    assert_eq!(active(&ws, cx), 0);
    assert_eq!(
        a.update(cx, |e, _| e.current_path().map(Path::to_path_buf)),
        Some(p(r"C:\b"))
    );
    step(cx, "alt-left");
    wait_until(cx, &a, "A back to a", loaded(r"C:\a"));

    step(cx, "alt-right");
    wait_until(cx, &a, "A forward to b", loaded(r"C:\b"));
    step(cx, "alt-right");
    assert_eq!(active(&ws, cx), 1, "forward goes back into tab B");
    step(cx, "alt-right");
    wait_until(cx, &b, "B forward to d", loaded(r"C:\d"));
}

#[gpui::test]
fn within_the_current_tab_back_stays_in_the_tab(cx: &mut TestAppContext) {
    let (ws, cx) = setup_workspace(cx, four_folders(), r"C:\a");
    cx.update(|_, cx| {
        crate::settings::SettingsStore::global(cx).update(cx, |s, cx| {
            s.update(|st| st.nav_scope = crate::settings::NavScope::WithinTab, cx);
        });
    });
    let (_, b) = two_tabs_with_history(&ws, cx);
    cx.simulate_keystrokes("alt-left");
    wait_until(cx, &b, "B back to c", loaded(r"C:\c"));
    cx.simulate_keystrokes("alt-left");
    cx.run_until_parked();
    assert_eq!(active(&ws, cx), 1, "nothing left in this tab: stays");
    assert_eq!(
        b.update(cx, |e, _| e.current_path().map(Path::to_path_buf)),
        Some(p(r"C:\c"))
    );
}

/// Folder keys on Home (#77): Home yields to the folder under it, in the same tab, and the key
/// acts there.
#[gpui::test]
fn folder_keys_work_on_home(cx: &mut TestAppContext) {
    use crate::explorer::scope::Scope;
    let fs = FakeFs::new();
    fs.insert_many(r"C:\t", 1);
    fs.insert_many(r"C:\t\sub", 1);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\t\sub");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(r"C:\t\sub"));
    let home = Some(rust_i18n::t!("home.title").into_owned());
    let open_home = |cx: &mut VisualTestContext| {
        super::open_home(cx, false);
        assert_eq!(shown_page(cx), home);
    };

    open_home(cx);
    cx.simulate_keystrokes("ctrl-k");
    cx.run_until_parked();
    assert_eq!(shown_page(cx), home);
    assert!(super::search::in_search_box(cx));
    cx.simulate_input("report");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(shown_page(cx), None);
    assert_eq!(
        ws.update(cx, |ws, _| ws.tab_views().count()),
        1,
        "the tab stays"
    );
    view.update(cx, |v, _| assert_eq!(v.scope(), Scope::All));
    assert_eq!(view.update(cx, |v, _| v.query.clone()), "report");

    cx.simulate_keystrokes("escape");
    open_home(cx);
    cx.simulate_keystrokes("alt-up");
    wait_until(cx, &view, "up", loaded(r"C:\t"));
    assert_eq!(shown_page(cx), None);

    // Ctrl+K keeps the search inside Settings while the dialog is open.
    cx.simulate_keystrokes("escape");
    cx.dispatch_action(crate::workspace::OpenSettings);
    cx.run_until_parked();
    assert!(cx.debug_bounds("settings-dialog").is_some());
    assert_eq!(ws.update(cx, |ws, _| ws.tab_views().count()), 1);
    cx.simulate_keystrokes("ctrl-k");
    cx.run_until_parked();
    assert!(cx.debug_bounds("settings-search").is_some());
    close_settings(cx);
    assert_eq!(
        ws.update(cx, |ws, _| ws.tab_views().count()),
        1,
        "no stray tab"
    );
    let shown = ws.update(cx, |ws, _| ws.active_view().clone());
    assert_eq!(shown.entity_id(), view.entity_id());
}

/// Enter on a folder found from the search box opens it with the cursor in the list, as a click
/// does, not in the search box with its options open (#76).
#[gpui::test]
fn enter_on_a_found_folder_moves_to_the_list(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\t", vec![dir("needle"), file("other.txt", 1)]);
    fs.insert_many(r"C:\t\needle", 1);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\t");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(r"C:\t"));
    cx.simulate_keystrokes("ctrl-f");
    cx.simulate_input("needle");
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    wait_until_ticking(cx, &view, "found folder", |v| final_hits(v) == ["needle"]);
    cx.simulate_keystrokes("home enter");
    wait_until(cx, &view, "open", loaded(r"C:\t\needle"));
    assert!(!super::search::in_search_box(cx));
}

/// #98: Home (or Settings) over a folder is where the user is, so the sidebar doesn't also mark
/// the folder under it.
#[gpui::test]
fn a_page_over_a_folder_does_not_mark_the_folder_in_the_sidebar(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_many(r"C:\Users\me\Downloads", 1);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\Users\me\Downloads");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "downloads", loaded(r"C:\Users\me\Downloads"));
    // Downloads is the favorite row that marks the folder in the sidebar.
    cx.update(|_, cx| {
        crate::settings::SettingsStore::global(cx).update(cx, |s, cx| {
            s.update(
                |st| st.favorites = Some(vec![p(r"C:\Users\me\Downloads")]),
                cx,
            );
        });
    });
    screen::connect(cx);
    // The rows the sidebar marks as the current folder ("selected" for a screen reader).
    let here = |cx: &mut VisualTestContext| -> Vec<String> {
        screen::Screen::read(cx)
            .with_role("TreeItem")
            .filter(|n| n.selected() == Some(true))
            .map(|n| n.label().to_owned())
            .collect()
    };
    let downloads = vec!["Downloads".to_owned()];
    let none: Vec<String> = Vec::new();
    assert_eq!(here(cx), downloads);

    open_home(cx, false);
    assert_eq!(here(cx), none, "Home covers Downloads");
    cx.dispatch_action(crate::workspace::OpenSettings);
    assert_eq!(here(cx), none, "Settings covers Downloads");
    close_settings(cx);
    let home = t!("home.title").into_owned();
    assert_eq!(shown_page(cx), Some(home));
    assert_eq!(here(cx), none, "back on Home");
    // Back from Home: the folder it was opened over.
    click_nav_button(cx, true);
    assert_eq!(shown_page(cx), None);
    assert_eq!(
        here(cx),
        downloads,
        "the folder is marked again once nothing covers it"
    );

    // Clicking the folder under a page in the sidebar shows it: the page gives way, the tab
    // stays.
    open_home(cx, false);
    assert!(shown_page(cx).is_some());
    let tabs = tab_names(cx);
    click_drawn(cx, "sidebar Downloads");
    wait_until(
        cx,
        &view,
        "downloads again",
        loaded(r"C:\Users\me\Downloads"),
    );
    assert_eq!(shown_page(cx), None);
    assert_eq!(here(cx), downloads);
    assert_eq!(tab_names(cx).len(), tabs.len(), "the tab stays");
}

/// Closing Settings gives focus back to the active tab, even if the original tab closed.
#[gpui::test]
fn closing_settings_returns_focus_to_the_current_tab(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    for dir in [r"C:\a", r"C:\b"] {
        fs.insert_many(dir, 1);
    }
    let (ws, cx) = setup_workspace(cx, fs, r"C:\a");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "a", loaded(r"C:\a"));
    open_tabs(&ws, cx, &[r"C:\b"]);
    ws.update_in(cx, |ws, window, cx| ws.activate(0, window, cx));

    cx.dispatch_action(crate::workspace::OpenSettings);
    assert_eq!(active(&ws, cx), 0);
    cx.simulate_keystrokes("ctrl-w");
    cx.run_until_parked();
    assert!(cx.debug_bounds("settings-dialog").is_none());
    assert_eq!(active(&ws, cx), 0);
    assert_eq!(tab_names(cx).len(), 2);

    // The tab it came from was closed meanwhile: the next tab shows, as before.
    cx.dispatch_action(crate::workspace::OpenSettings);
    ws.update_in(cx, |ws, window, cx| ws.close_tab(0, window, cx));
    close_settings(cx);
    assert_eq!(tab_names(cx), ["b"]);
    assert_eq!(active(&ws, cx), 0);
}

/// #116: a window opened with no path after the settings were already read (a resident Iris, or
/// the read finishing before the window listens for it) still goes where Startup says, without
/// waiting for some later settings change to notice.
#[gpui::test]
fn a_new_window_follows_startup_when_settings_are_already_read(cx: &mut TestAppContext) {
    use crate::settings::{SettingsStore, StartLocation};
    let fs = FakeFs::new();
    for dir in [r"C:\Users\me", r"C:\last"] {
        fs.insert_many(dir, 1);
    }
    iris_core::fs::mark_ui_thread();
    rust_i18n::set_locale("en");
    cx.executor().allow_parking();
    cx.update(|cx| {
        crate::text_input::bind_keys(cx);
        crate::explorer::bind_keys(cx);
        crate::workspace::bind_keys(cx);
    });
    let home = t!("home.title").into_owned();
    for (start, expect_page, expect_folder) in [
        (StartLocation::HomePage, Some(home.clone()), r"C:\Users\me"),
        (StartLocation::LastFolder, None, r"C:\last"),
        // Last tabs, with other windows open: Home, not the tabs again or the profile (#178).
        (StartLocation::LastSession, Some(home), r"C:\Users\me"),
    ] {
        cx.update(|cx| {
            SettingsStore::global(cx).update(cx, |s, cx| {
                s.settings.start_location = start;
                s.last_session_folder = Some(p(r"C:\last"));
                s.mark_loaded(cx);
            });
        });
        let services = Services {
            fs: Arc::clone(&fs) as Arc<dyn iris_core::fs::Fs>,
            shell: Arc::new(FakeShell::default()),
            remotes: crate::remote_shell::test_remotes(),
        };
        let (ws, vcx) = cx.add_window_view(move |window, cx| {
            Workspace::new(
                services,
                p(r"C:\Users\me"),
                true,
                None,
                None,
                Instant::now(),
                window,
                cx,
            )
        });
        vcx.run_until_parked();
        let view = ws.update(vcx, |ws, _| ws.active_view().clone());
        wait_until(vcx, &view, expect_folder, loaded(expect_folder));
        assert_eq!(shown_page(vcx), expect_page, "{start:?}");
    }
}

/// Ctrl+B collapses the sidebar to a column of icons and back (#91); the setting keeps it.
#[gpui::test]
fn ctrl_b_collapses_the_sidebar(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_many(r"C:\a", 1);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\a");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(r"C:\a"));
    assert!(cx.debug_bounds("sidebar-rail").is_none());
    let expanded_width = cx.debug_bounds("sidebar-column").unwrap().size.width;

    cx.simulate_keystrokes("ctrl-b");
    cx.run_until_parked();
    assert!(settings(cx).sidebar_is_collapsed());
    assert_eq!(
        cx.debug_bounds("sidebar-column").unwrap().size.width,
        crate::theme::rail_w()
    );
    assert!(
        cx.debug_bounds("sidebar-rail").is_some(),
        "the column of icons shows"
    );

    cx.simulate_keystrokes("ctrl-b");
    cx.run_until_parked();
    assert!(!settings(cx).sidebar_is_collapsed());
    assert_eq!(
        cx.debug_bounds("sidebar-column").unwrap().size.width,
        expanded_width
    );
    assert!(cx.debug_bounds("sidebar-rail").is_none());
}

/// Ctrl+B changes the real sidebar width and leaves no floating copy.
#[gpui::test]
fn ctrl_b_slides_the_sidebar(cx: &mut TestAppContext) {
    crate::motion::force_for_test(true);
    let fs = FakeFs::new();
    fs.insert_many(r"C:", 1);
    let (ws, cx) = setup_workspace(cx, fs, r"C:");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(r"C:"));
    let width = |cx: &mut VisualTestContext| cx.debug_bounds("sidebar-column").unwrap().size.width;
    let frame = |cx: &mut VisualTestContext, ms| {
        cx.executor().advance_clock(Duration::from_millis(ms));
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    };
    let full = width(cx);
    let rail = crate::theme::rail_w();
    cx.simulate_keystrokes("ctrl-b");
    frame(cx, 50);
    assert!(settings(cx).sidebar_is_collapsed());
    let middle = width(cx);
    assert!(
        rail < middle && middle < full,
        "{rail:?} < {middle:?} < {full:?}"
    );
    assert!(cx.debug_bounds("sidebar-leaving").is_none());
    frame(cx, 150);
    assert_eq!(width(cx), rail);
    cx.simulate_keystrokes("ctrl-b");
    frame(cx, 50);
    let middle = width(cx);
    assert!(
        rail < middle && middle < full,
        "{rail:?} < {middle:?} < {full:?}"
    );
    frame(cx, 150);
    assert_eq!(width(cx), full);
    crate::motion::force_for_test(false);
}
fn change(cx: &mut VisualTestContext, f: impl FnOnce(&mut crate::settings::Settings) + 'static) {
    cx.update(|_, cx| {
        crate::settings::SettingsStore::global(cx).update(cx, |s, cx| s.update(f, cx));
    });
    cx.run_until_parked();
}

/// #122: collapsed, the column also has the pinned folders, the Recycle Bin, the Shelf and the
/// drives (as their letters).
#[gpui::test]
fn the_collapsed_sidebar_has_pins_and_drives(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_many(r"C:\a", 1);
    fs.insert_many(r"C:\work", 1);
    let shell = Arc::new(FakeShell::default());
    shell.extra_places.lock().push(crate::shell::Place {
        label: "Local Disk (C:)".into(),
        path: p(r"C:\"),
        kind: crate::shell::PlaceKind::Drive {
            remote: false,
            locked: false,
            space: None,
        },
    });
    let (ws, cx) = setup_workspace_with(cx, fs, shell, r"C:\a");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(r"C:\a"));
    change(cx, |st| {
        st.tab_layout = crate::settings::TabLayout::Horizontal;
        st.pinned = vec![p(r"C:\work")];
        st.recycle_pinned = true;
        st.sidebar_collapsed = true;
    });
    // debug_bounds takes static names.
    let wanted: Vec<&'static str> = [
        "rail work".to_owned(),
        format!("rail {}", t!("recycle.title")),
        format!("rail {}", t!("shelf.title")),
        "rail Local Disk (C:)".to_owned(),
    ]
    .into_iter()
    .map(|s| &*Box::leak(s.into_boxed_str()))
    .collect();
    let deadline = Instant::now() + Duration::from_secs(10);
    while wanted.iter().any(|s| cx.debug_bounds(s).is_none()) {
        assert!(Instant::now() < deadline, "missing in the rail");
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
    // The pinned folder opens here.
    let at = cx.debug_bounds("rail work").unwrap().center();
    cx.simulate_click(at, gpui::Modifiers::none());
    wait_until(cx, &view, "work", loaded(r"C:\work"));

    // #323: the hidden sections leave the column too. Home takes its button, Favorites the
    // tiles, the pinned folders and the Recycle Bin (#463), This PC the drives; the Shelf stays.
    let [_, bin, kept_shelf, letter] = wanted[..] else {
        unreachable!()
    };
    let home: &'static str = Box::leak(format!("rail {}", t!("home.title")).into_boxed_str());
    change(cx, |st| {
        st.favorites = Some(vec![p(r"C:\a")]);
        st.pinned = vec![p(r"C:\kept")];
    });
    let pin = "rail kept";
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let tile = "rail a";
    assert!(cx.debug_bounds(home).is_some(), "home in the rail");
    assert!(cx.debug_bounds(tile).is_some(), "the tile in the rail");
    change(cx, |st| {
        use crate::settings::SidebarSection as S;
        st.hidden_sections = vec![S::Home, S::Favorites, S::ThisPc];
    });
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    for gone in [home, tile, pin, bin, letter] {
        assert!(cx.debug_bounds(gone).is_none(), "{gone} is hidden");
    }
    assert!(cx.debug_bounds(kept_shelf).is_some(), "the Shelf stays");

    change(cx, |st| {
        st.hidden_sections = vec![crate::settings::SidebarSection::Home];
    });
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(cx.debug_bounds(home).is_none());
    for shown in [tile, pin, bin, letter, kept_shelf] {
        assert!(cx.debug_bounds(shown).is_some(), "{shown} is back");
    }
}

/// #122: resting the pointer on the collapsed column opens the full sidebar over the content; it
/// closes once the pointer moves past it, and a pass straight across opens nothing. Right click
/// turns it off.
#[gpui::test]
fn the_collapsed_sidebar_opens_while_the_pointer_rests_on_it(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_many(r"C:\a", 1);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\a");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(r"C:\a"));
    change(cx, |st| st.sidebar_collapsed = true);
    assert!(settings(cx).sidebar_peek, "on by default");
    let peek =
        |cx: &mut VisualTestContext| ws.update(cx, |ws, cx| ws.sidebar().read(cx).peek_open());
    let rail = cx.debug_bounds("sidebar-rail").unwrap().center();
    let content = gpui::point(crate::theme::sidebar_full_width() + gpui::px(200.), rail.y);
    let none = gpui::Modifiers::none();

    // Crossing the column without resting opens nothing.
    cx.simulate_mouse_move(rail, None, none);
    cx.executor().advance_clock(Duration::from_millis(100));
    cx.simulate_mouse_move(content, None, none);
    cx.executor().advance_clock(Duration::from_millis(500));
    cx.run_until_parked();
    assert!(!peek(cx));

    // Moving over it keeps it from opening: the rest starts over with each move.
    cx.simulate_mouse_move(rail, None, none);
    for step in 1..=4 {
        cx.executor().advance_clock(Duration::from_millis(20));
        let nudge = gpui::point(gpui::px(0.), gpui::px(step as f32));
        cx.simulate_mouse_move(rail + nudge, None, none);
    }
    cx.run_until_parked();
    assert!(!peek(cx), "never still long enough");
    // A click is a pick, not a rest.
    cx.simulate_mouse_down(rail, gpui::MouseButton::Left, none);
    cx.simulate_mouse_up(rail, gpui::MouseButton::Left, none);
    cx.executor().advance_clock(Duration::from_millis(700));
    cx.run_until_parked();
    assert!(!peek(cx), "clicked, not rested");

    // Resting, still, opens it over the content.
    cx.simulate_mouse_move(rail + gpui::point(gpui::px(0.), gpui::px(8.)), None, none);
    cx.executor().advance_clock(Duration::from_millis(600));
    cx.run_until_parked();
    assert!(peek(cx));
    assert!(cx.debug_bounds("sidebar-peek").is_some());
    assert!(
        settings(cx).sidebar_is_collapsed(),
        "only shown, not expanded"
    );

    // Moving within it keeps it; leaving closes it.
    let peek_right = cx.debug_bounds("sidebar-peek").unwrap().right();
    cx.simulate_mouse_move(gpui::point(peek_right - gpui::px(20.), rail.y), None, none);
    cx.executor().advance_clock(Duration::from_millis(400));
    cx.run_until_parked();
    assert!(peek(cx));
    // Out and straight back over it: stays open.
    cx.simulate_mouse_move(content, None, none);
    cx.executor().advance_clock(Duration::from_millis(30));
    cx.simulate_mouse_move(gpui::point(peek_right - gpui::px(20.), rail.y), None, none);
    cx.executor().advance_clock(Duration::from_millis(400));
    cx.run_until_parked();
    assert!(peek(cx), "came back before it closed");
    cx.simulate_mouse_move(content, None, none);
    cx.executor().advance_clock(Duration::from_millis(300));
    cx.run_until_parked();
    assert!(!peek(cx));
    assert!(cx.debug_bounds("sidebar-peek").is_none());

    // Off: resting does nothing.
    change(cx, |st| st.sidebar_peek = false);
    cx.simulate_mouse_move(rail, None, none);
    cx.executor().advance_clock(Duration::from_millis(400));
    cx.run_until_parked();
    assert!(!peek(cx));
}

/// A tab in the background keeps following its folder (its watcher sleeps until a change instead
/// of polling): switching back shows what changed meanwhile, without a relist.
#[gpui::test]
fn background_tab_is_current_when_switched_back(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_many(r"C:\a", 2);
    fs.insert_many(r"C:\b", 1);
    let (ws, cx) = setup_workspace(cx, Arc::clone(&fs), r"C:\a");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "load", loaded(r"C:\a"));
    open_tabs(&ws, cx, &[r"C:\b"]);
    assert_eq!(active(&ws, cx), 1);
    let a = Path::new(r"C:\a");
    let deadline = Instant::now() + Duration::from_secs(20);
    while fs.watcher_count(a) == 0 {
        assert!(Instant::now() < deadline, "watcher did not start");
        std::thread::sleep(Duration::from_millis(5));
    }
    let reads = fs.read_dir_calls();
    fs.add_file(a, "while-away.txt", 1);
    fs.remove(a, "file_000000.txt");
    fs.emit_changed(a, &["while-away.txt", "file_000000.txt"]);
    wait_until(cx, &first, "background tab updated", |v| {
        names(v) == ["file_000001.txt", "while-away.txt"]
    });
    cx.simulate_keystrokes("ctrl-1");
    cx.run_until_parked();
    assert_eq!(active(&ws, cx), 0);
    assert_eq!(
        first.update(cx, |v, _| names(v)),
        ["file_000001.txt", "while-away.txt"]
    );
    assert_eq!(fs.read_dir_calls(), reads, "no relist needed");
}

/// A sidebar with eight drives and `tabs` tabs, in a window `height` tall.
fn sidebar_with_tabs(
    cx: &mut TestAppContext,
    tabs: usize,
    height: f32,
) -> (Entity<Workspace>, &mut VisualTestContext) {
    let fs = FakeFs::new();
    let paths: Vec<String> = (0..tabs).map(|i| format!(r"C:\t{i}")).collect();
    for path in &paths {
        fs.insert_many(path, 1);
    }
    let shell = Arc::new(FakeShell::default());
    shell
        .extra_places
        .lock()
        .extend((b'D'..=b'K').map(|letter| crate::shell::Place {
            label: format!("Disk ({}:)", letter as char),
            path: PathBuf::from(format!(r"{}:\", letter as char)),
            kind: crate::shell::PlaceKind::Drive {
                remote: false,
                locked: false,
                space: None,
            },
        }));
    let (ws, cx) = setup_workspace_with(cx, fs, shell, &paths[0]);
    change(cx, |st| {
        st.tab_layout = crate::settings::TabLayout::Vertical;
    });
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(&paths[0]));
    let rest: Vec<&str> = paths[1..].iter().map(String::as_str).collect();
    open_tabs(&ws, cx, &rest);
    // The first tab active, so the list starts at the top (the active tab is scrolled to).
    ws.update_in(cx, |ws, window, cx| ws.activate(0, window, cx));
    cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(height)));
    for _ in 0..3 {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }
    (ws, cx)
}

/// Shown in the vertical tab list: tab `ix` is drawn and its bottom inside the list.
fn tab_shown(cx: &mut VisualTestContext, ix: usize) -> bool {
    let id: &'static str = Box::leak(format!("tab-{ix}").into_boxed_str());
    let list = cx.debug_bounds("fusion-tab-list").unwrap();
    cx.debug_bounds(id)
        .is_some_and(|b| b.top() >= list.top() && b.bottom() <= list.bottom() + gpui::px(1.))
}

/// Many tabs don't squeeze the places (This PC, drives) above them: the tab list gives way
/// first and scrolls.
#[gpui::test]
fn many_tabs_leave_the_places_alone(cx: &mut TestAppContext) {
    let (ws, cx) = sidebar_with_tabs(cx, 20, 1000.);
    // The folded locations have their own scrolling region below the tabs.
    let tabs = cx.debug_bounds("fusion-tab-list").unwrap();
    let places = cx.debug_bounds("more-locations").unwrap();
    assert!(
        tabs.bottom() <= places.top() + gpui::px(1.),
        "{tabs:?} {places:?}"
    );
    assert!(ws.update(cx, |ws, cx| ws.sidebar().read(cx).tabs_scroll().0) > gpui::px(0.));
    assert!(tab_shown(cx, 0) && tab_shown(cx, 2), "the first tabs show");
    assert!(!tab_shown(cx, 19), "the rest scroll");
}

/// A short window: the tabs give way down to three, then the places shrink too and scroll.
#[gpui::test]
fn a_short_window_keeps_three_tabs_then_shrinks_the_places(cx: &mut TestAppContext) {
    let (ws, cx) = sidebar_with_tabs(cx, 20, 520.);
    assert!(ws.update(cx, |ws, cx| ws.sidebar().read(cx).places_overflow()) > gpui::px(0.));
    for ix in 0..3 {
        assert!(tab_shown(cx, ix), "tab {ix} shows");
    }
}

/// Few tabs: nothing scrolls and nothing is cut.
#[gpui::test]
fn few_tabs_and_room_to_spare_scroll_nothing(cx: &mut TestAppContext) {
    let (ws, cx) = sidebar_with_tabs(cx, 3, 1000.);
    // The folded locations have their own scrolling region below the tabs.
    let tabs = cx.debug_bounds("fusion-tab-list").unwrap();
    let places = cx.debug_bounds("more-locations").unwrap();
    assert!(
        tabs.bottom() <= places.top() + gpui::px(1.),
        "{tabs:?} {places:?}"
    );
    assert!(ws.update(cx, |ws, cx| ws.sidebar().read(cx).tabs_scroll().0) < gpui::px(1.));
    for ix in 0..3 {
        assert!(tab_shown(cx, ix), "tab {ix} shows");
    }
}

/// A folder whose name alone is wider than the path bar (a narrow, not maximized window):
/// the name truncates inside the bar instead of running over the title bar next to it, with
/// tabs on the left or on top.
#[gpui::test]
fn a_very_long_folder_name_stays_inside_the_path_bar(cx: &mut TestAppContext) {
    let long = format!(
        r"C:\top1\{}",
        // Wide characters too (written escaped: no UI text in source).
        "[ABC-41][2015] Vol.41 \u{5929}\u{4f7f}\u{3068}\u{60aa}\u{9b54} a very long folder name "
            .repeat(4)
    );
    let fs = FakeFs::new();
    fs.insert_many(&long, 1);
    let (ws, cx) = setup_workspace_with(cx, fs, Arc::new(FakeShell::default()), &long);
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(&long));
    for horizontal in [false, true] {
        if horizontal {
            cx.update(|_, cx| {
                crate::settings::SettingsStore::global(cx).update(cx, |s, cx| {
                    s.update(
                        |st| st.tab_layout = crate::settings::TabLayout::Horizontal,
                        cx,
                    );
                });
            });
        }
        cx.simulate_resize(gpui::size(gpui::px(900.), gpui::px(600.)));
        for _ in 0..3 {
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
        }
        let bar = cx.debug_bounds("path-bar").expect("path bar drawn");
        let current = cx.debug_bounds("crumb-2").expect("current folder drawn");
        assert!(
            current.right() <= bar.right() + gpui::px(0.5),
            "horizontal tabs {horizontal}: current folder ends at {:?}, past the bar at {:?}",
            current.right(),
            bar.right()
        );
        assert!(
            bar.right() <= gpui::px(900.),
            "horizontal tabs {horizontal}: the bar stays in the window"
        );
    }
}

/// Opens the back (or forward) button's menu with a right click on the button, and reads it.
/// The buttons list the active pane's history: `view` must be that pane.
fn open_history_menu(
    ws: &Entity<Workspace>,
    view: &Entity<Explorer>,
    cx: &mut VisualTestContext,
    back: bool,
) -> Option<Vec<String>> {
    let active = ws.update(cx, |ws, _| ws.active_view().entity_id());
    assert_eq!(
        view.entity_id(),
        active,
        "the buttons' menu is the active pane's"
    );
    let button = "back";
    side_menus::right_click(cx, button);
    // A menu still open from before may take the press to close.
    if ws.update(cx, |ws, _| ws.menu_labels()).is_none() {
        side_menus::right_click(cx, button);
    }
    ws.update(cx, |ws, _| {
        let mut rows = ws.menu_labels()?;
        let current = ws.menu_checks()?.iter().position(|checked| *checked)?;
        if back {
            rows.truncate(current);
        } else {
            rows.drain(..=current);
        }
        (!rows.is_empty()).then_some(rows)
    })
}

fn pick_menu_row(cx: &mut VisualTestContext, ix: usize) {
    side_menus::pick_row(cx, ix);
}

fn forward_menu_index(ws: &Entity<Workspace>, cx: &mut VisualTestContext, index: usize) -> usize {
    ws.update(cx, |ws, _| {
        ws.menu_checks()
            .unwrap()
            .iter()
            .position(|checked| *checked)
            .unwrap()
    }) + 1
        + index
}

/// #152: right click on Back lists the folders behind, nearest first; choosing one goes there at
/// once and Forward then lists the ones passed over, like repeated Back.
#[gpui::test]
fn history_menu_jumps_back_and_keeps_forward_consistent(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    for dir in ["a", "b", "c", "d", "e"] {
        fs.insert_many(format!(r"C:\{dir}"), 1);
    }
    let (ws, cx) = setup_workspace(cx, fs, r"C:\a");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "a", loaded(r"C:\a"));
    for dir in ["b", "c", "d", "e"] {
        let path = format!(r"C:\{dir}");
        view.update(cx, |e, cx| e.navigate(p(&path), NavKind::New, cx));
        wait_until(cx, &view, &path, loaded(&path));
    }
    let at = |cx: &mut VisualTestContext| {
        view.update(cx, |e, _| e.current_path().map(Path::to_path_buf))
    };

    assert_eq!(
        open_history_menu(&ws, &view, cx, true),
        Some(vec!["d".into(), "c".into(), "b".into(), "a".into()])
    );
    assert_eq!(open_history_menu(&ws, &view, cx, false), None);

    // Third entry: b, in one step.
    assert_eq!(
        open_history_menu(&ws, &view, cx, true).map(|m| m[2].clone()),
        Some("b".into())
    );
    pick_menu_row(cx, 2);
    wait_until(cx, &view, "b", loaded(r"C:\b"));
    assert_eq!(at(cx), Some(p(r"C:\b")));
    assert_eq!(
        ws.update(cx, |ws, _| ws.menu_labels()),
        None,
        "choosing closes the menu"
    );
    assert_eq!(
        open_history_menu(&ws, &view, cx, true),
        Some(vec!["a".into()])
    );
    assert_eq!(
        open_history_menu(&ws, &view, cx, false),
        Some(vec!["c".into(), "d".into(), "e".into()]),
        "the folders passed over wait on the forward side"
    );

    // Back and Forward carry on from there (the timeline agrees).
    ws.update_in(cx, |ws, window, cx| ws.go_in_history(true, window, cx));
    wait_until(cx, &view, "a", loaded(r"C:\a"));
    ws.update_in(cx, |ws, window, cx| ws.go_in_history(false, window, cx));
    wait_until(cx, &view, "b again", loaded(r"C:\b"));
    ws.update_in(cx, |ws, window, cx| ws.go_in_history(false, window, cx));
    wait_until(cx, &view, "c", loaded(r"C:\c"));

    // Forward menu: jump to the last entry.
    assert_eq!(
        open_history_menu(&ws, &view, cx, false),
        Some(vec!["d".into(), "e".into()])
    );
    let forward = forward_menu_index(&ws, cx, 1);
    pick_menu_row(cx, forward);
    wait_until(cx, &view, "e", loaded(r"C:\e"));
    assert_eq!(
        open_history_menu(&ws, &view, cx, true),
        Some(vec!["d".into(), "c".into(), "b".into(), "a".into()])
    );
    assert_eq!(open_history_menu(&ws, &view, cx, false), None);
    ws.update_in(cx, |ws, window, cx| ws.go_in_history(true, window, cx));
    wait_until(cx, &view, "d", loaded(r"C:\d"));
}

/// #152: nothing to list, no menu; and a long history lists only the nearest 15.
#[gpui::test]
fn history_menu_is_empty_without_history_and_capped(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    for n in 0..20 {
        fs.insert_many(format!(r"C:\d{n}"), 1);
    }
    let (ws, cx) = setup_workspace(cx, fs, r"C:\d0");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "d0", loaded(r"C:\d0"));
    assert_eq!(open_history_menu(&ws, &view, cx, true), None);
    assert_eq!(open_history_menu(&ws, &view, cx, false), None);

    for n in 1..20 {
        let path = format!(r"C:\d{n}");
        view.update(cx, |e, cx| e.navigate(p(&path), NavKind::New, cx));
        wait_until(cx, &view, &path, loaded(&path));
    }
    let hidden = |cx: &mut VisualTestContext| {
        ws.update_in(cx, |_, window, _| crate::workspace::tooltips_hidden(window))
    };
    assert!(!hidden(cx));
    let menu = open_history_menu(&ws, &view, cx, true).expect("a menu");
    assert_eq!(menu.len(), 15);
    assert_eq!(menu[0], "d18");
    assert_eq!(menu[14], "d4");
    // The button's tooltip doesn't show over the menu its right click opened.
    assert!(hidden(cx));
}

// --- Tab behaviors: pinned tabs keep their folder, one tab per folder, Ctrl+T (#90) ---

fn tab_count(ws: &Entity<Workspace>, cx: &mut VisualTestContext) -> usize {
    ws.update(cx, |ws, _| ws.tab_views().count())
}

/// Makes `paths` the favorite tiles, so the sidebar has a tile to click for each.
fn favorite_tiles(cx: &mut VisualTestContext, paths: &[&str]) {
    let paths: Vec<PathBuf> = paths.iter().map(|path| p(path)).collect();
    cx.update(|_, cx| {
        crate::settings::SettingsStore::global(cx).update(cx, |s, cx| {
            s.update(move |st| st.favorites = Some(paths), cx);
        });
    });
    cx.run_until_parked();
}

/// A click on the favorite tile named `name` (see [`favorite_tiles`]).
fn click_tile(cx: &mut VisualTestContext, name: &str, modifiers: gpui::Modifiers) {
    click_drawn_with(cx, format!("sidebar {name}").leak(), modifiers);
}

#[gpui::test]
fn a_pinned_tab_opens_other_folders_in_a_new_tab(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\p", vec![dir("sub")]);
    fs.insert_many(r"C:\p\sub", 2);
    fs.insert_many(r"C:\other", 1);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\other");
    let pinned = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &pinned, "load", loaded(r"C:\other"));
    pinned.update(cx, |e, cx| e.navigate(p(r"C:\p"), NavKind::New, cx));
    wait_until(cx, &pinned, "p", loaded(r"C:\p"));
    ws.update(cx, |ws, cx| ws.toggle_pin(0, cx));
    cx.run_until_parked();

    // Enter on a subfolder: it opens in a new tab beside the pinned one, which stays.
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    let sub = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &sub, "sub", loaded(r"C:\p\sub"));
    ws.update(cx, |ws, cx| {
        assert_eq!(tab_paths(ws, cx), [Some(p(r"C:\p")), Some(p(r"C:\p\sub"))]);
        assert_eq!(pinned_tabs(ws, cx), [true, false]);
        assert_eq!(ws.active, 1);
    });

    // Back from there returns to the pinned tab; its own history stays put (no tab per step).
    cx.simulate_keystrokes("alt-left");
    cx.run_until_parked();
    assert_eq!(active(&ws, cx), 0);
    assert!(
        !pinned.update(cx, |e, _| e.can_go(true)),
        "back is off in a pinned tab"
    );
    assert_eq!(
        open_history_menu(&ws, &pinned, cx, true),
        None,
        "and so is its history menu"
    );
    cx.simulate_keystrokes("alt-left");
    cx.run_until_parked();
    assert_eq!(tab_count(&ws, cx), 2);
    assert_eq!(
        pinned.update(cx, |e, _| e.current_path().map(Path::to_path_buf)),
        Some(p(r"C:\p"))
    );

    // The sidebar too: a new tab the first time, the tab already on it the second (a tile with
    // another spelling of the folder).
    favorite_tiles(cx, &[r"C:\other", r"C:\Other\"]);
    click_tile(cx, "other", gpui::Modifiers::none());
    cx.run_until_parked();
    assert_eq!(tab_count(&ws, cx), 3);
    ws.update_in(cx, |ws, window, cx| ws.activate(0, window, cx));
    click_tile(cx, "Other", gpui::Modifiers::none());
    cx.run_until_parked();
    ws.update(cx, |ws, cx| {
        assert_eq!(tab_paths(ws, cx).len(), 3);
        assert_eq!(tab_paths(ws, cx)[ws.active], Some(p(r"C:\other")));
        assert_eq!(
            tab_paths(ws, cx)[0],
            Some(p(r"C:\p")),
            "the pinned tab stayed"
        );
    });

    // Unpinned, the tab browses again.
    ws.update(cx, |ws, cx| ws.toggle_pin(0, cx));
    cx.run_until_parked();
    pinned.update(cx, |e, cx| e.navigate(p(r"C:\p\sub"), NavKind::New, cx));
    wait_until(cx, &pinned, "sub in place", loaded(r"C:\p\sub"));
    assert_eq!(tab_count(&ws, cx), 3);
}

#[gpui::test]
fn opening_a_folder_already_in_a_tab_switches_to_it(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_many(r"C:\a", 1);
    fs.insert_many(r"C:\b", 1);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\a");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "load", loaded(r"C:\a"));
    open_tabs(&ws, cx, &[r"C:\b"]);

    // Open in new tab from the list, in another spelling: the tab on b comes forward.
    ws.update_in(cx, |ws, window, cx| ws.activate(0, window, cx));
    first.update(cx, |_, cx| {
        cx.emit(ExplorerEvent::OpenInNewTab {
            path: p(r"c:\B\"),
            activate: true,
        });
    });
    cx.run_until_parked();
    assert_eq!((tab_count(&ws, cx), active(&ws, cx)), (2, 1));

    // In the background (middle click) it's left where it is.
    ws.update_in(cx, |ws, window, cx| ws.activate(0, window, cx));
    first.update(cx, |_, cx| {
        cx.emit(ExplorerEvent::OpenInNewTab {
            path: p(r"C:\b"),
            activate: false,
        });
    });
    cx.run_until_parked();
    assert_eq!((tab_count(&ws, cx), active(&ws, cx)), (2, 0));

    // The sidebar's Open in new tab (a favorite tile's menu), and the Go to folder box.
    favorite_tiles(cx, &[r"C:\b"]);
    side_menus::right_click(cx, "sidebar b");
    side_menus::pick(cx, &t!("sidebar.open_in_new_tab"));
    cx.run_until_parked();
    assert_eq!((tab_count(&ws, cx), active(&ws, cx)), (2, 1));
    ws.update_in(cx, |ws, window, cx| ws.activate(0, window, cx));
    cx.simulate_keystrokes("ctrl-t");
    cx.run_until_parked();
    cx.simulate_input(r"C:\b");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!((tab_count(&ws, cx), active(&ws, cx)), (2, 1));

    // Home in a tab of its own: a folder already open elsewhere closes it and switches there.
    open_home(cx, true);
    cx.run_until_parked();
    assert_eq!(tab_count(&ws, cx), 3);
    open_from_home(cx, &p(r"C:\a"));
    cx.run_until_parked();
    ws.update(cx, |ws, cx| {
        assert_eq!(tab_paths(ws, cx), [Some(p(r"C:\a")), Some(p(r"C:\b"))]);
        assert_eq!(ws.active, 0);
    });
    assert_eq!(shown_page(cx), None);

    // Duplicate tab still duplicates.
    side_menus::run_tab_menu(cx, 1, &t!("sidebar.duplicate_tab"));
    assert_eq!(tab_count(&ws, cx), 3);

    // Turned off, a second tab opens.
    change(cx, |s| s.one_tab_per_folder = false);
    first.update(cx, |_, cx| {
        cx.emit(ExplorerEvent::OpenInNewTab {
            path: p(r"C:\b"),
            activate: true,
        });
    });
    cx.run_until_parked();
    assert_eq!(tab_count(&ws, cx), 4);
}

/// #2246: Home shown in place over a folder's tab (not a tab of its own) opening a folder that
/// another tab shows switches to that tab and Home gives way, instead of a second tab on it; and
/// the Go to folder box takes a typed path through the same check, even the current folder's. Only
/// the box's first row ("new tab here") asks for a second tab on the folder.
#[gpui::test]
#[cfg_attr(not(windows), ignore = "written with Windows paths")]
fn one_tab_per_folder_holds_from_home_and_the_go_to_box(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_many(r"C:\a", 1);
    fs.insert_many(r"C:\b", 1);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\a");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "load", loaded(r"C:\a"));
    open_tabs(&ws, cx, &[r"C:\b"]);
    ws.update_in(cx, |ws, window, cx| ws.activate(0, window, cx));

    // Home over the first tab, then b from it: the tab on b comes forward.
    open_home(cx, false);
    cx.run_until_parked();
    assert_eq!(shown_page(cx), Some(t!("home.title").into_owned()));
    open_from_home(cx, &p(r"C:\b"));
    cx.run_until_parked();
    assert_eq!((tab_count(&ws, cx), active(&ws, cx)), (2, 1));
    ws.update_in(cx, |ws, window, cx| ws.activate(0, window, cx));
    assert_eq!(shown_page(cx), None, "Home gave way on the first tab");
    ws.update(cx, |ws, cx| {
        assert_eq!(tab_paths(ws, cx), [Some(p(r"C:\a")), Some(p(r"C:\b"))]);
    });

    // The box: the folder in front typed again is no second tab.
    cx.simulate_keystrokes("ctrl-t");
    cx.run_until_parked();
    cx.simulate_input(r"C:\a");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!((tab_count(&ws, cx), active(&ws, cx)), (2, 0));
    // Its first row, with nothing typed, is "new tab here".
    cx.simulate_keystrokes("ctrl-t");
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(tab_count(&ws, cx), 3);
}

/// "Reopen closed tab" is always in a tab's menu and in the window menu, so it is found before it
/// is needed (#668): with nothing closed it does nothing, then it brings the closed tab back.
#[gpui::test]
fn reopen_closed_tab_is_always_in_the_tab_and_window_menus(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_many(r"C:\a", 1);
    fs.insert_many(r"C:\b", 1);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\a");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(r"C:\a"));
    let reopen = t!("sidebar.reopen_closed_tab").into_owned();

    assert!(side_menus::tab_menu_labels(cx, 0).contains(&reopen));
    side_menus::pick(cx, &reopen);
    assert_eq!(tab_count(&ws, cx), 1, "nothing to reopen yet");

    open_tabs(&ws, cx, &[r"C:\b"]);
    cx.dispatch_action(crate::workspace::CloseTab);
    cx.run_until_parked();
    assert_eq!(tab_count(&ws, cx), 1);

    ws.update_in(cx, |ws, window, cx| {
        ws.open_window_menu(gpui::point(gpui::px(40.), gpui::px(8.)), window, cx);
    });
    cx.run_until_parked();
    let labels = side_menus::labels(cx).expect("the window menu opens");
    assert!(labels.contains(&reopen), "{labels:?}");
    side_menus::pick(cx, &reopen);
    ws.update(cx, |ws, cx| {
        assert_eq!(tab_paths(ws, cx), [Some(p(r"C:\a")), Some(p(r"C:\b"))]);
    });
}

#[gpui::test]
fn the_tab_menu_adds_its_folder_to_the_favorites(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_many(r"C:\work", 1);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\work");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(r"C:\work"));
    let pin = t!("sidebar.add_favorite").into_owned();
    let unpin = t!("sidebar.remove_favorite").into_owned();
    let on_sidebar = |cx: &mut VisualTestContext| {
        ws.update(cx, |ws, cx| {
            let places = Arc::clone(&ws.active_view().read(cx).places);
            crate::settings::SettingsStore::global(cx)
                .read(cx)
                .settings
                .is_pinned(Path::new(r"C:\work"), &places)
        })
    };
    assert!(!on_sidebar(cx));
    assert!(side_menus::tab_menu_labels(cx, 0).contains(&pin));
    side_menus::pick(cx, &pin);
    assert!(on_sidebar(cx));
    let labels = side_menus::tab_menu_labels(cx, 0);
    assert!(labels.contains(&unpin) && !labels.contains(&pin));
    side_menus::pick(cx, &unpin);
    assert!(!on_sidebar(cx));

    // A page has no folder to pin.
    open_home(cx, true);
    cx.run_until_parked();
    let labels = side_menus::tab_menu_labels(cx, 1);
    assert!(!labels.contains(&pin) && !labels.contains(&unpin));
}

#[gpui::test]
fn ctrl_t_does_what_settings_say(cx: &mut TestAppContext) {
    use crate::settings::NewTabAction;
    let fs = FakeFs::new();
    fs.insert_many(r"C:\a", 1);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\a");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "load", loaded(r"C:\a"));

    // Default: the Go to folder box.
    cx.simulate_keystrokes("ctrl-t");
    cx.run_until_parked();
    assert!(ws.update(cx, |ws, _| ws.palette.open.is_some()));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(tab_count(&ws, cx), 1);

    // A new tab on the current folder, straight away.
    change(cx, |s| s.new_tab = NewTabAction::CurrentFolder);
    cx.simulate_keystrokes("ctrl-t");
    cx.run_until_parked();
    ws.update(cx, |ws, cx| {
        assert!(ws.palette.open.is_none());
        assert_eq!(tab_paths(ws, cx), [Some(p(r"C:\a")), Some(p(r"C:\a"))]);
        assert_eq!(ws.active, 1);
    });

    // A new tab with Home.
    change(cx, |s| s.new_tab = NewTabAction::Home);
    cx.simulate_keystrokes("ctrl-t");
    cx.run_until_parked();
    let home = t!("home.title").into_owned();
    ws.update(cx, |ws, _| {
        assert!(ws.palette.open.is_none());
        assert_eq!(ws.tab_views().count(), 3);
        assert_eq!(ws.active, 2);
    });
    assert_eq!(shown_page(cx), Some(home));
}

/// The window's title follows the active tab, also back to a tab that had the title before
/// (each pane used to remember what it last set, so switching back left the other tab's name).
#[gpui::test]
fn window_title_follows_the_active_tab(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    for dir in ["alpha", "beta"] {
        fs.insert_many(format!(r"C:\{dir}"), 1);
    }
    let (ws, cx) = setup_workspace(cx, fs, r"C:\alpha");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "alpha", loaded(r"C:\alpha"));
    cx.run_until_parked();
    assert_eq!(cx.window_title().as_deref(), Some("alpha - Iris"));
    open_tabs(&ws, cx, &[r"C:\beta"]);
    cx.run_until_parked();
    assert_eq!(cx.window_title().as_deref(), Some("beta - Iris"));
    ws.update_in(cx, |ws, window, cx| ws.activate(0, window, cx));
    cx.run_until_parked();
    assert_eq!(cx.window_title().as_deref(), Some("alpha - Iris"));
}

/// In a split tab the title follows the pane in use; a page names the window after the page.
#[gpui::test]
fn window_title_follows_the_active_pane_and_names_pages(cx: &mut TestAppContext) {
    use iris_core::takeover::Target;
    let fs = FakeFs::new();
    for dir in ["alpha", "beta"] {
        fs.insert_many(format!(r"C:\{dir}"), 1);
    }
    let (ws, cx) = setup_workspace(cx, fs, r"C:\alpha");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "alpha", loaded(r"C:\alpha"));
    let title = |cx: &mut VisualTestContext| cx.window_title().unwrap_or_default();
    let page = |key: &str| format!("{} - Iris", t!(key));

    let (left, right) = split_to(&ws, cx, r"C:\beta");
    right.update(cx, |_, cx| cx.emit(ExplorerEvent::Activated));
    cx.run_until_parked();
    assert_eq!(title(cx), "beta - Iris");
    left.update(cx, |_, cx| cx.emit(ExplorerEvent::Activated));
    cx.run_until_parked();
    assert_eq!(title(cx), "alpha - Iris");

    ws.update_in(cx, |ws, window, cx| {
        ws.open_external(Target::RecycleBin, Vec::new(), window, cx);
    });
    cx.run_until_parked();
    assert_eq!(title(cx), page("recycle.title"));
    ws.update_in(cx, |ws, window, cx| {
        ws.open_external(Target::Home, Vec::new(), window, cx);
    });
    cx.run_until_parked();
    assert_eq!(title(cx), page("home.title"));
    cx.dispatch_action(crate::workspace::OpenSettings);
    cx.run_until_parked();
    assert!(cx.debug_bounds("settings-dialog").is_some());
    assert_eq!(title(cx), page("home.title"));
    cx.simulate_keystrokes("escape");
    // Back to the split tab.
    ws.update_in(cx, |ws, window, cx| ws.activate(0, window, cx));
    cx.run_until_parked();
    assert_eq!(title(cx), "alpha - Iris");
}

// --- History menus that go stale, the timeline, pinned tabs (#152) ---

fn at(view: &Entity<Explorer>, cx: &mut VisualTestContext) -> Option<PathBuf> {
    view.update(cx, |e, _| e.current_path().map(Path::to_path_buf))
}

fn go(view: &Entity<Explorer>, cx: &mut VisualTestContext, path: &str) {
    view.update(cx, |e, cx| e.navigate(p(path), NavKind::New, cx));
    wait_until(cx, view, path, loaded(path));
}

fn folders(paths: &[&str]) -> Arc<FakeFs> {
    let fs = FakeFs::new();
    for path in paths {
        fs.insert_many(*path, 1);
    }
    fs
}

/// A row chosen after the pane's history moved under the open menu (a slow folder finished
/// loading) still goes to the folder it named; one whose folder left that side does nothing.
/// Rows tell two folders of the same name apart by where they are.
#[gpui::test]
fn a_history_menu_row_goes_to_its_folder_after_the_history_moved(cx: &mut TestAppContext) {
    let fs = folders(&[r"C:\one\src", r"C:\two\src", r"C:\b", r"C:\c", r"C:\e"]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\one\src");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "src", loaded(r"C:\one\src"));
    for path in [r"C:\two\src", r"C:\b", r"C:\c"] {
        go(&view, cx, path);
    }
    assert_eq!(
        open_history_menu(&ws, &view, cx, true),
        Some(vec!["b".into(), "src".into(), "src".into()])
    );
    assert_eq!(
        ws.update(cx, |ws, _| ws.menu_details()),
        Some(vec![
            r"C:\".into(),
            r"C:\two".into(),
            r"C:\one".into(),
            String::new()
        ])
    );
    // C:\two\src, two steps back when the menu opened.
    let row = ws.update(cx, |ws, _| ws.menu_row_for_test(1)).expect("row");

    // Meanwhile the pane gets somewhere (a folder that was loading): its menu closes.
    go(&view, cx, r"C:\e");
    assert_eq!(ws.update(cx, |ws, _| ws.menu_labels()), None);
    ws.update_in(cx, |ws, window, cx| {
        ws.run_menu_row_for_test(row, window, cx);
    });
    wait_until(cx, &view, r"C:\two\src", loaded(r"C:\two\src"));
    assert_eq!(
        open_history_menu(&ws, &view, cx, false),
        Some(vec!["b".into(), "c".into(), "e".into()])
    );

    // A forward row whose folder is gone from the forward side by the time it is chosen.
    let index = forward_menu_index(&ws, cx, 2);
    let row = ws
        .update(cx, |ws, _| ws.menu_row_for_test(index))
        .expect("row");
    go(&view, cx, r"C:\b");
    ws.update_in(cx, |ws, window, cx| {
        ws.run_menu_row_for_test(row, window, cx);
    });
    cx.run_until_parked();
    assert_eq!(at(&view, cx), Some(p(r"C:\b")));
}

/// A jump to a folder that can't be opened (deleted, offline) leaves the timeline where it was:
/// Back then still goes back in this tab instead of skipping to the other one.
#[gpui::test]
fn a_history_jump_that_fails_leaves_the_timeline_alone(cx: &mut TestAppContext) {
    let fs = folders(&[r"C:\a", r"C:\b", r"C:\c", r"C:\d", r"C:\e"]);
    let (ws, cx) = setup_workspace(cx, Arc::clone(&fs), r"C:\a");
    let (_, b) = two_tabs_with_history(&ws, cx);
    go(&b, cx, r"C:\e");
    assert_eq!(
        open_history_menu(&ws, &b, cx, true),
        Some(vec!["d".into(), "c".into()])
    );
    fs.remove_dir(Path::new(r"C:\c"));
    pick_menu_row(cx, 1);
    wait_until(cx, &b, "the error", |e| e.error.is_some());
    assert_eq!(at(&b, cx), Some(p(r"C:\e")));

    cx.simulate_keystrokes("alt-left");
    wait_until(cx, &b, "back in this tab", loaded(r"C:\d"));
    assert_eq!(active(&ws, cx), 1);
}

/// Back and forward across two tabs with a history jump in between: the jump takes the steps it
/// passed over, and the round trip comes back the way it went. With back and forward across
/// tabs, the menu's first row is where the button goes.
#[gpui::test]
fn history_jumps_and_the_timeline_round_trip_across_tabs(cx: &mut TestAppContext) {
    let fs = folders(&[r"C:\a", r"C:\b", r"C:\c", r"C:\d", r"C:\e", r"C:\f"]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\a");
    let (a, b) = two_tabs_with_history(&ws, cx);
    go(&b, cx, r"C:\e");
    cx.simulate_keystrokes("ctrl-1");
    cx.run_until_parked();
    go(&a, cx, r"C:\f");
    cx.simulate_keystrokes("ctrl-2");
    cx.run_until_parked();
    assert_eq!(active(&ws, cx), 1);

    // Back would first return to tab A (on f): that row comes first, then B's own folders.
    assert_eq!(
        open_history_menu(&ws, &b, cx, true),
        Some(vec!["f".into(), "d".into(), "c".into()])
    );
    pick_menu_row(cx, 2);
    wait_until(cx, &b, "B jumps to c", loaded(r"C:\c"));

    let here = |cx: &mut VisualTestContext| {
        let view = ws.update(cx, |ws, _| ws.active_view().clone());
        wait_until(cx, &view, "listed", |e| {
            e.model.as_ref().is_some_and(|m| m.complete) && e.display_path() == e.current_path()
        });
        (active(&ws, cx), at(&view, cx).expect("a folder"))
    };
    let mut trip = Vec::new();
    for keys in ["alt-left"; 5].into_iter().chain(["alt-right"; 7]) {
        cx.simulate_keystrokes(keys);
        cx.run_until_parked();
        trip.push(here(cx));
    }
    assert_eq!(
        trip,
        [
            // Back: tab A as it was left, A's own step, B where the jump left it, then A.
            (0, p(r"C:\f")),
            (0, p(r"C:\b")),
            (1, p(r"C:\c")),
            (0, p(r"C:\b")),
            (0, p(r"C:\a")),
            // Forward retraces it, then redoes the folders the jump passed over.
            (0, p(r"C:\b")),
            (1, p(r"C:\c")),
            (0, p(r"C:\b")),
            (0, p(r"C:\f")),
            (1, p(r"C:\c")),
            (1, p(r"C:\d")),
            (1, p(r"C:\e")),
        ]
    );

    // Back over the folders the jump passed: then the first row is what the button does.
    for _ in 0..2 {
        cx.simulate_keystrokes("alt-left");
        cx.run_until_parked();
        here(cx);
    }
    assert_eq!(here(cx), (1, p(r"C:\c")));
    assert_eq!(
        open_history_menu(&ws, &b, cx, true).map(|m| m[0].clone()),
        Some("f".into())
    );
    pick_menu_row(cx, 0);
    assert_eq!(here(cx), (0, p(r"C:\f")));
}

/// A history menu on the side of a split tab that isn't active: the jump happens there and
/// that side becomes the active one.
#[gpui::test]
fn a_history_jump_on_the_other_side_of_a_split(cx: &mut TestAppContext) {
    let fs = folders(&[r"C:\a", r"C:\b", r"C:\c"]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\a");
    let left = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &left, "a", loaded(r"C:\a"));
    go(&left, cx, r"C:\b");
    let (left, right) = split_to(&ws, cx, r"C:\c");
    assert_eq!(ws.update(cx, |ws, _| ws.active_pane()), 1);
    // The buttons' menu is the active side's: open it on the left, then the right side becomes
    // the active one while the menu is still open, and the choice is made from it there. The menu
    // takes the keyboard and a click elsewhere closes it, so the right side is made active as its
    // own click would (`Activated`).
    left.update(cx, |_, cx| cx.emit(ExplorerEvent::Activated));
    cx.run_until_parked();
    assert_eq!(ws.update(cx, |ws, _| ws.active_pane()), 0);
    // Both toolbars use the same "back" selector. Target the left pane explicitly
    // and compare the full menu, including its checked current folder.
    left.update(cx, |_, cx| {
        cx.emit(ExplorerEvent::NavigationHistory(gpui::point(
            gpui::px(240.),
            gpui::px(100.),
        )));
    });
    cx.run_until_parked();
    let menu = ws.update(cx, |ws, _| ws.menu_labels()).expect("a menu");
    // Cross-pane history can prepend a step from the right pane.
    let jump = menu
        .iter()
        .position(|label| label == "a")
        .expect("left history");
    assert_eq!(menu[jump + 1], "b");
    right.update(cx, |_, cx| cx.emit(ExplorerEvent::Activated));
    cx.run_until_parked();
    assert_eq!(ws.update(cx, |ws, _| ws.active_pane()), 1);
    assert_eq!(
        ws.update(cx, |ws, _| ws.menu_labels()),
        Some(menu),
        "the left side's menu is still open"
    );
    pick_menu_row(cx, jump);
    wait_until(cx, &left, "left back to a", loaded(r"C:\a"));
    assert_eq!(ws.update(cx, |ws, _| ws.active_pane()), 0);
    assert_eq!(at(&right, cx), Some(p(r"C:\c")));

    // The keys go to the pane the jump focused; a busy machine may take a moment to get there.
    let deadline = Instant::now() + Duration::from_secs(20);
    while !cx.update(|window, cx| {
        gpui::Focusable::focus_handle(left.read(cx), cx).contains_focused(window, cx)
    }) {
        assert!(
            Instant::now() < deadline,
            "the jump left the focus on the pane"
        );
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
    // The steps stay in line: forward on the left comes back after the right's own step. Back
    // and forward go through the workspace as the keys' handler does (the keys themselves are
    // covered by the tests above): a key reaches it through the window's last drawn frame and
    // the focus, which a test can't wait on.
    let step = |cx: &mut VisualTestContext, back: bool| {
        ws.update_in(cx, |ws, window, cx| ws.go_in_history(back, window, cx));
        cx.run_until_parked();
    };
    step(cx, true);
    wait_until(cx, &right, "right back to b", loaded(r"C:\b"));
    step(cx, false);
    wait_until(cx, &right, "right forward to c", loaded(r"C:\c"));
    step(cx, false);
    wait_until(cx, &left, "left forward to b", loaded(r"C:\b"));
}

/// Jumping back to Home shows it, as pressing Back that many times does; with Home where the
/// tab started, the folders under it aren't offered.
#[gpui::test]
fn a_history_jump_back_to_home_shows_home(cx: &mut TestAppContext) {
    let fs = folders(&[r"C:\a", r"C:\me", r"C:\me\Desktop", r"C:\x", r"C:\y"]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\a");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "a", loaded(r"C:\a"));
    go(&view, cx, r"C:\me");
    start_on_home(&ws, cx);
    open_from_home(cx, &p(r"C:\me\Desktop"));
    wait_until(cx, &view, "desktop", loaded(r"C:\me\Desktop"));
    go(&view, cx, r"C:\x");
    go(&view, cx, r"C:\y");
    assert_eq!(
        open_history_menu(&ws, &view, cx, true),
        Some(vec![
            "x".into(),
            "Desktop".into(),
            t!("home.title").into_owned()
        ])
    );
    pick_menu_row(cx, 2);
    assert_eq!(shown_page(cx), Some(t!("home.title").into_owned()));
}

/// A key closes the open menu even with nothing focused (the key then never reaches the
/// workspace's elements).
#[gpui::test]
fn a_key_closes_the_menu_with_nothing_focused(cx: &mut TestAppContext) {
    let fs = folders(&[r"C:\a", r"C:\b"]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\a");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "a", loaded(r"C:\a"));
    go(&view, cx, r"C:\b");
    assert!(open_history_menu(&ws, &view, cx, true).is_some());
    cx.update(gpui::Window::blur);
    cx.simulate_keystrokes("x");
    cx.run_until_parked();
    assert_eq!(ws.update(cx, |ws, _| ws.menu_labels()), None);
}

/// Keys close the open menu (its rows name tabs and folders a key may move), and so does a tab
/// opening or closing behind it: the tab menu's Close then can't hit another tab.
#[gpui::test]
fn menus_close_on_keys_and_when_the_tabs_change(cx: &mut TestAppContext) {
    let fs = folders(&[r"C:\a", r"C:\b", r"C:\c"]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\a");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "a", loaded(r"C:\a"));
    go(&view, cx, r"C:\b");
    assert!(open_history_menu(&ws, &view, cx, true).is_some());
    cx.simulate_keystrokes("backspace");
    cx.run_until_parked();
    assert_eq!(ws.update(cx, |ws, _| ws.menu_labels()), None);

    open_tabs(&ws, cx, &[r"C:\c"]);
    // The tab menu of the second tab, then a tab closes before a row is chosen.
    side_menus::open_tab_menu(cx, 1);
    assert!(side_menus::labels(cx).is_some_and(|rows| !rows.is_empty()));
    ws.update_in(cx, |ws, window, cx| ws.close_tab(0, window, cx));
    cx.run_until_parked();
    assert_eq!(ws.update(cx, |ws, _| ws.menu_labels()), None);
    assert_eq!(side_menus::labels(cx), None, "no stale row to choose");
    assert_eq!(tab_count(&ws, cx), 1);
}

/// Ctrl+T set to Home opens a Home tab every time, also when Home is already open.
#[gpui::test]
fn ctrl_t_opens_home_again_and_again(cx: &mut TestAppContext) {
    use crate::settings::NewTabAction;
    let (ws, cx) = setup_workspace(cx, folders(&[r"C:\a"]), r"C:\a");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "load", loaded(r"C:\a"));
    change(cx, |s| s.new_tab = NewTabAction::Home);
    let home = t!("home.title").into_owned();
    for (tabs, active_tab) in [(2, 1), (3, 2)] {
        cx.simulate_keystrokes("ctrl-t");
        cx.run_until_parked();
        ws.update(cx, |ws, _| {
            assert_eq!((ws.tab_views().count(), ws.active), (tabs, active_tab));
        });
        assert_eq!(shown_page(cx), Some(home.clone()));
    }
    // From another tab too: a new one, not a switch to the tab with Home.
    ws.update_in(cx, |ws, window, cx| ws.activate(0, window, cx));
    cx.simulate_keystrokes("ctrl-t");
    cx.run_until_parked();
    ws.update(cx, |ws, _| {
        assert_eq!((ws.tab_views().count(), ws.active), (4, 3));
    });
    assert_eq!(shown_page(cx), Some(home.clone()));
    assert_eq!(
        tab_names(cx).iter().filter(|t| **t == home).count(),
        3,
        "each new tab has its own Home; the first tab keeps its folder"
    );
}

/// A pinned tab whose folder can't be shown (gone, unplugged) can be sent somewhere else.
#[gpui::test]
fn a_pinned_tab_on_a_missing_folder_can_be_pointed_elsewhere(cx: &mut TestAppContext) {
    let fs = folders(&[r"C:\other", r"C:\third"]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\gone");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "error page", |e| e.failed.is_some());
    ws.update(cx, |ws, cx| ws.toggle_pin(0, cx));
    cx.run_until_parked();
    favorite_tiles(cx, &[r"C:\other"]);
    click_tile(cx, "other", gpui::Modifiers::none());
    wait_until(cx, &view, "in place", loaded(r"C:\other"));
    assert_eq!(tab_count(&ws, cx), 1);
    assert_eq!(ws.update(cx, |ws, cx| pinned_tabs(ws, cx)), [true]);

    // Shown again, it keeps its folder.
    view.update(cx, |e, cx| e.navigate(p(r"C:\third"), NavKind::New, cx));
    cx.run_until_parked();
    assert_eq!(tab_count(&ws, cx), 2);
    assert_eq!(at(&view, cx), Some(p(r"C:\other")));
}

/// "New folder in" on a subfolder of a pinned tab makes it in a tab on that subfolder.
#[gpui::test]
fn new_folder_in_a_subfolder_of_a_pinned_tab(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\p", vec![dir("sub")]);
    fs.insert_many(r"C:\p\sub", 1);
    let shell = Arc::new(FakeShell::default());
    apply_to_fake_fs(&fs, &shell);
    let (ws, cx) = setup_workspace_with(cx, fs, Arc::clone(&shell), r"C:\p");
    let pinned = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &pinned, "p", loaded(r"C:\p"));
    ws.update(cx, |ws, cx| ws.toggle_pin(0, cx));
    cx.run_until_parked();
    right_click(&pinned, cx, Some(0));
    run_command(&pinned, cx, MenuCommand::NewFolderIn);
    let sub = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &sub, "sub", loaded(r"C:\p\sub"));
    wait_shell("created", || !shell.ops().is_empty());
    assert_eq!(
        shell.ops(),
        [FileOp::NewFolder {
            parent: p(r"C:\p\sub"),
            name: t!("ops.new_folder_name").into_owned(),
        }]
    );
    assert_eq!(at(&pinned, cx), Some(p(r"C:\p")));
    assert_eq!(tab_count(&ws, cx), 2);
}

/// A file typed in a pinned tab's path bar opens, and shows selected in its folder: in the
/// pinned tab when that is its folder, else in a tab on the folder (not on the file).
#[gpui::test]
fn a_file_typed_in_a_pinned_tab_opens_without_a_duplicate_tab(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\p", vec![file("a.txt", 1), file("notes.txt", 1)]);
    fs.insert_dir(r"C:\q", vec![file("x.txt", 1), file("y.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    let (ws, cx) = setup_workspace_with(cx, fs, Arc::clone(&shell), r"C:\p");
    let pinned = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &pinned, "p", loaded(r"C:\p"));
    ws.update(cx, |ws, cx| ws.toggle_pin(0, cx));
    cx.run_until_parked();

    cx.simulate_keystrokes("ctrl-l");
    cx.simulate_input(r"C:\p\notes.txt");
    cx.simulate_keystrokes("enter");
    wait_shell_in(cx, "opened", || !shell.opened.lock().is_empty());
    wait_until(cx, &pinned, "selected", |e| {
        selected_name(e).as_deref() == Some("notes.txt")
    });
    assert_eq!(tab_count(&ws, cx), 1);
    assert_eq!(shell.opened.lock().as_slice(), [p(r"C:\p\notes.txt")]);

    cx.simulate_keystrokes("ctrl-l");
    cx.simulate_input(r"C:\q\y.txt");
    cx.simulate_keystrokes("enter");
    wait_shell_in(cx, "opened", || shell.opened.lock().len() == 2);
    let deadline = Instant::now() + Duration::from_secs(20);
    while tab_count(&ws, cx) < 2 {
        assert!(Instant::now() < deadline, "no tab opened");
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
    let q = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &q, "q with y selected", |e| {
        loaded(r"C:\q")(e) && selected_name(e).as_deref() == Some("y.txt")
    });
    assert_eq!(at(&pinned, cx), Some(p(r"C:\p")));
}

/// Dragging over a pinned tab's targets starts no countdown (there's nowhere it could go).
#[gpui::test]
fn no_spring_countdown_over_a_pinned_tab(cx: &mut TestAppContext) {
    let (ws, cx) = setup_workspace(cx, folders(&[r"C:\p", r"C:\p\sub"]), r"C:\p");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "p", loaded(r"C:\p"));
    let hover = |cx: &mut VisualTestContext, inside: bool| {
        let target = crate::spring::Target::Explorer(view.downgrade());
        cx.update(|window, cx| {
            crate::spring::hover_at(
                "crumb:test".into(),
                crate::spring::Action::Open(p(r"C:\p\sub")),
                target,
                inside,
                gpui::point(gpui::px(10.), gpui::px(10.)),
                window,
                cx,
            );
            crate::spring::pending_key(cx)
        })
    };
    assert_eq!(hover(cx, true).as_deref(), Some("crumb:test"));
    assert_eq!(hover(cx, false), None);
    ws.update(cx, |ws, cx| ws.toggle_pin(0, cx));
    cx.run_until_parked();
    assert_eq!(hover(cx, true), None);
}

/// Middle click on a folder already open in a tab: that tab flashes instead of nothing
/// happening.
#[gpui::test]
fn a_folder_already_open_flashes_its_tab(cx: &mut TestAppContext) {
    let (ws, cx) = setup_workspace(cx, folders(&[r"C:\a", r"C:\b"]), r"C:\a");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "a", loaded(r"C:\a"));
    open_tabs(&ws, cx, &[r"C:\b"]);
    ws.update_in(cx, |ws, window, cx| ws.activate(0, window, cx));
    assert_eq!(ws.update(cx, |ws, _| ws.tab_flash_for_test(1)), None);
    let middle_click_b = |cx: &mut VisualTestContext| {
        first.update(cx, |_, cx| {
            cx.emit(ExplorerEvent::OpenInNewTab {
                path: p(r"C:\B"),
                activate: false,
            });
        });
        cx.run_until_parked();
    };
    middle_click_b(cx);
    assert_eq!((tab_count(&ws, cx), active(&ws, cx)), (2, 0));
    let flash = ws.update(cx, |ws, _| ws.tab_flash_for_test(1));
    assert!(flash.is_some());
    assert_eq!(ws.update(cx, |ws, _| ws.tab_flash_for_test(0)), None);
    // Again: a new flash.
    middle_click_b(cx);
    assert_ne!(ws.update(cx, |ws, _| ws.tab_flash_for_test(1)), flash);
}

/// A saved workspace's pinned tab in another spelling of an open pinned tab's folder isn't
/// opened a second time.
#[gpui::test]
fn saved_workspaces_match_pinned_tabs_in_any_spelling(cx: &mut TestAppContext) {
    use crate::settings::SessionTab;
    let (ws, cx) = setup_workspace(cx, folders(&[r"C:\Work", r"C:\x"]), r"C:\Work");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "work", loaded(r"C:\Work"));
    ws.update(cx, |ws, cx| ws.toggle_pin(0, cx));
    let tab = |path: &str, pinned: bool| SessionTab {
        workspace: None,
        groups: Vec::new(),
        searches: Vec::new(),
        panes: vec![p(path)],
        active_pane: 0,
        ratio: 0.5,
        pinned,
        synced: false,
        home: false,
        page: None,
        other: serde_json::Map::new(),
    };
    let tabs = vec![tab(r"c:\work\", true), tab(r"C:\x", false)];
    cx.update(|_, cx| {
        WorkspaceStore::global(cx).update(cx, |s, cx| {
            s.update(|w| w.save("Spelled", tabs, 1), cx).expect("saved");
        });
    });
    ws.update_in(cx, |ws, window, cx| {
        ws.open_saved_workspace("Spelled", window, cx);
    });
    cx.run_until_parked();
    ws.update(cx, |ws, cx| {
        assert_eq!(
            all_pane_paths(ws, cx),
            [vec![p(r"C:\Work")], vec![p(r"C:\x")]]
        );
        assert_eq!(pinned_tabs(ws, cx), [true, false]);
    });
}

/// A pinned split tab keeps both folders: a move on either side opens a new tab, and
/// synchronized browsing can't be turned on there.
#[gpui::test]
fn a_pinned_split_tab_keeps_both_sides(cx: &mut TestAppContext) {
    let fs = folders(&[r"C:\l", r"C:\l\sub", r"C:\r", r"C:\r\sub"]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\l");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "l", loaded(r"C:\l"));
    let (left, right) = split_to(&ws, cx, r"C:\r");
    ws.update(cx, |ws, cx| ws.toggle_pin(0, cx));
    cx.run_until_parked();
    cx.dispatch_action(ToggleSyncBrowsing);
    cx.run_until_parked();
    assert_eq!(ws.update(cx, |ws, cx| synced_tabs(ws, cx)), [false]);

    right.update(cx, |e, cx| e.navigate(p(r"C:\r\sub"), NavKind::New, cx));
    cx.run_until_parked();
    let new = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &new, r"r\sub in a new tab", loaded(r"C:\r\sub"));
    assert_eq!(tab_count(&ws, cx), 2);
    assert_eq!(at(&left, cx), Some(p(r"C:\l")));
    assert_eq!(at(&right, cx), Some(p(r"C:\r")));
}

/// Home and sidebar folder choices respect a pinned tab's folder.
#[gpui::test]
fn a_page_over_a_pinned_tab_opens_folders_beside_it(cx: &mut TestAppContext) {
    let fs = folders(&[r"C:\p", r"C:\other", r"C:\third"]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\p");
    let pinned = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &pinned, "p", loaded(r"C:\p"));
    ws.update(cx, |ws, cx| ws.toggle_pin(0, cx));
    cx.run_until_parked();

    open_home(cx, false);
    open_from_home(cx, &p(r"C:\other"));
    cx.run_until_parked();
    assert_eq!(tab_count(&ws, cx), 2);
    assert_eq!(at(&pinned, cx), Some(p(r"C:\p")));

    ws.update_in(cx, |ws, window, cx| ws.activate(0, window, cx));
    favorite_tiles(cx, &[r"C:\third"]);
    click_tile(cx, "third", gpui::Modifiers::none());
    cx.run_until_parked();
    ws.update(cx, |ws, cx| {
        assert_eq!(
            tab_paths(ws, cx),
            [Some(p(r"C:\p")), Some(p(r"C:\third")), Some(p(r"C:\other"))]
        );
    });
}

/// Home from a pinned tab opens in a new tab, as any other place does from there; the pinned tab
/// keeps showing its folder (#1558).
#[gpui::test]
#[cfg_attr(not(windows), ignore = "written with Windows paths")]
fn home_from_a_pinned_tab_opens_in_a_new_tab(cx: &mut TestAppContext) {
    let fs = folders(&[r"C:\p"]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\p");
    let pinned = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &pinned, "p", loaded(r"C:\p"));
    ws.update(cx, |ws, cx| ws.toggle_pin(0, cx));
    cx.run_until_parked();

    open_home(cx, false);
    cx.run_until_parked();
    assert_eq!(tab_count(&ws, cx), 2, "Home has a tab of its own");
    assert_eq!(active(&ws, cx), 1);
    assert_eq!(shown_page(cx), Some(t!("home.title").into_owned()));
    ws.update_in(cx, |ws, window, cx| ws.activate(0, window, cx));
    cx.run_until_parked();
    assert_eq!(shown_page(cx), None, "the pinned tab shows its folder");
    assert_eq!(at(&pinned, cx), Some(p(r"C:\p")));
}

/// Up from a pinned tab opens the parent in a new tab with the folder it came from selected.
#[gpui::test]
fn up_from_a_pinned_tab_selects_where_it_came_from(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\p", vec![dir("a"), dir("sub"), dir("z")]);
    fs.insert_many(r"C:\p\sub", 1);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\p\sub");
    let pinned = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &pinned, "sub", loaded(r"C:\p\sub"));
    ws.update(cx, |ws, cx| ws.toggle_pin(0, cx));
    cx.run_until_parked();
    cx.simulate_keystrokes("alt-up");
    cx.run_until_parked();
    let up = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &up, "p with sub selected", |e| {
        loaded(r"C:\p")(e) && selected_name(e).as_deref() == Some("sub")
    });
    assert_eq!(at(&pinned, cx), Some(p(r"C:\p\sub")));
}

/// Pins brought back by a session or by Ctrl+Shift+T keep their folders too.
#[gpui::test]
fn restored_pinned_tabs_are_locked(cx: &mut TestAppContext) {
    use crate::settings::{Session, SessionTab};
    let fs = folders(&[r"C:\p", r"C:\q"]);
    iris_core::fs::mark_ui_thread();
    rust_i18n::set_locale("en");
    cx.executor().allow_parking();
    cx.update(|cx| {
        crate::text_input::bind_keys(cx);
        crate::explorer::bind_keys(cx);
        crate::workspace::bind_keys(cx);
    });
    let tab = |path: &str, pinned: bool| SessionTab {
        workspace: None,
        groups: Vec::new(),
        searches: Vec::new(),
        panes: vec![p(path)],
        active_pane: 0,
        ratio: 0.5,
        pinned,
        synced: false,
        home: false,
        page: None,
        other: serde_json::Map::new(),
    };
    let session = Session {
        workspace: None,
        tabs: vec![tab(r"C:\p", true), tab(r"C:\q", false)],
        active: 0,
        other: serde_json::Map::new(),
    };
    let services = Services {
        fs,
        shell: Arc::new(FakeShell::default()),
        remotes: crate::remote_shell::test_remotes(),
    };
    let (ws, cx) = cx.add_window_view(move |window, cx| {
        Workspace::new(
            services,
            p(r"C:\p"),
            false,
            Some(session),
            None,
            Instant::now(),
            window,
            cx,
        )
    });
    cx.run_until_parked();
    let locks = |cx: &mut VisualTestContext| {
        ws.update(cx, |ws, cx| {
            ws.tab_views()
                .map(|v| v.read(cx).locked)
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(locks(cx), [true, false]);

    ws.update_in(cx, |ws, window, cx| ws.close_tab(0, window, cx));
    cx.run_until_parked();
    assert_eq!(locks(cx), [false]);
    cx.simulate_keystrokes("ctrl-shift-t");
    cx.run_until_parked();
    assert_eq!(ws.update(cx, |ws, cx| pinned_tabs(ws, cx)), [true, false]);
    assert_eq!(locks(cx), [true, false]);
}

/// The back and forward buttons name the folder they go to, and follow the history; a button
/// that is off keeps the plain tooltip.
#[gpui::test]
fn back_and_forward_tooltips_name_the_destination(cx: &mut TestAppContext) {
    rust_i18n::set_locale("en");
    let fs = folders(&[r"C:\a", r"C:\b", r"C:\c"]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\a");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "a", loaded(r"C:\a"));
    screen::connect(cx);
    // The buttons are named by their tooltips, which end with their key.
    let tips = |cx: &mut VisualTestContext| {
        let screen = screen::Screen::read(cx);
        let named = |key: &str| {
            let found: Vec<String> = screen
                .with_role("Button")
                .map(|b| b.label().to_owned())
                .filter(|label| label.ends_with(key))
                .collect();
            assert_eq!(found.len(), 1, "one button with {key}: {found:?}");
            found[0].clone()
        };
        let back = named("(Alt+←)");
        let forward = view.update(cx, |v, _| {
            v.history_next(false)
                .as_ref()
                .map(crate::workspace::history_location_name)
        });
        (back, forward)
    };
    assert_eq!(tips(cx), ("Back (Alt+←)".to_owned(), None));
    for dir in [r"C:\b", r"C:\c"] {
        view.update(cx, |e, cx| e.navigate(p(dir), NavKind::New, cx));
        wait_until(cx, &view, dir, loaded(dir));
    }
    assert_eq!(tips(cx), ("Back to b (Alt+←)".to_owned(), None));
    view.update_in(cx, |e, window, cx| {
        e.go_back(&crate::explorer::GoBack, window, cx);
    });
    wait_until(cx, &view, "back", loaded(r"C:\b"));
    assert_eq!(tips(cx), ("Back to a (Alt+←)".to_owned(), Some("c".into())));
    view.update_in(cx, |v, window, cx| {
        v.go_forward(&crate::explorer::GoForward, window, cx);
    });
    wait_until(cx, &view, "forward", loaded(r"C:\c"));
}

/// A tab row's element id (which holds its hover and tooltip state) follows the tab through a
/// reorder, so a moved tab never shows another tab's path.
#[gpui::test]
fn a_tab_row_id_follows_the_tab_through_a_reorder(cx: &mut TestAppContext) {
    let fs = folders(&[r"C:\a", r"C:\b"]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\a");
    change(cx, |st| {
        st.tab_layout = crate::settings::TabLayout::Vertical;
    });
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "load", loaded(r"C:\a"));
    open_tabs(&ws, cx, &[r"C:\b"]);
    let (id_a, id_b) = ws.update(cx, |ws, _| (ws.tab_row_id(0), ws.tab_row_id(1)));
    assert_ne!(id_a, id_b);
    drag_tab_up(cx, 1, 0);
    ws.update(cx, |ws, cx| {
        assert_eq!(ws.tab_row_id(0), id_b, "b moved to the top with its id");
        assert_eq!(ws.tab_row_id(1), id_a);
        assert_eq!(ws.tab_tip(0, cx).as_deref(), Some(r"C:\b"));
        assert_eq!(ws.tab_tip(1, cx).as_deref(), Some(r"C:\a"));
    });
}

/// A tab in the sidebar shows its folder's full path on hover; a split tab lists both sides.
#[gpui::test]
fn a_tab_tooltip_is_the_full_path(cx: &mut TestAppContext) {
    let fs = folders(&[r"C:\a\x", r"C:\b"]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\a\x");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "load", loaded(r"C:\a\x"));
    open_tabs(&ws, cx, &[r"C:\b"]);
    ws.update(cx, |ws, cx| {
        assert_eq!(ws.tab_tip(0, cx).as_deref(), Some(r"C:\a\x"));
        assert_eq!(ws.tab_tip(1, cx).as_deref(), Some(r"C:\b"));
        assert_eq!(ws.tab_tip(2, cx), None);
    });
    open_home(cx, true);
    cx.run_until_parked();
    ws.update(cx, |ws, cx| {
        let tip = ws.tab_tip(ws.active, cx);
        assert_eq!(tip, Some(rust_i18n::t!("home.title").into_owned()));
    });
}

#[gpui::test]
fn tab_preview_slides_in_and_eases_between_tabs_in_both_layouts(cx: &mut TestAppContext) {
    use crate::settings::TabLayout;
    use gpui::{Modifiers, px, size};
    use std::time::Duration;

    struct ResetMotion;
    impl Drop for ResetMotion {
        fn drop(&mut self) {
            crate::motion::force_for_test(false);
        }
    }

    let fs = FakeFs::new();
    fs.insert_dir(r"C:\active", vec![file("active-only.txt", 1)]);
    fs.insert_dir(r"C:\first", vec![file("first-only.txt", 1)]);
    fs.insert_dir(
        r"C:\second",
        vec![file("second-only.txt", 1), file("extra.txt", 1)],
    );
    let (ws, cx) = setup_workspace(cx, fs, r"C:\active");
    settle(cx);
    open_tabs(&ws, cx, &[r"C:\first", r"C:\second"]);
    ws.update_in(cx, |ws, window, cx| ws.activate(0, window, cx));
    cx.simulate_resize(size(px(1200.), px(760.)));
    let _reset = ResetMotion;
    let advance = |cx: &mut VisualTestContext, millis| {
        cx.executor().advance_clock(Duration::from_millis(millis));
        settle(cx);
    };
    let hover = |cx: &mut VisualTestContext, tab: &'static str| {
        let at = cx.debug_bounds(tab).unwrap().center();
        cx.simulate_mouse_move(at, None, Modifiers::none());
        settle(cx);
    };

    for layout in [TabLayout::Horizontal, TabLayout::Vertical] {
        change(cx, move |s| s.tab_layout = layout);
        settle(cx);
        crate::motion::force_for_test(true);
        let horizontal = layout == TabLayout::Horizontal;
        let preview = |cx: &mut VisualTestContext| {
            cx.debug_bounds("tab-preview")
                .expect("preview after the hover delay")
        };
        let reveal_axis = |b: gpui::Bounds<gpui::Pixels>| {
            if horizontal { b.top() } else { b.left() }
        };
        let travel_axis = |b: gpui::Bounds<gpui::Pixels>| {
            if horizontal { b.left() } else { b.top() }
        };
        hover(cx, "tab-1");
        advance(cx, 300);
        assert!(cx.debug_bounds("tab-preview").is_none());
        advance(cx, 130);
        let opening = reveal_axis(preview(cx));
        let tab = cx.debug_bounds("tab-1").unwrap();
        let edge = if horizontal {
            tab.bottom()
        } else {
            tab.right()
        };
        assert!(opening >= edge - px(1.));
        advance(cx, 55);
        let reveal_quarter = reveal_axis(preview(cx));
        advance(cx, 55);
        let reveal_half = reveal_axis(preview(cx));
        advance(cx, 110);
        let first = preview(cx);
        assert!(opening < reveal_quarter && reveal_quarter < reveal_half);
        assert!(reveal_half < reveal_axis(first));
        assert!(reveal_quarter - opening > reveal_half - reveal_quarter);
        assert!(cx.debug_bounds("tab-preview-file-first-only.txt").is_some());

        hover(cx, "tab-2");
        assert!(cx.debug_bounds("tab-preview-file-first-only.txt").is_none());
        assert!(
            cx.debug_bounds("tab-preview-file-second-only.txt")
                .is_some()
        );
        assert_eq!(preview(cx), first, "switching starts at the previous pose");
        advance(cx, 55);
        let quarter = preview(cx);
        advance(cx, 55);
        let mid = preview(cx);
        advance(cx, 110);
        let second = preview(cx);
        let (a, b, c, d) = (
            travel_axis(first),
            travel_axis(quarter),
            travel_axis(mid),
            travel_axis(second),
        );
        assert!(a < b && b < c && c < d);
        assert!(b - a > c - b);
        assert!(first.size.height < mid.size.height && mid.size.height < second.size.height);
        assert_eq!(active(&ws, cx), 0);

        hover(cx, "tab-0");
        advance(cx, 450);
        assert!(cx.debug_bounds("tab-preview").is_none());
    }
}

#[gpui::test]
fn tab_preview_shows_both_split_panes_from_the_collapsed_sidebar(cx: &mut TestAppContext) {
    use gpui::Modifiers;
    use std::time::Duration;

    let fs = FakeFs::new();
    fs.insert_dir(r"C:\left", vec![file("left.txt", 1)]);
    fs.insert_dir(r"C:\right", vec![file("right.txt", 1)]);
    fs.insert_dir(r"C:\other", vec![file("other.txt", 1)]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\left");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "left", loaded(r"C:\left"));
    split_to(&ws, cx, r"C:\right");
    open_tabs(&ws, cx, &[r"C:\other"]);
    change(cx, |s| {
        s.tab_layout = crate::settings::TabLayout::Vertical;
        s.set_sidebar_collapsed(true);
        s.sidebar_peek = false;
    });
    settle(cx);
    let anchor = cx.debug_bounds("rail-tab-0").expect("the collapsed tab");
    cx.simulate_mouse_move(anchor.center(), None, Modifiers::none());
    settle(cx);
    cx.executor().advance_clock(Duration::from_millis(420));
    settle(cx);
    assert!(cx.debug_bounds("tab-preview").unwrap().left() >= anchor.right());
    assert!(cx.debug_bounds("tab-preview-file-left.txt").is_some());
    assert!(cx.debug_bounds("tab-preview-file-right.txt").is_some());
    assert!(cx.debug_bounds("tab-preview-file-other.txt").is_none());
    assert_eq!(active(&ws, cx), 1);
}

/// #530: "+" or Ctrl+T set to Home while the tab shows Home: both tabs show Home, the first one
/// doesn't fall back to the folder under it.
#[gpui::test]
fn a_new_home_tab_leaves_the_home_tab_it_came_from(cx: &mut TestAppContext) {
    use crate::settings::NewTabAction;
    let (ws, cx) = setup_workspace(cx, folders(&[r"C:\a"]), r"C:\a");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "load", loaded(r"C:\a"));
    change(cx, |s| s.new_tab = NewTabAction::Home);
    let home = t!("home.title").into_owned();
    start_on_home(&ws, cx);
    cx.run_until_parked();

    cx.simulate_keystrokes("ctrl-t");
    cx.run_until_parked();
    ws.update(cx, |ws, _| {
        assert_eq!(ws.active, 1);
    });
    assert_eq!(tab_names(cx), [home.clone(), home.clone()]);

    // Switching between them keeps both on Home.
    for ix in [0, 1, 0] {
        ws.update_in(cx, |ws, window, cx| ws.activate(ix, window, cx));
        cx.run_until_parked();
        assert_eq!(shown_page(cx), Some(home.clone()));
        assert_eq!(tab_names(cx), [home.clone(), home.clone()]);
    }

    // Closing one leaves the other on Home.
    ws.update_in(cx, |ws, window, cx| ws.close_tab(1, window, cx));
    cx.run_until_parked();
    assert_eq!(tab_names(cx), std::slice::from_ref(&home));
    assert_eq!(shown_page(cx), Some(home));
}

/// #581: clicking Home in the sidebar while a Home tab shows closes nothing, and "+" goes on
/// appending at the end of the tabs.
#[gpui::test]
fn the_sidebar_home_row_closes_no_home_tab(cx: &mut TestAppContext) {
    use crate::settings::NewTabAction;
    let (ws, cx) = setup_workspace(cx, folders(&[r"C:\a"]), r"C:\a");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "load", loaded(r"C:\a"));
    change(cx, |s| s.new_tab = NewTabAction::Home);
    let home = t!("home.title").into_owned();
    start_on_home(&ws, cx);
    cx.run_until_parked();
    for _ in 0..2 {
        cx.simulate_keystrokes("ctrl-t");
        cx.run_until_parked();
    }
    cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(800.)));
    for _ in 0..3 {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }
    let all_home = vec![home.clone(); 3];
    ws.update(cx, |ws, _| {
        assert_eq!(ws.active, 2);
    });
    assert_eq!(tab_names(cx), all_home);

    // On the last Home tab, then on the first: the row shows Home and closes nothing.
    for tab in [2, 0] {
        ws.update_in(cx, |ws, window, cx| ws.activate(tab, window, cx));
        cx.run_until_parked();
        let row = cx.debug_bounds("open-home").expect("the Home row is drawn");
        cx.simulate_click(row.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        ws.update(cx, |ws, _| {
            assert_eq!(ws.active, tab, "the tab stays");
        });
        assert_eq!(tab_names(cx), all_home, "no tab closed");
        assert_eq!(shown_page(cx), Some(home.clone()));
    }

    // "+" from the last tab appends at the end.
    ws.update_in(cx, |ws, window, cx| ws.activate(2, window, cx));
    cx.run_until_parked();
    let row = cx.debug_bounds("open-home").expect("the Home row is drawn");
    cx.simulate_click(row.center(), gpui::Modifiers::none());
    cx.simulate_keystrokes("ctrl-t");
    cx.run_until_parked();
    ws.update(cx, |ws, _| {
        assert_eq!(ws.active, 3, "the new tab is the last one");
    });
    assert_eq!(tab_names(cx), vec![home; 4]);
}

/// #530: each Home tab has its own history. Back in one tab leaves the other on Home.
#[gpui::test]
fn back_on_one_home_tab_does_not_touch_the_other(cx: &mut TestAppContext) {
    use crate::settings::NewTabAction;
    let (ws, cx) = setup_workspace(cx, folders(&[r"C:\a", r"C:\b"]), r"C:\a");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "a", loaded(r"C:\a"));
    go(&first, cx, r"C:\b");
    change(cx, |s| s.new_tab = NewTabAction::Home);
    let home = t!("home.title").into_owned();
    // Home over b: its history has Home after b. A second tab starts on Home.
    open_home(cx, false);
    cx.simulate_keystrokes("ctrl-t");
    cx.run_until_parked();
    let second = ws.update(cx, |ws, _| ws.active_view().clone());
    assert_eq!(tab_names(cx), [home.clone(), home.clone()]);
    assert!(!second.update(cx, |e, _| e.can_go(true)), "Home starts it");

    // The second tab has nothing before Home: Back does nothing, the first tab stays on Home.
    cx.update(|window, cx| {
        second.update(cx, |e, cx| e.go_back(&crate::explorer::GoBack, window, cx));
    });
    cx.run_until_parked();
    assert_eq!(tab_names(cx), [home.clone(), home.clone()]);

    // Back in the first tab goes to b; the second tab is still on Home.
    ws.update_in(cx, |ws, window, cx| ws.activate(0, window, cx));
    cx.update(|window, cx| {
        first.update(cx, |e, cx| e.go_back(&crate::explorer::GoBack, window, cx));
    });
    cx.run_until_parked();
    assert_eq!(shown_page(cx), None);
    assert_eq!(tab_names(cx), ["b".to_owned(), home.clone()]);
    ws.update_in(cx, |ws, window, cx| ws.activate(1, window, cx));
    cx.run_until_parked();
    assert_eq!(shown_page(cx), Some(home));
}

/// #530: a session with several Home tabs brings each of them back, and saves them again.
#[gpui::test]
fn session_restore_brings_back_several_home_tabs(cx: &mut TestAppContext) {
    use crate::settings::{Session, SessionTab};
    let fs = folders(&[r"C:\p", r"C:\q", r"C:\r"]);
    iris_core::fs::mark_ui_thread();
    rust_i18n::set_locale("en");
    cx.executor().allow_parking();
    let tab = |path: &str, home: bool| SessionTab {
        workspace: None,
        groups: Vec::new(),
        searches: Vec::new(),
        panes: vec![p(path)],
        active_pane: 0,
        ratio: 0.5,
        pinned: false,
        synced: false,
        home,
        page: None,
        other: serde_json::Map::new(),
    };
    let session = Session {
        workspace: None,
        tabs: vec![tab(r"C:\p", true), tab(r"C:\q", true), tab(r"C:\r", false)],
        active: 0,
        other: serde_json::Map::new(),
    };
    let services = Services {
        fs,
        shell: Arc::new(FakeShell::default()),
        remotes: crate::remote_shell::test_remotes(),
    };
    let (ws, cx) = cx.add_window_view(move |window, cx| {
        Workspace::new(
            services,
            p(r"C:\p"),
            false,
            Some(session),
            None,
            Instant::now(),
            window,
            cx,
        )
    });
    cx.run_until_parked();
    let home = t!("home.title").into_owned();
    ws.update(cx, |ws, cx| {
        let saved: Vec<bool> = ws
            .session_snapshot(cx)
            .tabs
            .iter()
            .map(|t| t.home)
            .collect();
        assert_eq!(saved, [true, true, false]);
    });
    assert_eq!(tab_names(cx), [home.clone(), home, "r".to_owned()]);
}

/// Older sessions can contain Settings tabs. Restore the file tabs and the Recycle Bin.
#[gpui::test]
fn session_restore_skips_legacy_settings_tabs(cx: &mut TestAppContext) {
    use crate::settings::{Session, SessionPage, SessionTab};
    let fs = folders(&[r"C:\p", r"C:\q", r"C:\r"]);
    iris_core::fs::mark_ui_thread();
    rust_i18n::set_locale("en");
    cx.executor().allow_parking();
    let tab = |path: &str, page: Option<SessionPage>| SessionTab {
        workspace: None,
        groups: Vec::new(),
        searches: Vec::new(),
        panes: vec![p(path)],
        active_pane: 0,
        ratio: 0.5,
        pinned: false,
        synced: false,
        home: false,
        page,
        other: serde_json::Map::new(),
    };
    let session = Session {
        workspace: None,
        tabs: vec![
            tab(r"C:\p", None),
            tab(r"C:\p", Some(SessionPage::Settings)),
            tab(r"C:\q", Some(SessionPage::Recycle)),
            tab(r"C:\r", None),
        ],
        active: 1,
        other: serde_json::Map::new(),
    };
    let services = Services {
        fs,
        shell: Arc::new(FakeShell::default()),
        remotes: crate::remote_shell::test_remotes(),
    };
    let restore = session;
    let (ws, cx) = cx.add_window_view(move |window, cx| {
        Workspace::new(
            services,
            p(r"C:\p"),
            false,
            Some(restore),
            None,
            Instant::now(),
            window,
            cx,
        )
    });
    cx.run_until_parked();
    ws.update(cx, |ws, cx| {
        let saved: Vec<Option<SessionPage>> = ws
            .session_snapshot(cx)
            .tabs
            .iter()
            .map(|t| t.page)
            .collect();
        assert_eq!(saved, [None, Some(SessionPage::Recycle), None]);
        assert_eq!(ws.active, 0);
    });
    assert_eq!(
        tab_names(cx),
        [
            "p".to_owned(),
            t!("recycle.title").into_owned(),
            "r".to_owned()
        ]
    );
    assert!(cx.debug_bounds("settings-dialog").is_none());
}

/// Middle click opens the Recycle Bin in the background. Settings opens from a normal click.
#[gpui::test]
fn middle_click_opens_pages_in_background_tabs(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_many(r"C:\a", 1);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\a");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "load", loaded(r"C:\a"));
    middle_click_drawn(cx, "open-settings");
    cx.run_until_parked();
    assert_eq!(active(&ws, cx), 0, "the tab shown stays shown");
    assert_eq!(tab_names(cx), ["a"]);
    assert!(cx.debug_bounds("settings-dialog").is_none());
    middle_click_drawn(cx, "open-recycle");
    middle_click_drawn(cx, "open-settings");
    cx.run_until_parked();
    assert_eq!(active(&ws, cx), 0);
    assert_eq!(
        tab_names(cx),
        ["a".to_owned(), t!("recycle.title").into_owned()]
    );
}

/// #591: Ctrl+middle click opens Home or the Recycle Bin in a new tab and switches to it.
#[gpui::test]
fn ctrl_middle_click_opens_pages_in_front_tabs(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton};
    let fs = FakeFs::new();
    fs.insert_many(r"C:\a", 1);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\a");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "load", loaded(r"C:\a"));
    let ctrl_middle = |cx: &mut VisualTestContext, selector: &'static str| {
        cx.run_until_parked();
        let at = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} should be drawn"))
            .center();
        cx.simulate_mouse_down(at, MouseButton::Middle, Modifiers::control());
        cx.simulate_mouse_up(at, MouseButton::Middle, Modifiers::control());
        cx.run_until_parked();
    };
    ctrl_middle(cx, "open-home");
    assert_eq!(
        active(&ws, cx),
        1,
        "Ctrl+middle click on Home switches to its tab"
    );
    ws.update_in(cx, |ws, window, cx| ws.activate(0, window, cx));
    ctrl_middle(cx, "open-recycle");
    assert_eq!(
        active(&ws, cx),
        2,
        "Ctrl+middle click on the Recycle Bin switches to it"
    );
    ws.update_in(cx, |ws, window, cx| ws.activate(0, window, cx));
    ctrl_middle(cx, "open-settings");
    assert_eq!(active(&ws, cx), 0);
    click_drawn_with(cx, "open-settings", Modifiers::control());
    assert!(cx.debug_bounds("settings-dialog").is_some());
    assert_eq!(ws.update(cx, |ws, _| ws.tab_views().count()), 3);
    assert_eq!(active(&ws, cx), 0);
}

/// #591: Ctrl+click on Home or the Recycle Bin opens the page in a new tab behind the
/// one shown, as it does for a folder; Ctrl+Shift+click opens it in front.
#[gpui::test]
fn ctrl_click_opens_pages_in_background_tabs(cx: &mut TestAppContext) {
    use gpui::Modifiers;
    let fs = FakeFs::new();
    fs.insert_many(r"C:\a", 1);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\a");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "load", loaded(r"C:\a"));
    for selector in ["open-home", "open-recycle"] {
        click_drawn_with(cx, selector, Modifiers::control());
        assert_eq!(
            active(&ws, cx),
            0,
            "Ctrl+click on {selector} leaves the tab shown"
        );
    }
    assert_eq!(
        tab_names(cx),
        [
            "a".to_owned(),
            t!("home.title").into_owned(),
            t!("recycle.title").into_owned(),
        ]
    );
    click_drawn_with(cx, "open-home", Modifiers::control_shift());
    assert_eq!(
        active(&ws, cx),
        3,
        "Ctrl+Shift+click switches to the new Home tab"
    );
    assert_eq!(tab_names(cx).len(), 4);
}

/// A narrow split keeps Type accessible by scrolling without changing the saved order.
#[gpui::test]
fn split_panes_show_the_type_column_when_there_is_room(cx: &mut TestAppContext) {
    use crate::prefs::Col;
    let fs = folders(&[r"C:\a", r"C:\b"]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\a");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "load", loaded(r"C:\a"));
    cx.simulate_resize(gpui::size(gpui::px(2400.), gpui::px(900.)));
    split_to(&ws, cx, r"C:\b");
    cx.run_until_parked();
    // Each pane has its own header; both are as wide, so they show the same columns.
    let types = |cx: &mut VisualTestContext| {
        let name = Col::Type.label().into_owned();
        super::tests_columns::header_read(cx)
            .iter()
            .filter(|header| **header == name)
            .count()
    };
    assert_eq!(types(cx), 2, "a wide split pane shows Type");
    cx.simulate_resize(gpui::size(gpui::px(900.), gpui::px(900.)));
    cx.run_until_parked();
    assert_eq!(types(cx), 2, "a narrow one keeps Type at the end");
    first.update(cx, |v, _| {
        assert_eq!(v.detail_columns().last(), Some(Col::Type));
    });
    cx.simulate_resize(gpui::size(gpui::px(2400.), gpui::px(900.)));
    cx.run_until_parked();
    first.update(cx, |v, _| {
        let order: Vec<_> = crate::prefs::order()
            .into_iter()
            .filter(|col| col.shown())
            .collect();
        assert_eq!(v.detail_columns().collect::<Vec<_>>(), order);
    });
}

/// Tabs drag with the favorites' reorder (`iris_ui::reorder`): the dragged tab's place stays
/// empty while its copy follows the pointer, the tab it passes slides into its new place, and let
/// go over its own empty place it stays there (not sent to the end), gliding in from under the
/// pointer.
#[gpui::test]
fn tabs_reorder_with_the_shared_drag(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton, point, px};
    crate::motion::force_for_test(true);
    let fs = FakeFs::new();
    for dir in [r"C:\a", r"C:\b", r"C:\c"] {
        fs.insert_many(dir, 1);
    }
    let (ws, cx) = setup_workspace(cx, fs, r"C:\a");
    change(cx, |st| {
        st.tab_layout = crate::settings::TabLayout::Vertical;
    });
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "load", loaded(r"C:\a"));
    open_tabs(&ws, cx, &[r"C:\b", r"C:\c"]);
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(220));
    settle(cx);
    let second = cx.debug_bounds("tab-1").expect("tab b");

    start_tab_drag(cx, 0);
    settle(cx);
    assert!(
        ws.update(cx, |ws, _| ws.tab_lifted_for_test(0)),
        "a's place is left empty"
    );
    // Past b's middle: a takes its place and b slides up into a's.
    let over = point(second.center().x, second.center().y + px(4.));
    cx.simulate_mouse_move(over, Some(MouseButton::Left), Modifiers::none());
    settle(cx);
    ws.update(cx, |ws, cx| {
        assert_eq!(
            tab_paths(ws, cx),
            [Some(p(r"C:\b")), Some(p(r"C:\a")), Some(p(r"C:\c"))]
        );
    });
    let slide = ws.update(cx, |ws, _| ws.tab_slide_from_for_test(0));
    assert!(
        slide.is_some_and(|(dx, dy)| dx.abs() < 0.5 && dy > 0.),
        "b slides up from below: {slide:?}"
    );

    // Let go over its own place, where only the slot is drawn.
    let at = point(second.center().x + px(6.), second.center().y + px(6.));
    cx.simulate_mouse_move(at, Some(MouseButton::Left), Modifiers::none());
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    ws.update(cx, |ws, cx| {
        assert_eq!(
            tab_paths(ws, cx),
            [Some(p(r"C:\b")), Some(p(r"C:\a")), Some(p(r"C:\c"))],
            "it stays where it was let go"
        );
        assert!(!ws.tab_lifted_for_test(1), "put back once let go");
    });
    assert!(
        ws.update(cx, |ws, _| ws.tab_slide_from_for_test(1))
            .is_some(),
        "it glides into its place from under the pointer"
    );
    crate::motion::force_for_test(false);
}

/// #605: switching tabs is done at once, and the active tab's highlight travels from the tab
/// that was active to the new one instead of jumping; with animations off it doesn't travel.
#[gpui::test]
fn the_active_tab_highlight_travels_to_the_new_tab(cx: &mut TestAppContext) {
    crate::motion::force_for_test(true);
    let fs = FakeFs::new();
    for dir in [r"C:\a", r"C:\b"] {
        fs.insert_many(dir, 1);
    }
    let (ws, cx) = setup_workspace(cx, fs, r"C:\a");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "load", loaded(r"C:\a"));
    open_tabs(&ws, cx, &[r"C:\b"]);
    settle(cx);
    assert_eq!(active(&ws, cx), 1);
    let was = cx.debug_bounds("tab-1").expect("tab b");

    ws.update_in(cx, |ws, window, cx| ws.activate(0, window, cx));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert_eq!(active(&ws, cx), 0, "the switch itself is at once");
    let from = ws
        .update(cx, |ws, cx| ws.sidebar().read(cx).tab_glide())
        .expect("the highlight travels");
    assert!(
        (from.top() - was.top()).abs() < gpui::px(0.5)
            && (from.size.height - was.size.height).abs() < gpui::px(0.5),
        "from the tab that was active: {from:?} {was:?}"
    );

    crate::motion::force_for_test(false);
    settle(cx);
    ws.update_in(cx, |ws, window, cx| ws.activate(1, window, cx));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert_eq!(
        ws.update(cx, |ws, cx| ws.sidebar().read(cx).tab_glide()),
        None,
        "animations off: it is simply there"
    );
}

/// Switching layouts moves the sidebar below the full-width address row.
#[gpui::test]
fn horizontal_address_row_sits_above_home_after_switching_layouts(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_many(r"C:\a", 1);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\a");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "load", loaded(r"C:\a"));
    change(cx, |st| {
        st.tab_layout = crate::settings::TabLayout::Vertical;
    });
    settle(cx);
    assert!(cx.debug_bounds("address-row").is_none());
    assert_eq!(
        cx.debug_bounds("sidebar-column").unwrap().top(),
        cx.debug_bounds("title-row").unwrap().bottom()
    );
    change(cx, |st| {
        st.tab_layout = crate::settings::TabLayout::Horizontal;
    });
    settle(cx);
    let row = cx.debug_bounds("address-row").unwrap();
    assert_eq!(
        cx.debug_bounds("sidebar-column").unwrap().top(),
        row.bottom()
    );
    assert_eq!(
        cx.debug_bounds("open-home").unwrap().center().y,
        row.bottom() + crate::theme::h_ctx() / 2.
    );
    assert_eq!(
        cx.debug_bounds("path-bar").unwrap().center().y,
        row.center().y
    );
}

/// #599, #657: middle click opens Home in the background, on the full or collapsed sidebar.
#[gpui::test]
fn middle_click_on_home_opens_a_background_tab(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton};
    let fs = FakeFs::new();
    fs.insert_many(r"C:\a", 1);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\a");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "load", loaded(r"C:\a"));
    let set_collapsed = |cx: &mut VisualTestContext, collapsed: bool| {
        cx.update(|_, cx| {
            crate::settings::SettingsStore::global(cx).update(cx, |s, cx| {
                s.update(|st| st.sidebar_collapsed = collapsed, cx);
            });
        });
        settle(cx);
    };
    let middle_click = |cx: &mut VisualTestContext, selector: &'static str| {
        let at = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} drawn"))
            .center();
        cx.simulate_mouse_down(at, MouseButton::Middle, Modifiers::none());
        cx.simulate_mouse_up(at, MouseButton::Middle, Modifiers::none());
        cx.run_until_parked();
    };
    let home = t!("home.title").into_owned();
    let settings = t!("settings.title").into_owned();
    for (collapsed, home_at, settings_at) in [
        (false, "open-home".to_owned(), "open-settings".to_owned()),
        (true, format!("rail {home}"), format!("rail {settings}")),
    ] {
        // The tabs are read where the open sidebar lists them.
        let before = tab_names(cx).len();
        set_collapsed(cx, collapsed);
        // The selectors are leaked: a test's few strings, and `debug_bounds` wants 'static.
        let home_at: &'static str = Box::leak(home_at.into_boxed_str());
        let settings_at: &'static str = Box::leak(settings_at.into_boxed_str());
        middle_click(cx, home_at);
        middle_click(cx, settings_at);
        assert_eq!(active(&ws, cx), 0, "the tab shown stays shown");
        set_collapsed(cx, false);
        let titles = tab_names(cx);
        assert_eq!(titles.len(), before + 1);
        assert!(!titles.contains(&settings));
        assert!(titles.contains(&home), "collapsed: {collapsed}: {titles:?}");
        // Back to one folder tab for the next round.
        ws.update_in(cx, Workspace::close_all_tabs);
        cx.run_until_parked();
    }
}

/// #660: closing a Home or Recycle Bin tab and pressing Ctrl+Shift+T brings that page
/// back in a tab at its old place; a closed folder tab still comes back as a folder.
#[gpui::test]
fn reopening_a_closed_tab_brings_its_page_back(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_many(r"C:\a", 1);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\a");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "load", loaded(r"C:\a"));
    middle_click_drawn(cx, "open-home");
    middle_click_drawn(cx, "open-recycle");
    cx.run_until_parked();
    // Page tabs opened from the sidebar go to the end, in the order they were opened (#656).
    let expected = [
        "a".to_owned(),
        t!("home.title").into_owned(),
        t!("recycle.title").into_owned(),
    ];
    assert_eq!(tab_names(cx), expected);
    // Each page's tab, closed from the end, comes back in the same place showing its page.
    for ix in (1..=2).rev() {
        ws.update_in(cx, |ws, window, cx| ws.close_tab(ix, window, cx));
        cx.run_until_parked();
        assert_eq!(tab_names(cx).len(), expected.len() - 1);
        cx.simulate_keystrokes("ctrl-shift-t");
        cx.run_until_parked();
        assert_eq!(tab_names(cx), expected, "tab {ix} came back as its page");
        assert_eq!(active(&ws, cx), ix);
        assert_eq!(shown_page(cx), Some(expected[ix].clone()));
    }
    // A folder tab is still a folder.
    ws.update_in(cx, |ws, window, cx| ws.close_tab(0, window, cx));
    cx.run_until_parked();
    cx.simulate_keystrokes("ctrl-shift-t");
    cx.run_until_parked();
    assert_eq!(tab_names(cx), expected);
    assert_eq!(shown_page(cx), None);
}

/// #656: tabs opened fresh (Ctrl+T, the sidebar) go to the end; tabs opened from a tab's content
/// go right after it, in the order they were opened, until another tab is shown.
#[gpui::test]
fn new_tabs_go_to_the_end_and_tabs_from_content_follow_their_opener(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    for dir in [r"C:\a", r"C:\b", r"C:\c", r"C:\d"] {
        fs.insert_many(dir, 1);
    }
    for dir in ["x1", "x2", "x3", "y1", "y2"] {
        fs.insert_many(format!(r"C:\{dir}"), 1);
    }
    let (ws, cx) = setup_workspace(cx, fs, r"C:\a");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "load", loaded(r"C:\a"));
    open_tabs(&ws, cx, &[r"C:\b", r"C:\c"]);
    let paths = |ws: &Entity<Workspace>, cx: &mut VisualTestContext| -> Vec<String> {
        ws.update(cx, |ws, cx| {
            tab_paths(ws, cx)
                .into_iter()
                .map(|p| p.map_or_else(String::new, |p| p.display().to_string()))
                .collect()
        })
    };
    let show = |ws: &Entity<Workspace>, cx: &mut VisualTestContext, ix: usize| {
        ws.update_in(cx, |ws, window, cx| ws.activate(ix, window, cx));
        cx.run_until_parked();
    };
    let middle_click = |ws: &Entity<Workspace>, cx: &mut VisualTestContext, path: &str| {
        let view = ws.update(cx, |ws, _| ws.active_view().clone());
        view.update(cx, |_, cx| {
            cx.emit(ExplorerEvent::OpenInNewTab {
                path: p(path),
                activate: false,
            });
        });
        cx.run_until_parked();
    };

    // Ctrl+T with B shown: the new tab is last.
    show(&ws, cx, 1);
    cx.dispatch_action(NewTab);
    cx.run_until_parked();
    assert_eq!(
        paths(&ws, cx),
        [r"C:\a", r"C:\b", r"C:\c", r"C:\b"],
        "Ctrl+T appends"
    );
    ws.update_in(cx, |ws, window, cx| ws.close_tab(3, window, cx));
    cx.run_until_parked();

    // Three folders opened from B in the background: right after B, in click order.
    show(&ws, cx, 1);
    for dir in [r"C:\x1", r"C:\x2", r"C:\x3"] {
        middle_click(&ws, cx, dir);
    }
    assert_eq!(
        paths(&ws, cx),
        [r"C:\a", r"C:\b", r"C:\x1", r"C:\x2", r"C:\x3", r"C:\c"]
    );
    assert_eq!(active(&ws, cx), 1, "background tabs leave B shown");

    // From C (now at 5): right after C.
    show(&ws, cx, 5);
    middle_click(&ws, cx, r"C:\y1");
    middle_click(&ws, cx, r"C:\y2");
    assert_eq!(
        paths(&ws, cx),
        [
            r"C:\a", r"C:\b", r"C:\x1", r"C:\x2", r"C:\x3", r"C:\c", r"C:\y1", r"C:\y2"
        ]
    );

    // Back on B, a new run starts right after B.
    show(&ws, cx, 1);
    middle_click(&ws, cx, r"C:\d");
    assert_eq!(paths(&ws, cx)[2], r"C:\d", "switching tabs resets the run");

    // A page opened from the sidebar goes last.
    middle_click_drawn(cx, "open-settings");
    cx.run_until_parked();
    assert_eq!(ws.update(cx, |ws, _| ws.tab_views().count()), 9);
    assert!(cx.debug_bounds("settings-dialog").is_none());
    assert_eq!(active(&ws, cx), 1);
}

/// A pinned tab dragged into a split with another tab stays pinned, in its place: closing the
/// other side leaves it as the pinned tab instead of an ordinary one (#1300).
#[gpui::test]
fn a_pinned_tab_dragged_into_a_split_stays_pinned(cx: &mut TestAppContext) {
    let fs = folders(&[r"C:\a", r"C:\b", r"C:\c"]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\a");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "a", loaded(r"C:\a"));
    open_tabs(&ws, cx, &[r"C:\b", r"C:\c"]);
    // Tab 0 (a) is pinned; tab 2 (c) is the one it is dropped on.
    ws.update(cx, |ws, cx| ws.toggle_pin(0, cx));
    cx.run_until_parked();
    ws.update_in(cx, |ws, window, cx| ws.merge_tabs(0, 2, window, cx));
    cx.run_until_parked();
    ws.update(cx, |ws, cx| {
        assert_eq!(pinned_tabs(ws, cx), [true, false]);
        assert_eq!(
            all_pane_paths(ws, cx),
            [vec![p(r"C:\c"), p(r"C:\a")], vec![p(r"C:\b")]]
        );
    });
    // Close the other side (c, the left one): the pinned folder is the pinned tab.
    let left = ws.update(cx, |ws, _| ws.pane_views()[0].clone());
    left.update(cx, |_, cx| cx.emit(ExplorerEvent::Activated));
    cx.run_until_parked();
    cx.simulate_keystrokes("ctrl-w");
    cx.run_until_parked();
    ws.update(cx, |ws, cx| {
        assert_eq!(pinned_tabs(ws, cx), [true, false]);
        assert_eq!(all_pane_paths(ws, cx), [vec![p(r"C:\a")], vec![p(r"C:\b")]]);
    });
}

#[gpui::test]
fn side_tabs_keep_the_measured_address_bar_and_fit_names(cx: &mut TestAppContext) {
    let longer = r"C:\a\long-folder-label";
    let fs = folders(&[r"C:\a", longer, r"C:\right"]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\a");
    cx.simulate_resize(gpui::size(gpui::px(1700.), gpui::px(900.)));
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "a", loaded(r"C:\a"));
    let (left, right) = split_to(&ws, cx, r"C:\right");
    ws.update_in(cx, |ws, w, cx| ws.side_select(0, None, false, w, cx));
    settle(cx);
    assert_eq!(left, ws.update(cx, |ws, _| ws.pane_views()[0].clone()));
    left.update(cx, |e, cx| e.navigate(p(longer), NavKind::New, cx));
    wait_until(cx, &left, "longer", loaded(longer));
    settle(cx);
    let short = cx.debug_bounds("side-tab-0-0").unwrap();
    let long = cx.debug_bounds("side-tab-0-1").unwrap();
    assert!(short.size.width < long.size.width);
    assert!(short.right() <= long.left());
    assert!(cx.debug_bounds("tab-position-0-0").is_some());
    assert!(cx.debug_bounds("tab-position-0-1").is_none());
    ws.update_in(cx, |ws, w, cx| {
        let width = left.read(cx).path_bar_slot_width();
        assert!(width > gpui::px(0.));
        ws.side_select(0, Some(0), false, w, cx);
        let pane = &ws.pane_views()[0];
        assert_eq!(*pane, left);
        assert_eq!(pane.read(cx).path_bar_slot_width(), width);
        assert_eq!(
            pane.read(cx).display_path(),
            Some(std::path::Path::new(r"C:\a"))
        );
    });
    wait_until(cx, &left, "previous", loaded(r"C:\a"));
    assert!(!left.update(cx, |e, _| e.can_go(true)));
    ws.update_in(cx, |ws, w, cx| ws.side_select(0, None, true, w, cx));
    wait_until(cx, &left, "adjacent", loaded(longer));
    settle(cx);
    assert!(cx.debug_bounds("tab-position-0-0").is_none());
    assert_eq!(right, ws.update(cx, |ws, _| ws.pane_views()[1].clone()));
}

#[gpui::test]
fn split_tab_close_buttons_act_only_on_their_own_pill(cx: &mut TestAppContext) {
    let fs = folders(&[r"C:\one", r"C:\two", r"C:\right"]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\one");
    cx.simulate_resize(gpui::size(gpui::px(1700.), gpui::px(900.)));
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "one", loaded(r"C:\one"));
    let (left, right) = split_to(&ws, cx, r"C:\right");
    settle(cx);
    assert!(cx.debug_bounds("side-close-0-0").is_none());
    ws.update_in(cx, |ws, w, cx| ws.side_select(0, None, false, w, cx));
    left.update(cx, |e, cx| e.navigate(p(r"C:\two"), NavKind::New, cx));
    wait_until(cx, &left, "two", loaded(r"C:\two"));
    settle(cx);
    let pill = cx.debug_bounds("side-tab-0-0").unwrap();
    let close = cx.debug_bounds("side-close-0-0").unwrap();
    assert!(close.left() > pill.left() && close.right() < pill.right());
    let current = cx.debug_bounds("side-tab-0-1").unwrap();
    let mark = cx.debug_bounds("side-highlight-0").unwrap();
    assert!((current.left() - mark.left()).abs() <= gpui::px(1.));
    assert!((current.right() - mark.right()).abs() <= gpui::px(1.));
    cx.simulate_click(close.center(), gpui::Modifiers::none());
    settle(cx);
    assert!(cx.debug_bounds("side-close-0-0").is_none());
    assert!(left.update(cx, |e, _| loaded(r"C:\two")(e) && e.can_go(true)));
    assert!(right.update(cx, |e, _| loaded(r"C:\right")(e)));

    ws.update_in(cx, |ws, w, cx| ws.side_select(0, None, false, w, cx));
    left.update(cx, |e, cx| e.navigate(p(r"C:\one"), NavKind::New, cx));
    wait_until(cx, &left, "one again", loaded(r"C:\one"));
    settle(cx);
    let close = cx.debug_bounds("side-close-0-1").unwrap();
    cx.simulate_click(close.center(), gpui::Modifiers::none());
    wait_until(cx, &left, "neighbour", loaded(r"C:\two"));
    settle(cx);
    assert!(cx.debug_bounds("side-tab-0-1").is_none());
    assert!(cx.debug_bounds("side-close-0-0").is_none());
}

fn click_group(cx: &mut VisualTestContext, selector: &'static str) {
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing {selector}"));
    cx.simulate_click(bounds.center(), gpui::Modifiers::none());
    settle(cx);
}

#[gpui::test]
fn workspace_pills_share_one_strip_and_duplicate_both_sides(cx: &mut TestAppContext) {
    use crate::settings::TabLayout;
    let fs = folders(&[r"C:\left", r"C:\right"]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\left");
    cx.simulate_resize(gpui::size(gpui::px(1700.), gpui::px(900.)));
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "first", loaded(r"C:\left"));
    let (left, right) = split_to(&ws, cx, r"C:\right");
    cx.dispatch_action(OpenWorkspaces);
    settle(cx);
    save_workspace_as(cx, "Work");
    assert!(cx.debug_bounds("workspace-pills").is_none());
    choose_saved(cx, "ws-row-0");
    for layout in [TabLayout::Horizontal, TabLayout::Vertical] {
        change(cx, move |st| st.tab_layout = layout);
        settle(cx);
        let visible = ws.update(cx, |ws, _| ws.pane_views()[0].clone());
        wait_until(cx, &visible, "workspace", loaded(r"C:\left"));
        let bar = cx.debug_bounds("workspace-pills").unwrap();
        let rect = visible.update(cx, |e, _| e.path_bar_bounds_for_test());
        assert!(rect.bottom() <= bar.top(), "{rect:?} {bar:?}");
        assert!(cx.debug_bounds("tab-0").is_some() && cx.debug_bounds("tab-1").is_some());
        assert!(cx.debug_bounds("pane-tabs-0").is_none());
        assert!(cx.debug_bounds("pane-tabs-1").is_none());
        click_group(cx, "workspace-add");
        ws.update(cx, |ws, cx| {
            let paths = all_pane_paths(ws, cx);
            assert_eq!(paths.len(), 2);
            assert_eq!(paths[0], paths[1]);
            assert_eq!(ws.active, 1);
        });
        click_group(cx, "workspace-split");
        assert_eq!(ws.update(cx, |ws, _| ws.pane_views().len()), 1);
        click_group(cx, "workspace-split");
        assert_eq!(ws.update(cx, |ws, _| ws.pane_views().len()), 2);
        click_group(cx, "workspace-close-1");
        let pair = ws.update(cx, |ws, _| ws.pane_views());
        wait_until(cx, &pair[0], "left restored", loaded(r"C:\left"));
        wait_until(cx, &pair[1], "right restored", loaded(r"C:\right"));
        assert!(cx.debug_bounds("workspace-close-0").is_none());
        click_group(cx, "tab-0");
        assert_eq!(
            ws.update(cx, |ws, _| ws.pane_views()),
            [left.clone(), right.clone()]
        );
        click_group(cx, "tab-1");
        assert_eq!(ws.update(cx, |ws, _| ws.pane_views()), pair);
    }
}

#[gpui::test]
fn workspace_uses_regular_close_and_stays_in_picker(cx: &mut TestAppContext) {
    use crate::settings::TabLayout;
    let (ws, cx) = setup_workspace(cx, folders(&[r"C:\one", r"C:\two"]), r"C:\one");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "ordinary", loaded(r"C:\one"));
    cx.dispatch_action(OpenWorkspaces);
    settle(cx);
    save_workspace_as(cx, "Shared");
    for layout in [TabLayout::Horizontal, TabLayout::Vertical] {
        change(cx, move |s| s.tab_layout = layout);
        settle(cx);
        assert!(cx.debug_bounds("tab-1").is_none());
        choose_saved(cx, "ws-row-0");
        assert!(cx.debug_bounds("workspace-pills").is_some());
        click_group(cx, "workspace-add");
        click_group(cx, "tab-0");
        assert!(cx.debug_bounds("workspace-pills").is_none());
        ws.update(cx, |ws, cx| {
            assert_eq!(ws.active_view(), &first);
            assert!(ws.duplicate_tabs(cx).is_empty());
        });
        click_group(cx, "tab-1");
        assert!(cx.debug_bounds("workspace-pill-1").is_some());
        let at = cx.debug_bounds("tab-1").unwrap().center();
        cx.simulate_mouse_move(at, None, gpui::Modifiers::none());
        settle(cx);
        click_group(cx, "tab-close-1");
        assert!(cx.debug_bounds("workspace-pills").is_none());
        ws.update(cx, |ws, cx| {
            assert_eq!(ws.tab_views().count(), 1);
            assert_eq!(ws.active_view(), &first);
            let store = WorkspaceStore::global(cx);
            let saved = store.read(cx).workspaces().get("Shared").unwrap();
            assert_eq!(saved.tabs.len(), 1);
            assert_eq!(saved.tabs[0].panes, [p(r"C:\one")]);
        });
    }
    choose_saved(cx, "ws-row-0");
    assert!(cx.debug_bounds("workspace-pill-2").is_some());
    assert!(cx.debug_bounds("workspace-pill-3").is_none());
    change(cx, |s| {
        s.set_sidebar_collapsed(true);
        s.sidebar_peek = false;
    });
    settle(cx);
    click_group(cx, "rail-tab-0");
    assert!(cx.debug_bounds("workspace-pills").is_none());
    click_group(cx, "rail-tab-1");
    assert!(cx.debug_bounds("workspace-pills").is_some());
}

#[gpui::test]
fn workspace_reopens_the_last_live_split_and_remembers_removed_pages(cx: &mut TestAppContext) {
    let fs = folders(&[r"C:\one", r"C:\two", r"C:\three"]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\one");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "base", loaded(r"C:\one"));
    cx.dispatch_action(OpenWorkspaces);
    settle(cx);
    save_workspace_as(cx, "Keep");
    choose_saved(cx, "ws-row-0");
    click_group(cx, "workspace-add");
    let second = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &second, "copy", loaded(r"C:\one"));
    second.update(cx, |e, cx| e.navigate(p(r"C:\two"), NavKind::New, cx));
    wait_until(cx, &second, "moved", loaded(r"C:\two"));
    split_to(&ws, cx, r"C:\three");
    click_group(cx, "tab-0");
    ws.update_in(cx, |ws, w, cx| ws.close_other_tabs(0, w, cx));
    settle(cx);
    assert_eq!(ws.update(cx, |ws, _| ws.active_view().clone()), first);
    choose_saved(cx, "ws-row-0");
    let pair = ws.update(cx, |ws, _| ws.pane_views());
    assert_eq!(pair.len(), 2);
    wait_until(cx, &pair[0], "restored left", loaded(r"C:\two"));
    wait_until(cx, &pair[1], "restored right", loaded(r"C:\three"));
    assert_eq!(&pair[1], &ws.update(cx, |ws, _| ws.active_view().clone()));
    click_group(cx, "workspace-close-0");
    assert!(cx.debug_bounds("workspace-pill-1").is_none());
    cx.simulate_keystrokes("ctrl-w");
    settle(cx);
    assert_eq!(ws.update(cx, |ws, _| ws.tab_views().count()), 1);
    choose_saved(cx, "ws-row-0");
    assert!(cx.debug_bounds("workspace-pill-1").is_none());
    let pair = ws.update(cx, |ws, _| ws.pane_views());
    wait_until(cx, &pair[0], "left", loaded(r"C:\two"));
    wait_until(cx, &pair[1], "right", loaded(r"C:\three"));
}

#[gpui::test]
fn workspace_large_group_only_lists_the_visible_pair(cx: &mut TestAppContext) {
    let fs = folders(&[r"C:\base", r"C:\a", r"C:\b", r"C:\cold", r"C:\new"]);
    let (ws, cx) = setup_workspace(cx, Arc::clone(&fs), r"C:\base");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "initial", loaded(r"C:\base"));
    let mut seed = ws.update(cx, |ws, cx| ws.session_snapshot(cx).tabs.remove(0));
    seed.panes = vec![p(r"C:\cold")];
    let mut tabs = vec![seed; 64];
    tabs[31].panes = vec![p(r"C:\a"), p(r"C:\b")];
    cx.update(|_, cx| {
        WorkspaceStore::global(cx).update(cx, |s, cx| {
            s.update(
                |list| {
                    list.save("Large", tabs, 31).unwrap();
                },
                cx,
            );
        });
    });
    settle(cx);
    choose_saved(cx, "ws-row-0");
    let panes = ws.update(cx, |ws, _| ws.pane_views());
    wait_until(cx, &panes[0], "left", loaded(r"C:\a"));
    wait_until(cx, &panes[1], "right", loaded(r"C:\b"));
    settle(cx);
    assert_eq!(fs.listings_of(&p(r"C:\cold")), 0);
    assert_eq!(fs.watcher_count(&p(r"C:\cold")), 0);
    assert_eq!(fs.listings_of(&p(r"C:\a")), 1);
    assert_eq!(fs.listings_of(&p(r"C:\b")), 1);
    // Broadcast outside the window update so GPUI can dispatch to this window too.
    cx.cx.update(|cx| {
        crate::workspace::follow_rename_everywhere(&p(r"C:\cold"), &p(r"C:\new"), cx);
    });
    settle(cx);
    assert_eq!(fs.listings_of(&p(r"C:\new")), 0);
    ws.update(cx, |ws, cx| {
        assert_eq!(
            ws.session_snapshot(cx).tabs[1]
                .workspace
                .as_ref()
                .unwrap()
                .tabs[0]
                .panes,
            [p(r"C:\new")]
        );
    });
    let old = panes[0].downgrade();
    drop(panes);
    ws.update_in(cx, |ws, w, cx| ws.close_tab(1, w, cx));
    settle(cx);
    assert!(old.upgrade().is_none());
    assert_eq!(fs.listings_of(&p(r"C:\cold")), 0);
}

#[gpui::test]
fn workspace_switches_restore_temporary_paths_and_defer_background_listings(
    cx: &mut TestAppContext,
) {
    let fs = folders(&[r"C:\base", r"C:\one", r"C:\two", r"C:\temp", r"C:\moved"]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\base");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "base", loaded(r"C:\base"));
    open_tabs(&ws, cx, &[r"C:\one", r"C:\two"]);
    let snap = ws.update(cx, |ws, cx| ws.session_snapshot(cx));
    cx.update(|_, cx| {
        WorkspaceStore::global(cx).update(cx, |s, cx| {
            s.update(
                |list| {
                    list.save("A", snap.tabs[1..].to_vec(), 0).unwrap();
                    list.save("B", vec![snap.tabs[0].clone()], 0).unwrap();
                },
                cx,
            );
        });
    });
    settle(cx);
    choose_saved(cx, "ws-row-0");
    let a = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &a, "A", loaded(r"C:\one"));
    assert_eq!(ws.update(cx, |ws, _| ws.tab_views().count()), 4);
    click_group(cx, "workspace-pill-1");
    let background = ws.update(cx, |ws, _| ws.active_view().clone());
    assert_eq!(a, background);
    wait_until(cx, &background, "lazy folder", loaded(r"C:\two"));
    background.update(cx, |e, cx| e.navigate(p(r"C:\temp"), NavKind::New, cx));
    wait_until(cx, &background, "temporary path", loaded(r"C:\temp"));
    settle(cx);
    choose_saved(cx, "ws-row-1");
    let b = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &b, "B", loaded(r"C:\base"));
    // Broadcast outside the window update so GPUI can dispatch to this window too.
    cx.cx.update(|cx| {
        crate::workspace::follow_rename_everywhere(&p(r"C:\temp"), &p(r"C:\moved"), cx);
    });
    choose_saved(cx, "ws-row-0");
    let restored = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &restored, "resumed", loaded(r"C:\moved"));
    assert_eq!(active(&ws, cx), 3);
    cx.update(|_, cx| {
        assert_eq!(
            WorkspaceStore::global(cx)
                .read(cx)
                .workspaces()
                .get("A")
                .unwrap()
                .tabs[1]
                .panes,
            [p(r"C:\two")]
        );
    });
    click_group(cx, "tab-2");
    ws.update(cx, |ws, cx| {
        assert_eq!(ws.active, 2);
        assert_eq!(all_pane_paths(ws, cx)[2], [p(r"C:\two")]);
    });
}

#[gpui::test]
fn split_groups_survive_a_saved_workspace_switch(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    for path in [r"C:\left", r"C:\right", r"C:\other"] {
        fs.insert_many(path, 1);
    }
    let (ws, cx) = setup_workspace(cx, fs, r"C:\left");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "load", loaded(r"C:\left"));
    let (_, right) = split_to(&ws, cx, r"C:\right");
    ws.update_in(cx, |ws, w, cx| ws.side_select(0, None, false, w, cx));
    let left = ws.update(cx, |ws, _| ws.pane_views()[0].clone());
    wait_until(cx, &left, "new side", loaded(r"C:\left"));
    left.update(cx, |e, cx| e.navigate(p(r"C:\other"), NavKind::New, cx));
    wait_until(cx, &left, "new path", loaded(r"C:\other"));
    settle(cx);
    assert_eq!(right, ws.update(cx, |ws, _| ws.pane_views()[1].clone()));
    assert!(
        cx.debug_bounds("pane-tabs-0").unwrap().right()
            <= cx.debug_bounds("pane-tabs-1").unwrap().left()
    );
    cx.dispatch_action(OpenWorkspaces);
    settle(cx);
    save_workspace_as(cx, "Split");
    ws.update_in(cx, |ws, w, cx| ws.open_saved_workspace("Split", w, cx));
    let active = ws.update(cx, |ws, _| ws.pane_views()[0].clone());
    wait_until(cx, &active, "restored left", loaded(r"C:\other"));
    settle(cx);
    assert!(cx.debug_bounds("pane-tabs-0").is_none());
    assert!(cx.debug_bounds("pane-tabs-1").is_none());
    assert!(cx.debug_bounds("workspace-pill-2").is_none());
    let earlier_tab = cx
        .debug_bounds("workspace-pill-1")
        .expect("promoted earlier folder");
    cx.simulate_click(earlier_tab.center(), gpui::Modifiers::none());
    settle(cx);
    let earlier = ws.update(cx, |ws, _| ws.pane_views()[0].clone());
    wait_until(cx, &earlier, "earlier left tab", loaded(r"C:\left"));
    let other = ws.update(cx, |ws, _| ws.pane_views()[1].clone());
    wait_until(cx, &other, "right unchanged", loaded(r"C:\right"));
}

#[gpui::test]
fn tag_search_follows_an_item_and_undo(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\t", vec![file("note.txt", 1), file("other.txt", 3)]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\t");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(r"C:\t"));
    cx.update(|_, cx| {
        let mut tags = crate::tags::Tags::default();
        tags.add("  Review  ");
        tags.add("Review");
        assert_eq!(tags.list.len(), 1);
        let id = tags.list[0].id;
        let selection = [(p(r"C:\t\note.txt"), false)];
        tags.toggle(&selection, id);
        tags.undo();
        assert!(tags.items.is_empty());
        tags.toggle(&selection, id);
        cx.set_global(tags);
        crate::tags::Tags::moved(&[(p(r"C:\t\note.txt"), p(r"C:\t\other.txt"))], cx);
    });
    view.update_in(cx, |e, w, cx| {
        e.search_computer("tag:Review".to_owned(), w, cx);
    });
    settle(cx);
    cx.executor().advance_clock(Duration::from_millis(180));
    wait_until(cx, &view, "tag result", |e| {
        e.search
            .results
            .as_ref()
            .is_some_and(|r| r.hits.len() == 1 && &*r.hits[0].entry.name == "other.txt")
    });
}

#[gpui::test]
fn close_home_in_a_side_group_returns_to_its_neighbour(cx: &mut TestAppContext) {
    let fs = folders(&[r"C:\a", r"C:\b"]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\a");
    let first = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &first, "a", loaded(r"C:\a"));
    let (_, right) = split_to(&ws, cx, r"C:\b");
    ws.update_in(cx, |ws, w, cx| ws.side_select(0, None, false, w, cx));
    let left = ws.update(cx, |ws, _| ws.pane_views()[0].clone());
    wait_until(cx, &left, "side", loaded(r"C:\a"));
    open_home(cx, false);
    settle(cx);
    cx.simulate_keystrokes("ctrl-w");
    settle(cx);
    let next = ws.update(cx, |ws, _| ws.pane_views()[0].clone());
    assert_ne!(next, left);
    wait_until(cx, &next, "restored", loaded(r"C:\a"));
    assert_eq!(right, ws.update(cx, |ws, _| ws.pane_views()[1].clone()));
}
