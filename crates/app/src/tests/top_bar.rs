//! Window caption and the pane toolbar, including address and search navigation.

use std::sync::Arc;

use gpui::{Bounds, Focusable as _, Modifiers, MouseButton, Pixels, Point, point, px, size};

use super::*;
use crate::theme;
use crate::workspace::edit_layout::ToolbarItem;

const DEEP: &str = r"C:\top1\projects\clients\acme\reports";
const OTHER: &str = r"C:\other";

fn settle(cx: &mut VisualTestContext) {
    for _ in 0..4 {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }
}

/// Whether a screen reader reads the pane row's button `id` as focused: the one the keyboard is
/// on. The two "⋯" buttons have one name, so the element tells them apart.
fn keyboard_on(cx: &mut VisualTestContext, id: &str) -> bool {
    screen::connect(cx);
    let element = format!("\"{id}\"");
    screen::Screen::read(cx).focused().is_some_and(|n| {
        n.json()["element_id"]
            .as_str()
            .is_some_and(|e| e.contains(&element))
    })
}

/// Presses "⋯" in the pane row where it is drawn, and lets the menu it opens settle.
fn press_row_more(cx: &mut VisualTestContext) {
    settle(cx);
    let more = cx.debug_bounds("toolbar-more").expect("⋯ is drawn");
    cx.simulate_click(more.center(), Modifiers::none());
    settle(cx);
}

fn open_deep(
    cx: &mut TestAppContext,
    width: f32,
) -> (Entity<Workspace>, Entity<Explorer>, &mut VisualTestContext) {
    let fs = FakeFs::new();
    fs.insert_many(DEEP, 3);
    fs.insert_many(OTHER, 2);
    let (ws, cx) = setup_workspace_with(cx, fs, Arc::new(FakeShell::default()), DEEP);
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(DEEP));
    set_tabs(cx, crate::settings::TabLayout::Horizontal);
    cx.simulate_resize(size(px(width), px(650.)));
    settle(cx);
    (ws, view, cx)
}

#[gpui::test]
fn default_actions_beside_views_and_up_between_back_and_refresh(cx: &mut TestAppContext) {
    let (ws, view, cx) = open_deep(cx, 1500.);
    let bar = bounds(cx, "status-row");
    let view_switcher = bounds(cx, "view-switcher");
    let back = bounds(cx, "back").center().x;
    let up = bounds(cx, "go-up").center().x;
    let refresh = bounds(cx, "refresh").center().x;
    assert!(back < up && up < refresh);
    assert!(((up - back) - (refresh - up)).abs() <= px(1.));
    let action_pitch = bounds(cx, "sel-copy").center().x - bounds(cx, "new-folder").center().x;
    assert!((up - back - action_pitch).abs() <= px(1.));
    let mut last = bar.left();
    for id in [
        "new-folder",
        "sel-copy",
        "paste",
        "sel-open",
        "sel-rename",
        "sel-delete",
    ] {
        let at = bounds(cx, id).center();
        assert!(
            bar.contains(&at) && last < at.x && at.x < view_switcher.left(),
            "{id}"
        );
        last = at.x;
    }
    let up = bounds(cx, "go-up").center();
    press(cx, up);
    wait_until(
        cx,
        &view,
        "parent loaded",
        loaded(r"C:\top1\projects\clients\acme"),
    );
    split(&ws, &view, cx);
    let compare = bounds(cx, "toggle-compare").center();
    assert!((compare.y - bounds(cx, "status-row").center().y).abs() <= px(1.));
}

#[gpui::test]
fn right_split_keeps_a_single_address_action_outside_overflow(cx: &mut TestAppContext) {
    use crate::settings::SettingsStore;
    let (ws, view, cx) = open_deep(cx, 930.);
    cx.update(|_, cx| {
        SettingsStore::global(cx).update(cx, |s, cx| {
            s.update(
                |settings| settings.toolbar_address_actions = vec![ToolbarItem::Compare],
                cx,
            );
        });
    });
    split(&ws, &view, cx);
    settle(cx);
    let action = bounds(cx, "toggle-compare").center();
    let more = bounds(cx, "toolbar-more");
    assert!((action.y - more.center().y).abs() <= px(1.));
    assert!(action.x < more.left());

    cx.update(|_, cx| {
        SettingsStore::global(cx).update(cx, |s, cx| {
            s.update(|settings| settings.toolbar_address_actions.clear(), cx);
        });
    });
    cx.simulate_resize(size(px(1250.), px(650.)));
    settle(cx);
    assert!(cx.debug_bounds("toggle-sync").is_some());
    assert!(cx.debug_bounds("toolbar-more").is_none());
}

#[gpui::test]
fn layout_editor_moves_file_actions_between_bars(cx: &mut TestAppContext) {
    use crate::workspace::edit_layout::EditLayout;
    let (_, _, cx) = open_deep(cx, 1200.);
    let drag = |cx: &mut VisualTestContext, to| {
        let from = bounds(cx, "new-folder").center();
        cx.set_drag_threshold(size(px(4.), px(4.)));
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(
            from + point(px(8.), px(0.)),
            MouseButton::Left,
            Modifiers::none(),
        );
        settle(cx);
        cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
        settle(cx);
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
        settle(cx);
    };
    cx.dispatch_action(EditLayout);
    settle(cx);
    let to = bounds(cx, "path-bar").center();
    drag(cx, to);
    let done = bounds(cx, "layout-apply").center();
    press(cx, done);
    assert_eq!(
        settings(cx).toolbar_address_actions,
        [ToolbarItem::NewFolder]
    );
    assert!(
        (bounds(cx, "new-folder").center().y - bounds(cx, "path-bar").center().y).abs() <= px(2.)
    );

    cx.dispatch_action(EditLayout);
    settle(cx);
    let to = bounds(cx, "view-switcher").center();
    drag(cx, to);
    let done = bounds(cx, "layout-apply").center();
    press(cx, done);
    assert!(settings(cx).toolbar_address_actions.is_empty());
    let bar = bounds(cx, "status-row");
    assert!(bar.contains(&bounds(cx, "new-folder").center()));
}

/// The folder of #528's report (`D:\Transfer\Programs\Word\Macros`), five levels deep.
const ISSUE: &str = r"C:\Transfer\Programs\Word\Macros";
/// A shallow folder holding the same files as [`ISSUE`], so the pane row has the same to show.
const SHALLOW: &str = r"C:\shallow";

/// Like [`open_deep`], on [`ISSUE`], with [`SHALLOW`] and [`OTHER`] beside it.
fn open_pair(
    cx: &mut TestAppContext,
    width: f32,
) -> (Entity<Workspace>, Entity<Explorer>, &mut VisualTestContext) {
    let fs = FakeFs::new();
    fs.insert_many(ISSUE, 3);
    fs.insert_many(SHALLOW, 3);
    fs.insert_many(OTHER, 2);
    let (ws, cx) = setup_workspace_with(cx, fs, Arc::new(FakeShell::default()), ISSUE);
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(ISSUE));
    set_tabs(cx, crate::settings::TabLayout::Horizontal);
    cx.simulate_resize(size(px(width), px(650.)));
    settle(cx);
    (ws, view, cx)
}

/// Shows `path` in `view`, loaded and drawn.
fn go(cx: &mut VisualTestContext, view: &Entity<Explorer>, path: &str) {
    view.update(cx, |e, cx| {
        e.navigate(PathBuf::from(path), NavKind::New, cx);
    });
    wait_until(cx, view, path, loaded(path));
    settle(cx);
}

/// What the pane row draws besides the path, by debug selector, and the path bar's width: at a
/// given width the same in every folder (#528).
fn row_drawn(cx: &mut VisualTestContext) -> (Vec<&'static str>, Pixels) {
    const PIECES: [&str; 10] = [
        "new-folder",
        "sel-copy",
        "paste",
        "sel-open",
        "sel-rename",
        "sel-delete",
        "toolbar-more",
        "sort-options",
        "view-switcher",
        "view-options",
    ];
    let drawn = PIECES
        .into_iter()
        .filter(|id| cx.debug_bounds(id).is_some())
        .collect();
    (drawn, bounds(cx, "path-bar").size.width)
}

/// Splits the tab; the right pane shows [`OTHER`].
fn split(
    ws: &Entity<Workspace>,
    left: &Entity<Explorer>,
    cx: &mut VisualTestContext,
) -> Entity<Explorer> {
    left.update(cx, |_, cx| cx.emit(ExplorerEvent::ToggleSplit));
    cx.run_until_parked();
    let right = ws.update(cx, |ws, _| ws.pane_views()[1].clone());
    right.update(cx, |e, cx| {
        e.navigate(PathBuf::from(OTHER), NavKind::New, cx);
    });
    wait_until(cx, &right, "right pane", loaded(OTHER));
    settle(cx);
    right
}

fn bounds(cx: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} drawn"))
}

fn near(a: Pixels, b: Pixels, within: f32) -> bool {
    (a - b).abs() <= px(within)
}

/// Whether `view`'s search box has keyboard focus.
fn searching(cx: &mut VisualTestContext, view: &Entity<Explorer>) -> bool {
    cx.update(|window, cx| {
        view.read(cx)
            .path_input_for_test()
            .read(cx)
            .focus_handle(cx)
            .is_focused(window)
    })
}

fn press(cx: &mut VisualTestContext, at: Point<Pixels>) {
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    settle(cx);
}

const LONG_QUERY: &str = "quarterly budget review summary for the acme corporation account \
     with every attachment, draft and note from this year, and then some more words";

#[gpui::test]
fn the_address_bar_is_the_only_input_in_the_toolbar(cx: &mut TestAppContext) {
    let (_ws, _view, cx) = open_deep(cx, 1600.);
    let title = bounds(cx, "title-row");
    let row = bounds(cx, "pane-row");
    let paper = bounds(cx, "paper");
    let path = bounds(cx, "path-bar");
    assert!(cx.debug_bounds("filter-box").is_none());
    assert!(row.top() >= title.bottom());
    assert!(path.top() >= row.top() && path.bottom() <= row.bottom());
    assert!(row.bottom() <= paper.top());
    assert_eq!(
        bounds(cx, "tab-strip-tabs").left(),
        theme::horizontal_caption_inset()
    );
    assert_eq!(
        bounds(cx, "sidebar-toggle").center().x,
        theme::rail_w() / 2.
    );
}

#[gpui::test]
fn long_search_text_keeps_its_toolbar_width(cx: &mut TestAppContext) {
    let (_ws, view, cx) = open_deep(cx, 1000.);
    super::search::use_current_folder_by_default(cx);
    let original = bounds(cx, "path-bar");
    cx.dispatch_action(FocusFilter);
    cx.simulate_input(&LONG_QUERY.repeat(2));
    settle(cx);
    assert!(view.update(cx, |v, _| v.editing_query().len()) > 200);
    assert_eq!(bounds(cx, "path-bar"), original);
}

#[gpui::test]
fn splitting_the_tab_does_not_move_the_title_row(cx: &mut TestAppContext) {
    let (ws, left, cx) = open_deep(cx, 1600.);
    let title = bounds(cx, "title-row");
    let original = bounds(cx, "path-bar");
    split(&ws, &left, cx);
    assert_eq!(bounds(cx, "title-row"), title);
    assert!(bounds(cx, "path-bar").size.width < original.size.width);
}

#[gpui::test]
fn split_toolbars_align_and_keep_the_three_controls_on_the_right(cx: &mut TestAppContext) {
    let (ws, left, cx) = open_deep(cx, 1600.);
    let _right = split(&ws, &left, cx);
    let mut reference = None;
    for layout in [
        crate::settings::TabLayout::Horizontal,
        crate::settings::TabLayout::Vertical,
    ] {
        set_tabs(cx, layout);
        let title = bounds(cx, "title-row");
        let left = bounds(cx, "left-pane-toolbar");
        let right = bounds(cx, "right-pane-toolbar");
        assert_eq!(left.top(), right.top());
        match layout {
            crate::settings::TabLayout::Horizontal => {
                assert!(left.top() >= title.bottom());
            }
            crate::settings::TabLayout::Vertical => {
                assert!(
                    left.top() >= title.top() && left.bottom() <= title.bottom(),
                    "left toolbar should sit inside title-row: left={left:?}, title={title:?}"
                );
                assert!(
                    right.top() >= title.top() && right.bottom() <= title.bottom(),
                    "right toolbar should sit inside title-row: right={right:?}, title={title:?}"
                );
            }
        }
        if let Some(height) = reference {
            assert_eq!(height, right.size.height);
        }
        reference = Some(right.size.height);
        for button in ["toggle-preview", "toggle-split-off"] {
            let x = bounds(cx, button).center().x;
            assert!(x > right.left() && x < right.right(), "{layout:?} {button}");
        }
        let status = bounds(cx, "status-row");
        let compare_x = bounds(cx, "toggle-compare").center().x;
        assert!(
            compare_x > status.left() && compare_x < status.right() && compare_x > left.right(),
            "{layout:?} toggle-compare"
        );
    }
}

#[gpui::test]
fn entering_split_never_draws_an_exit_preview_on_the_left(cx: &mut TestAppContext) {
    let (ws, left, cx) = open_deep(cx, 1750.);
    set_tabs(cx, crate::settings::TabLayout::Vertical);
    cx.update(|_, cx| {
        crate::settings::SettingsStore::global(cx)
            .update(cx, |s, cx| s.update(|st| st.preview_pane = true, cx));
    });
    settle(cx);
    assert!(cx.debug_bounds("preview-pane").is_some());
    crate::motion::force_for_test(true);
    left.update(cx, |_, cx| cx.emit(ExplorerEvent::ToggleSplit));
    settle(cx);
    assert!(cx.debug_bounds("preview-pane").is_none());
    let preview = bounds(cx, "shared-preview");
    assert!(preview.left() > bounds(cx, "right-pane-toolbar").left());
    cx.executor().advance_clock(Duration::from_millis(85));
    settle(cx);
    assert!(cx.debug_bounds("preview-pane").is_none());
    assert!(cx.debug_bounds("shared-preview").is_some());
    crate::motion::force_for_test(false);
    assert_eq!(ws.update(cx, |ws, _| ws.pane_views().len()), 2);
}

#[gpui::test]
fn narrow_split_keeps_preview_and_right_toolbar_navigation(cx: &mut TestAppContext) {
    let (ws, left, cx) = open_deep(cx, 920.);
    set_tabs(cx, crate::settings::TabLayout::Vertical);
    let _right = split(&ws, &left, cx);
    let toolbar = bounds(cx, "right-pane-toolbar");
    let at = bounds(cx, "toggle-preview").center();
    if settings(cx).preview_pane {
        press(cx, at);
        settle(cx);
    }
    let at = bounds(cx, "toggle-preview").center();
    press(cx, at);
    settle(cx);
    let preview = bounds(cx, "shared-preview");
    assert!(preview.size.width > px(0.));
    assert!(preview.left() > toolbar.left());
    assert!(preview.top() >= toolbar.bottom());
    screen::connect(cx);
    let screen = screen::Screen::read(cx);
    let ids = |needle: &str| {
        screen
            .with_role("Button")
            .filter(|node| {
                node.json()["element_id"]
                    .as_str()
                    .is_some_and(|id| id.contains(needle))
            })
            .count()
    };
    assert_eq!(ids("\"back\""), 2);
    assert_eq!(ids("\"refresh\""), 2);
}

#[gpui::test]
fn vertical_split_title_width_changes_in_both_directions(cx: &mut TestAppContext) {
    let (ws, left, cx) = open_deep(cx, 1600.);
    set_tabs(cx, crate::settings::TabLayout::Vertical);
    let title = "vertical-tab-0-pane-0";
    let single = bounds(cx, title).size.width;
    crate::motion::force_for_test(true);
    left.update(cx, |_, cx| cx.emit(ExplorerEvent::ToggleSplit));
    settle(cx);
    let step = |cx: &mut VisualTestContext, ms| {
        cx.executor().advance_clock(Duration::from_millis(ms));
        settle(cx);
        bounds(cx, title).size.width
    };
    let midway = step(cx, 65);
    let half = step(cx, 150);
    assert!(
        half < midway && midway < single,
        "{half:?} {midway:?} {single:?}"
    );
    let right = ws.update(cx, |ws, _| ws.pane_views()[1].clone());
    right.update(cx, |_, cx| cx.emit(ExplorerEvent::ToggleSplit));
    settle(cx);
    // Closing from the right keeps that pane. It expands before taking the sole title slot.
    step(cx, 65);
    let returning = bounds(cx, "vertical-tab-0-pane-1").size.width;
    assert!(half < returning && returning < single);
    assert!(bounds(cx, title).size.width < half);
    assert_eq!(ws.update(cx, |ws, _| ws.active_view().clone()), right);
    assert_eq!(step(cx, 150), single);
    assert!(cx.debug_bounds("vertical-tab-0-pane-1").is_none());
    crate::motion::force_for_test(false);
}

#[gpui::test]
fn omnibox_commits_keywords_and_keeps_path_navigation(cx: &mut TestAppContext) {
    let (_ws, view, cx) = open_deep(cx, 1200.);

    settle(cx);
    assert!(cx.debug_bounds("filter-box").is_none());

    cx.dispatch_action(FocusFilter);
    cx.simulate_input("example");
    cx.simulate_keystrokes("enter");
    settle(cx);
    assert_eq!(view.update(cx, |view, _| view.query.clone()), "example");

    cx.dispatch_action(FocusPathBar);
    cx.simulate_input(OTHER);
    cx.executor().advance_clock(Duration::from_millis(160));
    wait_until_app(cx, &view, "location validation", |view, cx| {
        view.address_is_valid(cx)
    });
    cx.simulate_keystrokes("enter");
    wait_until(cx, &view, "location reached", loaded(OTHER));
}

#[gpui::test]
fn search_shortcut_uses_the_recycle_bin_address(cx: &mut TestAppContext) {
    let (ws, view, cx) = open_deep(cx, 1200.);
    ws.update_in(cx, |ws, window, cx| {
        ws.show_taken_over(
            iris_core::takeover::Target::RecycleBin,
            Vec::new(),
            window,
            cx,
        );
    });
    settle(cx);
    assert!(cx.debug_bounds("home-path-row").is_some());
    cx.simulate_keystrokes("ctrl-f");
    cx.simulate_input("monthly");
    settle(cx);
    assert!(cx.debug_bounds("page-search").is_some());
    cx.simulate_keystrokes("enter");
    settle(cx);
    assert!(view.update(cx, |view, _| view.query.is_empty()));
    assert!(cx.debug_bounds("home-path-row").is_some());
    assert!(ws.update(cx, |ws, _| ws.recycle_for_test()).is_some());
}

#[gpui::test]
fn each_pane_keeps_its_own_filter(cx: &mut TestAppContext) {
    let (ws, left, cx) = open_deep(cx, 1600.);
    super::search::use_current_folder_by_default(cx);
    let right = split(&ws, &left, cx);
    left.update_in(cx, |v, window, cx| {
        window.focus(&v.focus_handle(cx), cx);
        cx.emit(ExplorerEvent::Activated);
    });
    settle(cx);
    cx.dispatch_action(FocusFilter);
    cx.simulate_input("qu");
    settle(cx);
    assert!(searching(cx, &left));

    assert_eq!(left.update(cx, |v, _| v.editing_query().to_owned()), "qu");
    assert!(left.update(cx, |v, _| v.query.is_empty()));
    cx.simulate_keystrokes("enter");
    settle(cx);
    right.update_in(cx, |v, window, cx| {
        window.focus(&v.focus_handle(cx), cx);
        cx.emit(ExplorerEvent::Activated);
    });
    settle(cx);
    assert_eq!(ws.update(cx, |ws, _| ws.active_pane()), 1);
    assert_eq!(left.update(cx, |v, _| v.query.clone()), "qu");
    cx.dispatch_action(FocusFilter);
    settle(cx);
    assert!(searching(cx, &right));
    cx.simulate_input("draft");
    cx.simulate_keystrokes("escape");
    settle(cx);
    assert!(right.update(cx, |v, _| v.query.is_empty()));
    cx.dispatch_action(FocusFilter);
    cx.simulate_input("x");
    cx.simulate_keystrokes("enter");
    settle(cx);
    assert_eq!(right.update(cx, |v, _| v.query.clone()), "x");
    assert_eq!(left.update(cx, |v, _| v.query.clone()), "qu");
    // The right pane is drawn last. Clear its committed query from its address bar.
    let clear = bounds(cx, "address-clear").center();
    press(cx, clear);
    settle(cx);
    assert!(right.update(cx, |v, _| v.query.is_empty()));
    assert_eq!(left.update(cx, |v, _| v.query.clone()), "qu");
    // Reopen the left query from its address bar while the right pane is active.
    let query = bounds(cx, "address-query-text");
    press(cx, query.center());
    settle(cx);
    assert_eq!(ws.update(cx, |ws, _| ws.active_pane()), 0);
    assert!(searching(cx, &left));
    assert_eq!(left.update(cx, |v, _| v.editing_query().to_owned()), "qu");
    cx.simulate_keystrokes("enter");
    settle(cx);
    let clear = bounds(cx, "address-clear").center();
    press(cx, clear);
    settle(cx);
    assert!(left.update(cx, |v, _| v.query.is_empty()));
}

#[gpui::test]
fn the_searched_pane_is_outlined_while_typing(cx: &mut TestAppContext) {
    let (_ws, view, cx) = open_deep(cx, 1600.);
    assert!(cx.debug_bounds("search-target").is_none());
    cx.dispatch_action(FocusFilter);
    settle(cx);
    let outline = bounds(cx, "search-target");
    assert!(outline.top() >= bounds(cx, "title-row").bottom());
    view.update_in(cx, Explorer::cancel_path_edit);
    settle(cx);
    assert!(cx.debug_bounds("search-target").is_none());
}

/// A click in the preview pane leaves the search box, as one in the list does.
#[gpui::test]
fn a_click_in_the_preview_pane_leaves_the_search_box(cx: &mut TestAppContext) {
    let (_ws, view, cx) = open_deep(cx, 1600.);
    view.update(cx, |v, cx| {
        v.display.preview_pane = true;
        cx.notify();
    });
    settle(cx);
    cx.dispatch_action(FocusFilter);
    settle(cx);
    assert!(searching(cx, &view));
    let preview = bounds(cx, "preview-pane").center();
    press(cx, preview);
    assert!(!searching(cx, &view));
}

/// A press anywhere outside the path input ends editing, also on parts that don't take focus:
/// the column headers, the title row, the search box.
#[gpui::test]
fn a_press_outside_the_path_input_ends_editing(cx: &mut TestAppContext) {
    let (_ws, _view, cx) = open_deep(cx, 1000.);
    let editing = super::path_bar::editing_path;
    for target in ["headers", "title", "search"] {
        cx.dispatch_action(FocusPathBar);
        settle(cx);
        assert!(editing(cx), "editing before pressing the {target}");
        let path = bounds(cx, "path-bar");
        let at = match target {
            "headers" => point(path.left() + px(40.), path.bottom() + px(25.)),
            "title" => bounds(cx, "title-row").origin + point(px(4.), px(24.)),
            _ => bounds(cx, "back").center(),
        };
        press(cx, at);
        assert!(!editing(cx), "a press on the {target} ends editing");
    }
    // A press inside the input keeps editing.
    cx.dispatch_action(FocusPathBar);
    settle(cx);
    let input = bounds(cx, "path-bar").center();
    press(cx, input);
    assert!(editing(cx));
}

/// The search box says what the pane is filtered by: the pane row carries no chip or other
/// description of the query, so the path bar keeps its room.
#[gpui::test]
fn the_pane_row_has_no_query_description(cx: &mut TestAppContext) {
    let (_ws, view, cx) = open_deep(cx, 1000.);
    super::search::use_current_folder_by_default(cx);
    let before = bounds(cx, "path-bar").size.width;
    cx.dispatch_action(FocusFilter);
    cx.simulate_input("file");
    settle(cx);
    let parts = view.update(cx, |v, cx| v.info_parts(cx));
    assert!(
        parts.iter().all(|p| !p.contains("file")),
        "no description of the query: {parts:?}"
    );
    view.update_in(cx, Explorer::cancel_path_edit);
    settle(cx);
    assert!(cx.debug_bounds("filter-chip").is_none());
    assert!(
        cx.debug_bounds("path-filter-tag").is_none(),
        "unsplit: the box says it"
    );
    let after = bounds(cx, "path-bar").size.width;
    assert!(
        near(after, before, 1.),
        "the path bar keeps its room: {before:?} -> {after:?}"
    );
}

#[gpui::test]
fn omnibox_keeps_search_conditions_editable(cx: &mut TestAppContext) {
    use iris_core::index_query::Facet;
    let (_ws, view, cx) = open_deep(cx, 960.);
    cx.dispatch_action(FocusFilter);
    cx.simulate_input("quarterly");
    view.update_in(cx, |v, window, cx| {
        v.set_facet(Facet::Type, Some("type:image"), window, cx);
    });
    settle(cx);
    let input = view.update(cx, |v, _| v.path_input_for_test());
    assert_eq!(
        input.read_with(cx, |i, _| i.text().to_owned()),
        "quarterly type:image"
    );
    assert!(cx.debug_bounds("address-submit-search").is_some());
    assert!(view.update(cx, |v, _| v.query.is_empty()));
    cx.simulate_keystrokes("enter");
    assert_eq!(
        view.update(cx, |v, _| v.query.clone()),
        "quarterly type:image"
    );
}

#[gpui::test]
fn omnibox_file_formats_follow_the_query_to_results_and_can_be_edited(cx: &mut TestAppContext) {
    use iris_core::index_query::{FileFormat, TypeFilter, split_file_formats};

    let (_ws, view, cx) = open_deep(cx, 1450.);
    let click = |cx: &mut VisualTestContext, selector| {
        let at = bounds(cx, selector).center();
        cx.simulate_click(at, Modifiers::none());
        settle(cx);
    };
    cx.dispatch_action(FocusFilter);
    settle(cx);
    assert!(cx.debug_bounds("address-file-formats").is_none());
    cx.simulate_input(r"C:\other");
    settle(cx);
    assert!(cx.debug_bounds("address-file-formats").is_none());
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("sftp://");
    settle(cx);
    assert!(cx.debug_bounds("address-file-formats").is_none());
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("notes");
    settle(cx);
    let dropdown = bounds(cx, "address-file-formats");
    assert!(dropdown.top() >= bounds(cx, "path-bar").bottom());
    cx.simulate_keystrokes("ctrl-a backspace");
    settle(cx);
    assert!(cx.debug_bounds("address-file-formats").is_none());
    cx.simulate_input("notes");
    settle(cx);
    let image = bounds(cx, "format-option-1");
    let content = bounds(cx, "format-option-content-1");
    assert!((image.center().x - content.center().x).abs() <= px(1.));
    click(cx, "format-option-1");
    assert_eq!(bounds(cx, "format-option-1"), image);
    click(cx, "format-more");
    click(cx, "format-add");
    cx.simulate_input("*.PY");
    cx.simulate_keystrokes("enter");
    settle(cx);
    let input = view.update(cx, |v, _| v.path_input_for_test());
    assert_eq!(
        input.read_with(cx, |input, _| input.text().to_owned()),
        "notes"
    );
    assert!(view.update(cx, |v, _| v.query.is_empty()));

    cx.simulate_keystrokes("enter");
    settle(cx);
    let address = bounds(cx, "path-bar");
    let formats = bounds(cx, "result-file-formats");
    assert!(formats.left() > address.left() && formats.right() < address.right());
    assert!(formats.top() >= address.top() && formats.bottom() <= address.bottom());
    assert!(cx.debug_bounds("format-option-4").is_none());
    assert!(bounds(cx, "format-more").left() >= bounds(cx, "format-option-3").right());
    let query = |cx: &mut VisualTestContext| view.update(cx, |v, _| split_file_formats(&v.query));
    assert_eq!(
        query(cx),
        (
            vec![
                FileFormat::Category(TypeFilter::Image),
                FileFormat::extension("py").unwrap()
            ],
            "notes".into()
        ),
    );

    click(cx, "format-more");
    click(cx, "format-edit-7");
    cx.simulate_input(".rs");
    cx.simulate_keystrokes("enter");
    settle(cx);
    click(cx, "format-option-1");
    assert_eq!(
        query(cx),
        (vec![FileFormat::extension("rs").unwrap()], "notes".into())
    );
}

/// Split view: only the active pane has the accent edge, as a thin outline over the paper (never
/// a shadow, which tints the translucent paper through).
#[gpui::test]
fn the_active_pane_has_an_accent_edge(cx: &mut TestAppContext) {
    let (ws, left, cx) = open_deep(cx, 1600.);
    assert!(cx.debug_bounds("active-pane-outline").is_none(), "unsplit");
    split(&ws, &left, cx);
    let outline = bounds(cx, "active-pane-outline");
    assert!(outline.size.width < px(1600.) / 2.);
    assert!(outline.top() >= bounds(cx, "title-row").bottom());
    // Unsplit again: the one pane left is no longer marked.
    let right = ws.update(cx, |ws, _| ws.pane_views()[1].clone());
    right.update(cx, |_, cx| cx.emit(ExplorerEvent::ToggleSplit));
    cx.run_until_parked();
    settle(cx);
    assert!(cx.debug_bounds("active-pane-outline").is_none());
}

/// Both panes have a visible address field. Focusing one leaves the other at rest.
#[gpui::test]
fn the_path_bar_is_a_field_in_each_pane(cx: &mut TestAppContext) {
    let (ws, left, cx) = open_deep(cx, 1600.);
    let right = split(&ws, &left, cx);
    let field = |cx: &mut VisualTestContext, view: &Entity<Explorer>| {
        view.update(cx, |v, _| {
            (v.path_bar_bounds_for_test(), v.path_field_for_test())
        })
    };
    let (left_bar, left_field) = field(cx, &left);
    let (right_bar, right_field) = field(cx, &right);
    assert!(
        left_bar.size.width > px(0.) && right_bar.size.width > px(0.),
        "each pane draws its bar: {left_bar:?}, {right_bar:?}"
    );
    assert!(
        left_bar.right() <= right_bar.left(),
        "two bars, side by side: {left_bar:?}, {right_bar:?}"
    );
    let resting = left_field;
    if theme::is_dark() {
        assert_eq!(resting, crate::components::search_field(false, false));
    } else {
        assert!(resting.0.a > theme::wash().a && resting.0.a < theme::wash_strong().a);
        assert_eq!(resting.1, theme::clear());
    }
    assert_eq!(right_field, resting, "right pane at rest");

    right.update_in(cx, |v, window, cx| {
        v.focus_path_bar(&crate::explorer::FocusPathBar, window, cx);
    });
    settle(cx);
    // A bar is edited; the right pane's, as its field drawn below says.
    assert!(super::path_bar::editing_path(cx));
    let (editing_bar, editing_field) = field(cx, &right);
    assert_eq!(
        editing_field,
        crate::components::search_field(true, false),
        "editing: the search box's focused look"
    );
    assert_ne!(editing_field, resting, "editing reads apart from rest");
    assert_eq!(
        (editing_bar.origin, editing_bar.size.height),
        (right_bar.origin, right_bar.size.height),
        "the bar doesn't move or change height while edited"
    );
    assert_eq!(field(cx, &left).1, resting, "the other pane stays at rest");
}

/// A click in the split tab's shared preview leaves the search box too.
#[gpui::test]
fn a_click_in_the_shared_preview_leaves_the_search_box(cx: &mut TestAppContext) {
    let (ws, left, cx) = open_deep(cx, 1700.);
    cx.update(|_, cx| {
        crate::settings::SettingsStore::global(cx)
            .update(cx, |s, cx| s.update(|st| st.preview_pane = true, cx));
    });
    let right = split(&ws, &left, cx);
    settle(cx);
    assert!(
        ws.update(cx, |ws, _| ws.shared_preview_for_test())
            .is_some()
    );
    cx.dispatch_action(FocusFilter);
    settle(cx);
    let active = ws.update(cx, |ws, _| ws.active_view().clone());
    assert_eq!(active, right);
    assert!(searching(cx, &active));
    let preview = bounds(cx, "shared-preview").center();
    press(cx, preview);
    assert!(!searching(cx, &active));
}

#[gpui::test]
fn a_narrow_window_keeps_everything_in_reach(cx: &mut TestAppContext) {
    let (_ws, _view, cx) = open_deep(cx, 800.);
    let title = bounds(cx, "title-row");
    let search = bounds(cx, "path-bar");
    let caption = bounds(cx, "caption-lead");
    assert!(search.size.width >= px(112.), "{search:?}");
    assert!(search.top() >= title.bottom());
    assert!(caption.right() + theme::h_ctl() * 3. <= px(800.));
    assert!(bounds(cx, "path-bar").size.width >= px(150.));
}

/// The item count and file actions share the status row under the list.
#[gpui::test]
fn the_selection_actions_share_the_status_row(cx: &mut TestAppContext) {
    let (_ws, view, cx) = open_deep(cx, 1600.);
    let status = bounds(cx, "status-row");
    assert!(
        status.top() >= bounds(cx, "pane-row").bottom(),
        "the item count is under the list, not in the row: {status:?}"
    );
    // Narrow enough for the selection to give way.
    cx.simulate_resize(size(px(1000.), px(650.)));
    settle(cx);
    cx.simulate_keystrokes("ctrl-a");
    settle(cx);
    assert_eq!(view.update(cx, |v, _| v.selection.len()), 3);
    let row = bounds(cx, "status-row");
    let actions = bounds(cx, "selection-actions");
    assert!(actions.top() >= row.top() && actions.bottom() <= row.bottom());
    // At this width the buttons used to squeeze the path bar down to its 160 px minimum (#388).
    assert!(bounds(cx, "path-bar").size.width >= path_keep() - px(0.5));
    assert!(actions.right() <= bounds(cx, "view-switcher").left());
}

/// Narrowest the selection's buttons let the path bar get before they fold into "⋯": the width
/// below which it keeps only the current folder (`explorer/top_bar.rs` `path_compact_below`).
fn path_keep() -> Pixels {
    theme::scaled_px(200.)
}

/// #388: the selection's buttons fold into "⋯" before they squeeze the path bar, at whatever
/// width: with any of them in the row the path bar keeps [`path_keep`] and the current folder,
/// and the full fold leaves the path bar as wide as with nothing selected, give or take the "⋯".
#[gpui::test]
fn the_selection_never_squeezes_the_path_bar(cx: &mut TestAppContext) {
    let (ws, left, cx) = open_deep(cx, 1600.);
    place_actions_at_address(cx);
    // `crumb`: the current folder's breadcrumb.
    let check =
        |cx: &mut VisualTestContext, view: &Entity<Explorer>, crumb: &'static str, at: String| {
            select(cx, view, false);
            let before = bounds(cx, "path-bar").size.width;
            select(cx, view, true);
            let path = bounds(cx, "path-bar");
            let actions = bounds(cx, "address-actions");
            let folded = folded(cx);
            let at = format!("{at}, folded {folded}: {path:?} {actions:?}");
            assert!(path.right() <= actions.left() + px(0.5), "{at}");
            if folded {
                assert!(
                    path.size.width + actions.size.width + theme::s_4() >= before - px(0.5),
                    "the fold takes only its own room: {at}, before {before:?}"
                );
            } else {
                assert!(path.size.width >= path_keep() - px(0.5), "{at}");
            }
            let current = bounds(cx, crumb);
            assert!(
                current.size.width > px(0.) && current.right() <= path.right() + px(0.5),
                "the current folder is drawn: {at}"
            );
        };
    for width in [1600., 1300., 1150., 1000., 900.] {
        cx.simulate_resize(size(px(width), px(650.)));
        settle(cx);
        // C: › top1 › projects › clients › acme › reports
        check(cx, &left, "crumb-5", format!("{width} px"));
    }
    // Split view: the right pane (on OTHER, drawn last) gets Copy to/Move to the other side.
    cx.simulate_resize(size(px(1600.), px(650.)));
    settle(cx);
    // Only the right pane holds a selection, so the buttons found are its own.
    select(cx, &left, false);
    let right = split(&ws, &left, cx);
    for width in [2400., 2000., 1800., 1600., 1400.] {
        cx.simulate_resize(size(px(width), px(650.)));
        settle(cx);
        assert!(
            bounds(cx, "path-bar").left() > px(width / 2.),
            "the right pane's path bar is the one measured"
        );
        // C: › other
        check(cx, &right, "crumb-1", format!("{width} px, split"));
    }
}

/// Selects all of `view`'s items, or none.
fn select(cx: &mut VisualTestContext, view: &Entity<Explorer>, all: bool) {
    view.update(cx, |v, cx| {
        v.selection.clear();
        if all && let Some(entries) = v.view() {
            v.selection.select_all(&entries);
        }
        cx.notify();
    });
    settle(cx);
}

/// Every file action folded into the toolbar overflow.
fn folded(cx: &mut VisualTestContext) -> bool {
    cx.debug_bounds("toolbar-more").is_some() && cx.debug_bounds("sel-delete").is_none()
}

/// Exercises the optional address layout where the path shares space with the file actions.
fn place_actions_at_address(cx: &mut VisualTestContext) {
    cx.update(|_, cx| {
        crate::settings::SettingsStore::global(cx).update(cx, |store, cx| {
            store.update(
                |s| {
                    s.toolbar_address_actions = ToolbarItem::ACTIONS
                        .into_iter()
                        .filter(|item| *item != ToolbarItem::Compare)
                        .collect();
                },
                cx,
            );
        });
    });
    settle(cx);
}

/// Selects `view`'s first item alone.
fn select_one(cx: &mut VisualTestContext, view: &Entity<Explorer>) {
    view.update(cx, |v, cx| {
        v.selection.clear();
        if let Some(entry) = v.view().and_then(|entries| entries.first().cloned()) {
            v.selection.select_name(entry.name);
        }
        cx.notify();
    });
    settle(cx);
    assert_eq!(view.update(cx, |v, _| v.selection.len()), 1);
}

/// Default layout-editor order; the trailing actions move to More as width decreases.
const FILE_BUTTONS: [&str; 6] = [
    "new-folder",
    "sel-copy",
    "paste",
    "sel-open",
    "sel-rename",
    "sel-delete",
];

/// Navigation depth must not affect the toolbar's width allocation or overflow order.
#[gpui::test]
fn the_buttons_fold_by_the_width_alone(cx: &mut TestAppContext) {
    let (_ws, view, cx) = open_pair(cx, 2200.);
    place_actions_at_address(cx);
    cx.update(|_, cx| {
        crate::settings::SettingsStore::global(cx)
            .update(cx, |s, cx| s.update(|st| st.preview_pane = true, cx));
    });
    let levels = iris_core::path::breadcrumbs(std::path::Path::new(ISSUE)).len();
    // Everything drawn; some buttons in "⋯"; only "⋯".
    let mut seen = [false; 3];
    let mut collapsed = false;
    // Steps smaller than the room any stage spans.
    for width in (500..=2200_u16).rev().step_by(20) {
        cx.simulate_resize(size(px(f32::from(width)), px(650.)));
        settle(cx);
        go(cx, &view, SHALLOW);
        select_one(cx, &view);
        let shallow = row_drawn(cx);
        go(cx, &view, ISSUE);
        select_one(cx, &view);
        let deep = row_drawn(cx);
        let drawn = FILE_BUTTONS.map(|id| cx.debug_bounds(id).is_some());
        let more = cx.debug_bounds("toolbar-more").is_some();
        let sort = cx.debug_bounds("sort-options").is_some();
        let switcher = cx.debug_bounds("view-switcher").is_some();
        let shown = super::path_bar::crumbs(cx).len();
        let share = view.update(cx, |v, _| v.path_bar_share_for_test());
        let row = view.update(cx, |v, _| v.row_debug_for_test());
        let at = format!(
            "{width} px: {drawn:?}, ⋯ {more}, sort {sort}, switcher {switcher}, \
             {shown} of {levels}, share {share:?}; {row}"
        );
        assert_eq!(deep.0, shallow.0, "the same row in either folder: {at}");
        assert!(
            near(deep.1, shallow.1, 0.5),
            "the same path bar in either folder, {:?} and {:?}: {at}",
            deep.1,
            shallow.1
        );
        assert!(drawn.windows(2).all(|w| w[0] || !w[1]), "{at}");
        if drawn.contains(&true) {
            assert!(deep.1 >= share - px(0.5), "address share: {at}");
        }
        assert!(switcher, "the status-bar layout button stays visible: {at}");
        assert_eq!(more, drawn.contains(&false) || !sort, "{at}");
        assert!(
            bounds(cx, "path-bar").right() <= bounds(cx, "address-actions").left(),
            "{at}"
        );
        collapsed |= shown < levels;
        if !more {
            seen[0] = true;
        } else if drawn.contains(&false) && drawn[0] {
            seen[1] = true;
        } else if !drawn[0] {
            seen[2] = true;
        }
    }
    assert_eq!(seen, [true; 3], "every stage at some width");
    assert!(
        collapsed,
        "the deep path collapsed levels in its box on the way"
    );
}

/// #528, as reported: in a window about 960 px wide, one file selected in a five-level folder
/// (`D:\Transfer\Programs\Word\Macros`) left only "● 1 ⋯" beside the whole path, every button in
/// "⋯", and with nothing selected the path collapsed anyway. Now the path bar keeps its share of
/// the pane and the buttons there is room for beside it show, as in a shallow folder.
#[gpui::test]
fn a_medium_window_keeps_the_buttons_in_a_deep_folder(cx: &mut TestAppContext) {
    let (_ws, view, cx) = open_pair(cx, 1080.);
    select_one(cx, &view);
    let deep = row_drawn(cx);
    assert!(
        cx.debug_bounds("sel-delete").is_some() || cx.debug_bounds("status-actions-more").is_some(),
        "file actions remain reachable by the view controls: {deep:?}"
    );
    let path = bounds(cx, "path-bar");
    let actions = bounds(cx, "selection-actions");
    assert!(
        bounds(cx, "status-row").contains(&actions.center()),
        "{actions:?}"
    );
    assert!(path.size.width >= px(160.), "{path:?}");
    // Drawn whole, not cut off by the row.
    if let Some(delete) = cx.debug_bounds("sel-delete") {
        assert!(
            delete.right() <= actions.right() + px(0.5),
            "{delete:?} {actions:?}"
        );
    }
    go(cx, &view, SHALLOW);
    select_one(cx, &view);
    assert_eq!(row_drawn(cx).0, deep.0, "the same row in a shallow folder");
}

/// The status-bar layout controls stay visible; a folded Sort remains in the toolbar overflow.
#[gpui::test]
fn the_view_tools_fold_in_order(cx: &mut TestAppContext) {
    let (_ws, _view, cx) = open_deep(cx, 1600.);
    for width in [1600., 900., 660.] {
        cx.simulate_resize(size(px(width), px(650.)));
        settle(cx);
        assert!(cx.debug_bounds("view-cycle").is_some());
        assert!(cx.debug_bounds("view-options").is_some());
        let sort = cx.debug_bounds("sort-options").is_some();
        let more = cx.debug_bounds("toolbar-more").is_some();
        assert!(sort || more);
    }
}

#[gpui::test]
fn the_main_layout_button_cycles_and_the_arrow_opens_options(cx: &mut TestAppContext) {
    use crate::explorer::ViewMode;
    let (_ws, view, cx) = open_deep(cx, 1400.);
    for mode in [ViewMode::Icons, ViewMode::Columns, ViewMode::Details] {
        let at = bounds(cx, "view-cycle").center();
        press(cx, at);
        assert_eq!(view.update(cx, |view, _| view.view_mode), mode);
    }
    let arrow = bounds(cx, "view-options").center();
    press(cx, arrow);
    assert!(cx.debug_bounds("vo-details").is_some());
}

/// #474: Sort folded into "⋯" is in its menu, with the current column and direction checked,
/// and in reach from the keyboard: F6 to the pane row, the arrows to "⋯", Enter.
#[gpui::test]
fn the_folded_sort_is_in_the_menu(cx: &mut TestAppContext) {
    let (_ws, view, cx) = open_deep(cx, 2000.);
    // Sort alone must create a More button even when the user hides every file action.
    cx.update(|_, cx| {
        crate::settings::SettingsStore::global(cx).update(cx, |store, cx| {
            store.update(|s| s.toolbar_hidden = ToolbarItem::ACTIONS.to_vec(), cx);
        });
    });
    settle(cx);
    assert!(cx.debug_bounds("toolbar-more").is_none());
    let mut found = None;
    for width in (400..=2000_u16).rev().step_by(20) {
        cx.simulate_resize(size(px(f32::from(width)), px(650.)));
        settle(cx);
        if cx.debug_bounds("sort-options").is_none() && cx.debug_bounds("toolbar-more").is_some() {
            found = Some(width);
            break;
        }
    }
    found.expect("a width with Sort in ⋯");
    view.update_in(cx, Explorer::focus_toolbar);
    settle(cx);
    for _ in 0..20 {
        if keyboard_on(cx, "toolbar-more") {
            break;
        }
        cx.simulate_keystrokes("right");
        settle(cx);
    }
    assert!(keyboard_on(cx, "toolbar-more"));
    // GPUI presses the focused control on the release of Enter.
    cx.simulate_keystrokes("enter");
    let keystroke = gpui::Keystroke::parse("enter").unwrap();
    cx.update(|window, cx| {
        window.dispatch_event(
            gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke }),
            cx,
        );
    });
    settle(cx);
    let labels = view
        .update(cx, |v, _| {
            v.context_menu
                .open
                .as_ref()
                .map(crate::explorer::ContextMenuForTest::labels)
        })
        .expect("Enter on ⋯ opens the folder's menu");
    let sort_by = format!("{} ›", t!("settings.sort_by"));
    assert_eq!(labels, [sort_by]);
    cx.simulate_keystrokes("escape");
    cx.update(|_, cx| {
        crate::settings::SettingsStore::global(cx).update(cx, |store, cx| {
            store.update(|s| s.toolbar_hidden.push(ToolbarItem::Sort), cx);
        });
    });
    settle(cx);
    assert!(
        cx.debug_bounds("toolbar-more").is_none(),
        "user-hidden controls stay hidden"
    );
}

/// #474, #528: each pane of a split tab folds its own row, by its own width: the left pane
/// going from a five-level folder to a shallow one with the same files changes neither pane's
/// row, at any width.
#[gpui::test]
fn each_pane_folds_its_own_row(cx: &mut TestAppContext) {
    let (ws, left, cx) = open_pair(cx, 2400.);
    let right = split(&ws, &left, cx);
    let rows = |cx: &mut VisualTestContext| {
        let left = left.update(cx, |v, _| format!("{:?}", v.row_fold));
        let right = right.update(cx, |v, _| format!("{:?}", v.row_fold));
        (left, right)
    };
    let mut folded = false;
    for width in (800..=2400_u16).rev().step_by(40) {
        cx.simulate_resize(size(px(f32::from(width)), px(650.)));
        settle(cx);
        let deep = rows(cx);
        go(cx, &left, SHALLOW);
        let shallow = rows(cx);
        assert_eq!(deep, shallow, "{width} px: the same rows in either folder");
        folded |= left.update(cx, |v, _| v.row_fold.sort);
        go(cx, &left, ISSUE);
    }
    assert!(folded, "the left pane folded Sort on the way");
}

/// Locate the actual handoff while resizing. Compare stays alongside the split and preview controls.
fn fold_sync(cx: &mut VisualTestContext) {
    assert!(cx.debug_bounds("toggle-sync").is_some());
    for width in (600..=1800_u16).rev().step_by(20) {
        cx.simulate_resize(size(px(f32::from(width)), px(650.)));
        settle(cx);
        if cx.debug_bounds("toggle-sync").is_none() {
            assert!(cx.debug_bounds("toolbar-more").is_some());
            assert!(cx.debug_bounds("toggle-compare").is_some());
            return;
        }
    }
    panic!("sync never moved into the right pane's overflow");
}

#[gpui::test]
fn the_folded_sync_toggle_takes_its_access_key(cx: &mut TestAppContext) {
    let (ws, left, cx) = open_deep(cx, 1900.);
    let right = split(&ws, &left, cx);
    fold_sync(cx);
    for (locale, on) in [("en", true), ("zh-TW", false)] {
        rust_i18n::set_locale(locale);
        press_row_more(cx);
        let label = t!("compare.sync_tip").into_owned();
        let key = right.update(cx, |v, _| {
            v.context_menu.open.as_ref().unwrap().key_of(&label)
        });
        let text = if locale == "en" {
            label
        } else {
            format!("{label}(N)")
        };
        assert_eq!(key, Some(('N', text)));
        cx.simulate_keystrokes("n");
        settle(cx);
        assert!(right.update(cx, |v, _| v.context_menu.open.is_none()));
        assert_eq!(right.update(cx, |v, _| v.pane.synced), on);
    }
    rust_i18n::set_locale("en");
}

#[gpui::test]
fn the_split_overflow_lists_only_folded_toggles(cx: &mut TestAppContext) {
    let (ws, left, cx) = open_deep(cx, 1900.);
    let right = split(&ws, &left, cx);
    fold_sync(cx);
    let sync = t!("compare.sync_tip").into_owned();
    let compare = t!("compare.compare_tip").into_owned();
    for on in [false, true] {
        press_row_more(cx);
        let (labels, checked) = right.update(cx, |v, _| {
            let menu = v.context_menu.open.as_ref().unwrap();
            (menu.labels(), menu.checked_labels())
        });
        assert!(labels.contains(&sync));
        assert!(
            !labels.contains(&compare),
            "Compare has its own visible button"
        );
        assert_eq!(checked.contains(&sync), on);
        super::popup_menus::highlight_row(cx, &sync);
        cx.simulate_keystrokes("enter");
        settle(cx);
        assert_eq!(right.update(cx, |v, _| v.pane.synced), !on);
    }
    let compare = bounds(cx, "toggle-compare").center();
    press(cx, compare);
    assert!(right.update(cx, |v, _| v.pane.comparing));
}

/// #538: while the window narrows a frame at a time (as a resize does, or the preview pane sliding
/// in), the path bar's levels fold into "…" and the drive stays whole in every frame. The levels
/// are decided from the bar's width on the frame before, so they come out a little over; the
/// middle levels and the current folder take that, never the drive's short name.
#[gpui::test]
fn the_drive_stays_whole_while_the_path_folds(cx: &mut TestAppContext) {
    let (_ws, _view, cx) = open_deep(cx, 1600.);
    let drive = bounds(cx, "crumb-0").size.width;
    let mut folded = false;
    for width in (600..=1600_u16).rev().step_by(23) {
        cx.simulate_resize(size(px(f32::from(width)), px(650.)));
        // One frame per size, as an animation draws: no settling in between.
        cx.run_until_parked();
        if bounds(cx, "path-bar").size.width < px(260.) {
            break;
        }
        let crumb = cx
            .debug_bounds("crumb-0")
            .unwrap_or_else(|| panic!("{width} px: the drive is drawn"));
        assert!(
            near(crumb.size.width, drive, 0.5),
            "{width} px: the drive is {crumb:?}, whole {drive:?}"
        );
        folded |= cx.debug_bounds("crumb-more").is_some();
    }
    assert!(folded, "the path folded on the way");
}

/// Resizes the window and draws the way the platform does: a frame at the new size, then one
/// for each next-frame request, and no other. [`settle`] refreshes on its own, which hid a row
/// that asked for its second frame while drawing, where the request is dropped (#528).
fn resize_like_the_platform(cx: &mut VisualTestContext, width: f32) {
    cx.simulate_resize(size(px(width), px(650.)));
    cx.run_until_parked();
    for _ in 0..8 {
        if cx.update(gpui::Window::simulate_next_frame) == 0 {
            break;
        }
        cx.run_until_parked();
    }
}

/// What the pane row drew last: which of one item's buttons, "⋯", and whether the path bar
/// collapsed levels into "…".
fn row_state(cx: &mut VisualTestContext) -> ([bool; 6], bool, bool) {
    let drawn = FILE_BUTTONS.map(|id| cx.debug_bounds(id).is_some());
    let more = cx.debug_bounds("toolbar-more").is_some();
    let elided = cx.debug_bounds("crumb-more").is_some();
    (drawn, more, elided)
}

/// #528: as the window narrows step by step, each step's row is laid out for its own width at
/// once, not the width before: the path bar keeps its share while any selection button is
/// drawn, and drawing more frames changes nothing. Before, the path bar and the selection were
/// laid out a resize step behind.
#[gpui::test]
fn the_pane_row_keeps_up_with_a_resize(cx: &mut TestAppContext) {
    let (_ws, view, cx) = open_deep(cx, 1600.);
    place_actions_at_address(cx);
    select_one(cx, &view);
    for width in (600..=1600_u16).rev().step_by(25) {
        resize_like_the_platform(cx, f32::from(width));
        let now = row_state(cx);
        let (drawn, ..) = now;
        if drawn.contains(&true) {
            let path = bounds(cx, "path-bar").size.width;
            let share = view.update(cx, |v, _| v.path_bar_share_for_test());
            assert!(
                path >= share - px(0.5),
                "{width} px: buttons {drawn:?} beside a path bar {path:?} short of {share:?}"
            );
        }
        settle(cx);
        assert_eq!(
            row_state(cx),
            now,
            "{width} px: settled on the first frames"
        );
    }
}

/// F6 and the arrows reach the split pane's overflow. Its rename command reflects the selection.
#[gpui::test]
fn the_folded_selection_opens_from_the_keyboard(cx: &mut TestAppContext) {
    let (ws, left, cx) = open_deep(cx, 1000.);
    place_actions_at_address(cx);
    let view = split(&ws, &left, cx);
    select(cx, &view, true);
    assert!(
        cx.debug_bounds("toolbar-more").is_some(),
        "buttons in ⋯ at this width"
    );
    view.update_in(cx, Explorer::focus_toolbar);
    settle(cx);
    for _ in 0..20 {
        if keyboard_on(cx, "toolbar-more") {
            break;
        }
        cx.simulate_keystrokes("right");
        settle(cx);
    }
    assert!(keyboard_on(cx, "toolbar-more"));
    // GPUI presses the focused control on the release of Enter.
    cx.simulate_keystrokes("enter");
    let keystroke = gpui::Keystroke::parse("enter").unwrap();
    cx.update(|window, cx| {
        window.dispatch_event(
            gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke }),
            cx,
        );
    });
    settle(cx);
    let labels = view
        .update(cx, |v, _| {
            v.context_menu
                .open
                .as_ref()
                .map(crate::explorer::ContextMenuForTest::labels)
        })
        .expect("Enter on ⋯ opens the selection's menu");
    for label in [t!("menu.batch_rename"), t!("sel.delete")] {
        assert!(
            labels.iter().any(|item| item == label.as_ref()),
            "{labels:?}"
        );
    }
}

/// A split pane in a small window has no room for any of the selection's buttons: they all fold
/// into "⋯", which opens the selection's menu, and the status row still says how many are
/// selected. A wide pane keeps the buttons.
#[gpui::test]
fn a_narrow_pane_folds_the_selection_actions_into_a_menu(cx: &mut TestAppContext) {
    // Wide enough for the deep path to show every level with the buttons and the view tools
    // out.
    let (ws, left, cx) = open_deep(cx, 2000.);
    cx.simulate_keystrokes("ctrl-a");
    settle(cx);
    assert!(
        cx.debug_bounds("toolbar-more").is_none(),
        "a wide pane keeps its buttons"
    );

    cx.simulate_resize(size(px(800.), px(650.)));
    settle(cx);
    let right = split(&ws, &left, cx);
    cx.simulate_keystrokes("ctrl-a");
    settle(cx);
    assert!(
        [&left, &right]
            .into_iter()
            .any(|v| v.update(cx, |v, _| !v.selection.is_empty())),
        "a pane with a selection"
    );
    assert!(cx.debug_bounds("status-actions-more").is_some());
    // The status rows a screen reader finds, the left pane's first.
    let rows = super::status_chip::status_rows(cx);
    assert_eq!(rows.len(), 2, "a row per pane: {rows:?}");
    for (view, text) in [&left, &right].into_iter().zip(&rows) {
        let count = view.update(cx, |v, _| v.selection.len());
        if count > 0 {
            let selected =
                t!("sel.count", count = iris_core::format::format_count(count)).into_owned();
            assert!(
                text.contains(&selected),
                "the chip says {selected:?}: {text:?}"
            );
        }
    }
    // Both panes may hold a selection: whichever "⋯" is pressed opens its own pane's menu.
    let menus = |cx: &mut VisualTestContext| {
        [&left, &right]
            .into_iter()
            .filter(|v| v.update(cx, |v, _| v.context_menu.open.is_some()))
            .count()
    };
    assert_eq!(menus(cx), 0);
    let more = bounds(cx, "status-actions-more").center();
    press(cx, more);
    assert_eq!(menus(cx), 1, "⋯ opens the selection's menu");
}

/// #179: the Sort button sits in the pane row before the view switcher, and stays in split panes
/// (where the switcher folds into the view options button), opening its own pane's flyout.
#[gpui::test]
fn the_sort_button_sits_before_the_view_switcher(cx: &mut TestAppContext) {
    let (ws, left, cx) = open_deep(cx, 1860.);
    let row = bounds(cx, "pane-row");
    let sort = bounds(cx, "sort-options");
    let options = bounds(cx, "view-options");
    assert!(sort.top() >= row.top() && sort.bottom() <= row.bottom());
    assert!(
        sort.right() <= options.left(),
        "{sort:?} before {options:?}"
    );

    let right = split(&ws, &left, cx);
    let sort = bounds(cx, "sort-options");
    press(cx, sort.center());
    let open: Vec<bool> = [&left, &right]
        .into_iter()
        .map(|v| v.update(cx, |v, _| v.sort_options.is_open()))
        .collect();
    assert_eq!(
        open.iter().filter(|o| **o).count(),
        1,
        "one pane's flyout: {open:?}"
    );
}

/// Tabs on top, as in VS Code: the title row (search, window buttons) stays on top, as with tabs
/// in the sidebar; the tab strip goes under it, over the panes.
fn set_tabs(cx: &mut VisualTestContext, layout: crate::settings::TabLayout) {
    cx.update(|_, cx| {
        crate::settings::SettingsStore::global(cx).update(cx, |s, cx| {
            s.update(|st| st.tab_layout = layout, cx);
        });
    });
    settle(cx);
}

#[gpui::test]
fn file_action_slots_do_not_shift_when_selection_changes(cx: &mut TestAppContext) {
    let (_ws, view, cx) = open_deep(cx, 1500.);
    let before = bounds(cx, "path-bar").size.width;
    for selected in [false, true] {
        if selected {
            view.update(cx, |view, cx| view.select_index(0, cx));
            settle(cx);
        }
        for id in [
            "new-folder",
            "sel-copy",
            "paste",
            "sel-open",
            "sel-rename",
            "sel-delete",
        ] {
            assert!(cx.debug_bounds(id).is_some(), "missing {id}");
        }
        assert_eq!(bounds(cx, "path-bar").size.width, before);
    }
}

#[gpui::test]
fn a_wide_split_view_keeps_inline_actions_beside_views(cx: &mut TestAppContext) {
    let (ws, left, cx) = open_deep(cx, 1860.);
    split(&ws, &left, cx);
    settle(cx);
    let footer = bounds(cx, "status-row");
    for id in [
        "new-folder",
        "sel-copy",
        "paste",
        "sel-open",
        "sel-rename",
        "sel-delete",
    ] {
        assert!(
            (bounds(cx, id).center().y - footer.center().y).abs() <= px(1.),
            "{id} belongs in the footer"
        );
    }
    assert!(cx.debug_bounds("status-actions-more").is_none());
}

fn wait_for_search_matches(cx: &mut VisualTestContext) {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while cx.debug_bounds("search-match-0").is_none() {
        settle(cx);
        assert!(
            std::time::Instant::now() < deadline,
            "draft results never arrived"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[gpui::test]
fn live_search_preserves_the_folder_until_enter(cx: &mut TestAppContext) {
    let (_ws, view, cx) = open_deep(cx, 1200.);
    let first = view.update(cx, |view, _| {
        Arc::clone(&view.model.as_ref().unwrap().entries[0].name)
    });
    cx.simulate_keystrokes("ctrl-f");
    cx.simulate_input(&first);
    wait_for_search_matches(cx);
    view.update(cx, |view, _| {
        assert!(view.query.is_empty());
        assert!(!view.search.mode);
        assert!(view.search.results.is_none());
    });
    cx.simulate_keystrokes("enter");
    settle(cx);
    assert!(cx.debug_bounds("search-matches").is_none());
    assert_eq!(
        view.update(cx, |view, _| view.query.clone()),
        first.as_ref()
    );
}

#[gpui::test]
fn live_search_restarts_after_clearing_the_query(cx: &mut TestAppContext) {
    let (_ws, view, cx) = open_deep(cx, 1200.);
    let first = view.update(cx, |view, _| {
        Arc::clone(&view.model.as_ref().unwrap().entries[0].name)
    });
    cx.simulate_keystrokes("ctrl-f");
    cx.simulate_input(&first);
    wait_for_search_matches(cx);
    cx.simulate_keystrokes("ctrl-a backspace");
    settle(cx);
    assert!(cx.debug_bounds("search-match-0").is_none());
    cx.simulate_input(&first);
    wait_for_search_matches(cx);
}

#[gpui::test]
fn search_dropdown_uses_quick_look_only_for_a_selected_file(cx: &mut TestAppContext) {
    let (_ws, view, cx) = open_deep(cx, 1200.);
    let file = view.update(cx, |view, _| {
        Arc::clone(&view.model.as_ref().unwrap().entries[0].name)
    });
    cx.simulate_keystrokes("ctrl-f");
    cx.simulate_input(&file);
    wait_for_search_matches(cx);
    cx.simulate_keystrokes("space");
    assert!(!view.update(cx, |view, _| view.quick_look.open));
    cx.simulate_input("more");
    assert_eq!(
        view.update(cx, |view, _| view.editing_query().to_owned()),
        format!("{file} more")
    );
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input(&file);
    wait_for_search_matches(cx);
    cx.simulate_keystrokes("down");
    settle(cx);
    assert!(!view.update(cx, |view, _| view.quick_look.open));
    cx.simulate_keystrokes("space");
    assert!(view.update(cx, |view, _| view.quick_look.open));
    assert_eq!(
        view.update(cx, |view, _| view.editing_query().to_owned()),
        file.as_ref()
    );
    cx.simulate_keystrokes("space");
    assert!(!view.update(cx, |view, _| view.quick_look.open));
    cx.simulate_keystrokes("space escape");
    assert!(!view.update(cx, |view, _| view.quick_look.open));
    cx.simulate_keystrokes("backspace space");
    assert!(!view.update(cx, |view, _| view.quick_look.open));
    cx.simulate_keystrokes("escape");
    cx.simulate_keystrokes("escape");
    settle(cx);
    assert!(view.update(cx, |view, _| view.query.is_empty()));
}

#[gpui::test]
fn settings_and_folders_share_the_path_and_refresh_geometry(cx: &mut TestAppContext) {
    let (_ws, _view, cx) = open_deep(cx, 1200.);
    for direction in [
        crate::settings::TabLayout::Horizontal,
        crate::settings::TabLayout::Vertical,
    ] {
        set_tabs(cx, direction);
        settle(cx);
        let before = [
            bounds(cx, "path-bar"),
            bounds(cx, "refresh"),
            bounds(cx, "back"),
        ];
        cx.dispatch_action(crate::workspace::OpenSettings);
        settle(cx);
        let dialog = bounds(cx, "settings-dialog");
        let search = bounds(cx, "settings-search");
        assert!(dialog.contains(&search.center()));
        assert_eq!(
            before,
            [
                bounds(cx, "path-bar"),
                bounds(cx, "refresh"),
                bounds(cx, "back")
            ]
        );
        cx.simulate_keystrokes("escape");
        settle(cx);
    }
}

#[gpui::test]
fn address_submit_pill_and_quick_look_follow_the_draft_selection(cx: &mut TestAppContext) {
    let (_ws, view, cx) = open_deep(cx, 1200.);
    settle(cx);
    cx.simulate_keystrokes("ctrl-f");
    assert!(cx.debug_bounds("address-submit").is_none());
    cx.simulate_input("file_");
    wait_for_search_matches(cx);
    assert!(cx.debug_bounds("address-submit").is_some());
    cx.simulate_keystrokes("down space");
    settle(cx);
    let shown = |cx: &mut VisualTestContext| {
        view.update(cx, |view, cx| {
            view.preview
                .read(cx)
                .shown()
                .map(|preview| Arc::clone(&preview.entry.name))
                .unwrap()
        })
    };
    let first = shown(cx);
    assert!(cx.debug_bounds("ql-neighbors").is_some());
    cx.simulate_keystrokes("down");
    settle(cx);
    let second = shown(cx);
    assert_ne!(first, second);
    cx.simulate_keystrokes("up");
    settle(cx);
    assert_eq!(shown(cx), first);
    cx.executor().advance_clock(Duration::from_millis(1900));
    settle(cx);
    assert!(cx.debug_bounds("ql-neighbors").is_none());
    cx.simulate_keystrokes("down");
    settle(cx);
    assert_eq!(shown(cx), second);
    assert!(cx.debug_bounds("ql-neighbors").is_some());
    cx.simulate_keystrokes("space");
    assert!(!view.update(cx, |view, _| view.quick_look.open));
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end Quick Look sequence across recent and recycle bin items"
)]
fn quick_look_continues_through_recent_and_recycled_items(cx: &mut TestAppContext) {
    use super::dialog_keys::release;
    use iris_core::takeover::Target;
    let fs = FakeFs::new();
    fs.insert_many(DEEP, 1);
    fs.insert_dir(
        r"C:\docs",
        vec![file("first.txt", 5), file("second.txt", 10)],
    );
    let shell = Arc::new(FakeShell::default());
    let now = SystemTime::now();
    *shell.recent.lock() = ["first.txt", "second.txt"]
        .into_iter()
        .enumerate()
        .map(|(i, name)| crate::home::RecentFile {
            path: Path::new(r"C:\docs").join(name),
            used: now - Duration::from_secs(i as u64),
        })
        .collect();
    *shell.recycled.lock() = ["first.txt", "second.txt"]
        .into_iter()
        .enumerate()
        .map(|(i, name)| crate::shell::RecycledItem {
            now: Path::new(r"C:\docs")
                .join(name)
                .to_string_lossy()
                .into_owned(),
            from: PathBuf::from(r"C:\docs"),
            deleted: Some(now - Duration::from_secs(i as u64)),
            name: name.to_owned(),
            size: 5,
            is_dir: false,
        })
        .collect();
    let (ws, cx) = setup_workspace_with(cx, fs, Arc::clone(&shell), DEEP);
    cx.simulate_resize(size(px(1200.), px(950.)));
    screen::connect(cx);
    for (target, selector, first_key) in [
        (Target::Home, "home-recent", "end"),
        (Target::RecycleBin, "recycle-row", "up"),
    ] {
        cx.update(|window, cx| {
            ws.update(cx, |ws, cx| {
                ws.open_external(target.clone(), Vec::new(), window, cx);
            });
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        if target == Target::Home {
            super::sidebar_home::click_recent_in_wide_home(cx, deadline);
        }
        while !screen::Screen::read(cx)
            .nodes()
            .any(|node| node.element().contains(selector) && node.label().contains("first.txt"))
        {
            settle(cx);
            assert!(
                Instant::now() < deadline,
                "page items never arrived: {selector}"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        let view = ws.update(cx, |ws, _| ws.active_view().clone());
        cx.simulate_keystrokes(first_key);
        cx.simulate_keystrokes("space");
        settle(cx);
        let shown = |cx: &mut VisualTestContext| {
            view.update(cx, |view, cx| {
                view.preview
                    .read(cx)
                    .shown()
                    .map(|preview| Arc::clone(&preview.entry.name))
                    .unwrap()
            })
        };
        let first = shown(cx);
        assert!(cx.debug_bounds("ql-neighbors").is_some());
        cx.simulate_keystrokes(if first_key == "end" { "up" } else { "down" });
        settle(cx);
        let second = shown(cx);
        assert_ne!(second, first, "{selector}");
        if target == Target::Home {
            cx.update(|_, cx| {
                crate::settings::SettingsStore::global(cx).update(cx, |store, cx| {
                    store.update(|settings| settings.confirm_recycle = true, cx);
                });
            });
            cx.simulate_keystrokes("delete");
            release(cx, "delete");
            settle(cx);
            assert!(
                screen::Screen::read(cx)
                    .with_role("AlertDialog")
                    .next()
                    .is_some()
            );
            cx.simulate_keystrokes("escape");
            settle(cx);
            assert_eq!(shown(cx), second);
            assert!(shell.ops().is_empty());
        }
        if target == Target::RecycleBin {
            cx.simulate_keystrokes("delete");
            release(cx, "delete");
            settle(cx);
            assert!(
                screen::Screen::read(cx)
                    .with_role("AlertDialog")
                    .next()
                    .is_some()
            );
            assert!(shell.purged.lock().is_empty());
            assert_eq!(shown(cx), second);
            cx.simulate_keystrokes("escape");
            settle(cx);
            assert_eq!(shown(cx), second);
            assert!(
                screen::Screen::read(cx)
                    .with_role("AlertDialog")
                    .next()
                    .is_none()
            );
            cx.simulate_keystrokes("delete");
            release(cx, "delete");
            settle(cx);
            let screen = screen::Screen::read(cx);
            let focused = screen.focused().map(|node| node.element().to_owned());
            assert!(
                focused
                    .as_ref()
                    .is_some_and(|id| id.contains("recycle-ask-ok")),
                "{focused:?}"
            );
            cx.simulate_keystrokes("enter");
            release(cx, "enter");
            wait_screen(cx, "exact previewed item was purged", |_| {
                *shell.purged.lock() == [second.as_ref()]
            });
            wait_until_app(cx, &view, "preview moves after purging", |view, cx| {
                view.preview
                    .read(cx)
                    .shown()
                    .is_some_and(|shown| shown.entry.name == first)
            });
        }
        cx.simulate_keystrokes("escape");
        assert!(!view.update(cx, |view, _| view.quick_look.open));
    }
}

#[gpui::test]
fn omnibox_pill_follows_search_and_location_intent(cx: &mut TestAppContext) {
    let (_ws, view, cx) = open_deep(cx, 1200.);
    cx.simulate_keystrokes("ctrl-l");
    cx.simulate_input("ext:txt quarterly");
    settle(cx);
    assert!(cx.debug_bounds("address-submit-search").is_some());
    let search = bounds(cx, "address-submit");
    assert!(search.size.width < theme::scaled_px(88.));
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input(OTHER);
    wait_until_app(cx, &view, "location validation", |view, cx| {
        view.address_is_valid(cx)
    });
    assert!(cx.debug_bounds("address-submit-go").is_some());
    let go = bounds(cx, "address-submit");
    assert_eq!(
        go.right(),
        search.right(),
        "the actions share the trailing edge"
    );
    assert!(
        go.size.width < search.size.width,
        "the hint follows the label"
    );
    cx.simulate_click(go.center(), Modifiers::none());
    wait_until(cx, &view, "path navigation", loaded(OTHER));
}

#[gpui::test]
fn the_vertical_toolbar_and_narrow_drawer_keep_the_folder(cx: &mut TestAppContext) {
    let (_ws, view, cx) = open_deep(cx, 950.);
    let generation = view.update(cx, |view, _| view.model.as_ref().unwrap().generation);
    set_tabs(cx, crate::settings::TabLayout::Vertical);
    let pane = bounds(cx, "pane-row");
    let title = bounds(cx, "title-row");
    assert_eq!(title.top(), px(0.));
    assert_eq!(bounds(cx, "sidebar-column").top(), title.bottom());
    assert!(bounds(cx, "back").left() < bounds(cx, "sidebar-column").right());
    assert!(pane.top() <= title.bottom());
    assert!(cx.debug_bounds("fusion-sidebar").is_some());
    assert!(bounds(cx, "caption-lead").size.width >= px(40.));
    cx.simulate_resize(size(px(620.), px(650.)));
    settle(cx);
    assert!(cx.debug_bounds("fusion-sidebar").is_none());
    let toggle = bounds(cx, "sidebar-drawer-toggle").center();
    press(cx, toggle);
    assert!(cx.debug_bounds("narrow-sidebar").is_some());
    assert_eq!(
        view.update(cx, |view, _| view.model.as_ref().unwrap().generation),
        generation
    );
}

#[gpui::test]
fn back_history_contains_both_directions_with_the_current_location_checked(
    cx: &mut TestAppContext,
) {
    let (ws, view, cx) = open_deep(cx, 1200.);
    go(cx, &view, OTHER);
    cx.simulate_keystrokes("alt-left");
    wait_until(cx, &view, "back to reports", loaded(DEEP));
    let button = bounds(cx, "back").center();
    cx.simulate_mouse_down(button, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(button, MouseButton::Right, Modifiers::none());
    settle(cx);
    let (labels, checks) = ws.update(cx, |ws, _| {
        (ws.menu_labels().unwrap(), ws.menu_checks().unwrap())
    });
    assert_eq!(labels, ["reports", "other"]);
    assert_eq!(checks, [true, false]);
}

#[gpui::test]
fn caption_context_menu_marks_the_current_tab_direction(cx: &mut TestAppContext) {
    let (ws, view, cx) = open_deep(cx, 1200.);
    let generation = view.update(cx, |view, _| view.model.as_ref().unwrap().generation);
    for (layout, expected) in [
        (crate::settings::TabLayout::Horizontal, [true, false]),
        (crate::settings::TabLayout::Vertical, [false, true]),
    ] {
        set_tabs(cx, layout);
        let drag = bounds(cx, "caption-lead").center();
        cx.simulate_mouse_down(drag, MouseButton::Right, Modifiers::none());
        cx.simulate_mouse_up(drag, MouseButton::Right, Modifiers::none());
        settle(cx);
        let (labels, checks) = ws.update(cx, |ws, _| {
            (ws.menu_labels().unwrap(), ws.menu_checks().unwrap())
        });
        assert_eq!(&labels[..2], ["Horizontal tabs", "Vertical tabs"]);
        assert_eq!(&checks[..2], expected);
        cx.simulate_keystrokes("escape");
    }
    assert_eq!(
        view.update(cx, |view, _| view.model.as_ref().unwrap().generation),
        generation
    );
}

#[gpui::test]
fn vertical_sidebar_has_one_toggle_and_reuses_the_full_tab_list(cx: &mut TestAppContext) {
    let (_ws, _view, cx) = open_deep(cx, 1000.);
    set_tabs(cx, crate::settings::TabLayout::Vertical);
    screen::connect(cx);
    let toggle_count = |cx: &mut VisualTestContext| {
        screen::Screen::read(cx)
            .nodes()
            .filter(|node| {
                node.json()["element_id"]
                    .as_str()
                    .is_some_and(|id| id.contains("\"sidebar-toggle\""))
            })
            .count()
    };
    assert_eq!(toggle_count(cx), 1);
    let pinned = bounds(cx, "fusion-sidebar");
    assert_eq!(
        bounds(cx, "sidebar-column").top(),
        bounds(cx, "title-row").bottom()
    );
    cx.simulate_keystrokes("ctrl-b");
    cx.executor().advance_clock(Duration::from_millis(350));
    settle(cx);
    assert_eq!(toggle_count(cx), 1);
    assert!(cx.debug_bounds("fusion-sidebar").is_none());
    let rail = bounds(cx, "sidebar-rail");
    cx.simulate_mouse_move(rail.center(), None, Modifiers::none());
    cx.executor().advance_clock(Duration::from_millis(120));
    settle(cx);
    cx.executor().advance_clock(Duration::from_millis(150));
    settle(cx);
    assert_eq!(toggle_count(cx), 1);
    assert_eq!(bounds(cx, "fusion-sidebar").size, pinned.size);
    assert!(cx.debug_bounds("sidebar-rail").is_none());
}

#[gpui::test]
fn collapsed_sidebar_icons_follow_expanded_rows(cx: &mut TestAppContext) {
    use crate::settings::TabLayout;

    let (ws, _view, cx) = open_deep(cx, 1000.);
    ws.update_in(cx, |ws, window, cx| {
        for i in 1..3 {
            ws.open_tab(
                PathBuf::from(format!(r"C:\tabs\tab{i}")),
                i,
                false,
                window,
                cx,
            );
        }
    });
    settle(cx);
    for (layout, selectors) in [
        (TabLayout::Horizontal, &[("rail Home", "open-home")][..]),
        (
            TabLayout::Vertical,
            &[
                ("rail-tab-0", "tab-0"),
                ("rail-tab-1", "tab-1"),
                ("rail-tab-2", "tab-2"),
                ("rail-new-tab", "vertical-new-tab"),
                ("open-workspaces", "open-workspaces"),
            ][..],
        ),
    ] {
        set_tabs(cx, layout);
        cx.simulate_scale_factor_change(1.);
        settle(cx);
        let expanded: Vec<_> = selectors
            .iter()
            .map(|&(_, row)| bounds(cx, row).center().y)
            .collect();
        let x = if layout == TabLayout::Vertical {
            theme::s_8()
        } else {
            theme::s_12()
        };
        let icon_center = x + theme::s_8() + theme::icon() / 2.;
        cx.simulate_keystrokes("ctrl-b");
        cx.executor().advance_clock(Duration::from_millis(200));
        settle(cx);
        for dpi in [1., 1.25, 1.5] {
            cx.simulate_scale_factor_change(dpi);
            settle(cx);
            let middle = bounds(cx, "sidebar-rail").center().x;
            let toggle = bounds(cx, "sidebar-toggle").center().x;
            // GPUI snaps fractional positions to a physical pixel.
            assert!((toggle - middle).abs() <= px(0.5 / dpi + 0.01));
            for (&(selector, _), &y) in selectors.iter().zip(&expanded) {
                let center = bounds(cx, selector).center();
                assert!(
                    (center.x - icon_center).abs() <= px(1. / dpi + 0.01),
                    "{selector} at {dpi}: {center:?} expected {icon_center:?}"
                );
                assert!(
                    (center.y - y).abs() <= px(1. / dpi + 0.01),
                    "{selector} at {dpi}: {center:?} expected {y:?}"
                );
            }
        }
        cx.simulate_keystrokes("ctrl-b");
        cx.executor().advance_clock(Duration::from_millis(200));
        settle(cx);
    }
}

#[gpui::test]
fn vertical_tab_top_follows_each_page_card_and_workspaces_does_not_scroll(cx: &mut TestAppContext) {
    let (ws, _view, cx) = open_deep(cx, 1000.);
    set_tabs(cx, crate::settings::TabLayout::Vertical);
    assert_eq!(bounds(cx, "tab-0").top(), bounds(cx, "paper").top());
    open_home(cx, false);
    settle(cx);
    assert_eq!(bounds(cx, "tab-0").top(), bounds(cx, "home-paper").top());
    click_drawn(cx, "open-settings");
    assert!(cx.debug_bounds("settings-dialog").is_some());
    assert_eq!(bounds(cx, "tab-0").top(), bounds(cx, "home-paper").top());
    close_settings(cx);

    let initial = bounds(cx, "open-workspaces");
    let plus = bounds(cx, "vertical-new-tab");
    assert_eq!(initial.top() - plus.bottom(), theme::h_row_side());
    let first_top = bounds(cx, "fusion-tab-list").top();
    for i in 0..24 {
        ws.update_in(cx, |ws, window, cx| {
            let at = ws.tab_views().count();
            ws.open_tab(
                PathBuf::from(format!(r"C:\tabs\tab{i}")),
                at,
                false,
                window,
                cx,
            );
        });
    }
    settle(cx);
    let workspace = bounds(cx, "open-workspaces");
    let viewport = bounds(cx, "fusion-tab-list");
    assert!(workspace.top() > initial.top());
    assert_eq!(viewport.top(), first_top);
    assert_eq!(
        bounds(cx, "more-locations").bottom(),
        bounds(cx, "fusion-sidebar").bottom()
    );
    assert_eq!(bounds(cx, "tab-0").top(), viewport.top());
    assert!(cx.debug_bounds("tab-24").is_none());
    cx.simulate_event(gpui::ScrollEvent {
        position: viewport.center(),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-85.))),
        ..gpui::ScrollEvent::default()
    });
    settle(cx);
    let scrolled = bounds(cx, "tab-4").center().y;
    cx.simulate_keystrokes("ctrl-b");
    settle(cx);
    let plus = bounds(cx, "rail-new-tab");
    assert!(
        plus.bottom() <= bounds(cx, "sidebar-rail").bottom(),
        "{plus:?}"
    );
    assert_eq!(bounds(cx, "rail-tab-4").center().y, scrolled);
    cx.simulate_keystrokes("ctrl-b");
    settle(cx);
    assert_eq!(bounds(cx, "tab-4").center().y, scrolled);
    cx.simulate_event(gpui::ScrollEvent {
        position: viewport.center(),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), -viewport.size.height * 3.)),
        ..gpui::ScrollEvent::default()
    });
    settle(cx);
    let plus = bounds(cx, "vertical-new-tab");
    assert!(plus.top() >= bounds(cx, "tab-24").bottom());
    assert!(
        plus.bottom() <= workspace.top(),
        "plus {plus:?}, workspace {workspace:?}"
    );
    assert_eq!(bounds(cx, "open-workspaces"), workspace);
    press(cx, workspace.center());
    assert!(cx.debug_bounds("workspaces-save").is_some());
}

#[gpui::test]
fn tab_motion_moves_the_plus_and_closes_logically_before_the_exit(cx: &mut TestAppContext) {
    use crate::settings::TabLayout;

    for (layout, slot, plus, ghost) in [
        (
            TabLayout::Horizontal,
            "horizontal-tab-slot-1",
            "strip-new-tab",
            "horizontal-tab-exit",
        ),
        (
            TabLayout::Vertical,
            "vertical-tab-slot-1",
            "vertical-new-tab",
            "vertical-tab-exit",
        ),
    ] {
        // Different windows keep the tab stack and frame clock independent.
        let (ws, _, view) = open_deep(cx, 1600.);
        set_tabs(view, layout);
        crate::motion::force_for_test(true);
        let axis = |b: Bounds<Pixels>| match layout {
            TabLayout::Horizontal => (b.left(), b.size.width),
            TabLayout::Vertical => (b.top(), b.size.height),
        };
        let step = |cx: &mut VisualTestContext, ms| {
            cx.executor().advance_clock(Duration::from_millis(ms));
            settle(cx);
        };
        let before = axis(bounds(view, plus)).0;
        ws.update_in(view, |ws, window, cx| {
            ws.open_tab(PathBuf::from(OTHER), 1, true, window, cx);
        });
        settle(view);
        let start = axis(bounds(view, slot)).1;
        step(view, 95);
        let middle = axis(bounds(view, slot)).1;
        let plus_middle = axis(bounds(view, plus)).0;
        step(view, 130);
        let full = axis(bounds(view, slot)).1;
        let plus_full = axis(bounds(view, plus)).0;
        assert!(
            start < middle && middle < full,
            "{layout:?}: {start:?}, {middle:?}, {full:?}"
        );
        assert!(
            before < plus_middle && plus_middle < plus_full,
            "{layout:?}"
        );
        ws.update_in(view, |ws, window, cx| {
            ws.close_tab(1, window, cx);
            assert_eq!(ws.tab_views().count(), 1);
        });
        settle(view);
        assert!(view.debug_bounds(ghost).is_some());
        step(view, 85);
        let shrinking = axis(bounds(view, ghost)).1;
        assert!(shrinking > px(0.) && shrinking < full);
        step(view, 120);
        assert!(view.debug_bounds(ghost).is_none());
        assert_eq!(axis(bounds(view, plus)).0, before);
        crate::motion::force_for_test(false);
        ws.update_in(view, |ws, window, cx| {
            ws.open_tab(PathBuf::from(OTHER), 1, true, window, cx);
        });
        settle(view);
        assert_eq!(axis(bounds(view, slot)).1, full);
        ws.update_in(view, |ws, window, cx| ws.close_tab(1, window, cx));
        settle(view);
        assert!(view.debug_bounds(ghost).is_none());
    }
}

#[gpui::test]
fn consecutive_tab_closes_keep_working_after_indices_shift(cx: &mut TestAppContext) {
    let (ws, _, cx) = open_deep(cx, 1600.);
    crate::motion::force_for_test(true);
    ws.update_in(cx, |ws, window, cx| {
        for at in 1..=4 {
            ws.open_tab(PathBuf::from(OTHER), at, true, window, cx);
        }
    });
    cx.executor().advance_clock(Duration::from_millis(220));
    settle(cx);
    for (ix, selector) in [(4, "tab-close-4"), (3, "tab-close-3"), (2, "tab-close-2")] {
        // The active tab changes immediately; its own close button remains clickable while
        // an adjacent slot is still collapsing.
        let at = bounds(cx, selector).center();
        press(cx, at);
        assert_eq!(ws.update(cx, |ws, _| ws.tab_views().count()), ix);
        assert!(cx.debug_bounds("horizontal-tab-exit").is_some());
        cx.executor().advance_clock(Duration::from_millis(18));
        settle(cx);
    }
    cx.executor().advance_clock(Duration::from_millis(200));
    settle(cx);
    assert!(cx.debug_bounds("horizontal-tab-exit").is_none());
    assert_eq!(ws.update(cx, |ws, _| ws.tab_views().count()), 2);
    crate::motion::force_for_test(false);
}

#[gpui::test]
fn caption_controls_fill_the_caption_edge_to_edge(cx: &mut TestAppContext) {
    use crate::settings::TabLayout;

    let (_, _, cx) = open_deep(cx, 1000.);
    for layout in [TabLayout::Horizontal, TabLayout::Vertical] {
        set_tabs(cx, layout);
        let title = bounds(cx, "title-row");
        let min = bounds(cx, "win-min");
        let max = bounds(cx, "win-max");
        let close = bounds(cx, "win-close");
        assert_eq!(min.right(), max.left());
        assert_eq!(max.right(), close.left());
        assert_eq!(close.right(), title.right());
        cx.update(|window, _| {
            for (button, role) in [
                (min, gpui::WindowControlArea::Min),
                (max, gpui::WindowControlArea::Max),
                (close, gpui::WindowControlArea::Close),
            ] {
                let at = point(button.right() - px(1.), px(1.));
                assert_eq!(window.window_control_at_for_test(at), Some(role));
            }
        });
        for button in [min, max, close] {
            assert_eq!(button.top(), title.top());
            assert_eq!(button.bottom(), title.bottom());
        }
    }
}

#[gpui::test]
fn horizontal_sidebar_peek_covers_the_whole_column(cx: &mut TestAppContext) {
    let (_ws, _view, cx) = open_deep(cx, 1000.);
    let pinned = bounds(cx, "sidebar-column");
    let home = bounds(cx, "open-home");
    cx.simulate_keystrokes("ctrl-b");
    cx.executor().advance_clock(Duration::from_millis(350));
    settle(cx);
    let rail = bounds(cx, "sidebar-rail");
    assert!(rail.size.width < pinned.size.width);
    assert_eq!(rail.top(), pinned.top());
    assert_eq!(rail.left(), bounds(cx, "title-row").left());
    assert_eq!(rail.top(), bounds(cx, "address-row").bottom());
    assert_eq!(bounds(cx, "rail Home").center().y, home.center().y);
    cx.simulate_mouse_move(rail.center(), None, Modifiers::none());
    cx.executor().advance_clock(Duration::from_millis(45));
    settle(cx);
    cx.executor().advance_clock(Duration::from_millis(150));
    settle(cx);
    let peek = bounds(cx, "sidebar-peek");
    assert_eq!(peek.top(), pinned.top());
    assert_eq!(peek.bottom(), pinned.bottom());
    assert_eq!(peek.size.width, pinned.size.width);
    assert!(cx.debug_bounds("sidebar-rail").is_none());
}

#[gpui::test]
fn opening_settings_from_the_sidebar_peek_closes_the_peek(cx: &mut TestAppContext) {
    let (_ws, _view, cx) = open_deep(cx, 1000.);
    cx.update(|_, cx| {
        crate::settings::SettingsStore::global(cx).update(cx, |s, cx| {
            s.update(|st| st.material = crate::settings::Material::Acrylic, cx);
        });
    });
    settle(cx);
    cx.simulate_keystrokes("ctrl-b");
    cx.executor().advance_clock(Duration::from_millis(350));
    settle(cx);
    let rail = bounds(cx, "sidebar-rail");
    cx.simulate_mouse_move(rail.center(), None, Modifiers::none());
    cx.executor().advance_clock(Duration::from_millis(45));
    settle(cx);
    cx.executor().advance_clock(Duration::from_millis(180));
    settle(cx);
    assert!(cx.debug_bounds("sidebar-peek").is_some());

    click_drawn(cx, "open-settings");
    assert!(cx.debug_bounds("settings-dialog").is_some());
    assert!(cx.debug_bounds("sidebar-peek").is_none());
    assert!(cx.debug_bounds("sidebar-leaving").is_none());

    cx.simulate_mouse_move(rail.center(), None, Modifiers::none());
    cx.executor().advance_clock(Duration::from_millis(250));
    settle(cx);
    assert!(cx.debug_bounds("sidebar-peek").is_none());
    close_settings(cx);
    assert!(cx.debug_bounds("settings-dialog").is_none());
}

#[gpui::test]
fn acrylic_address_and_sidebar_use_distinct_washes(cx: &mut TestAppContext) {
    let (_ws, view, cx) = open_deep(cx, 1000.);
    theme::set_mica_available(true);
    cx.update(|_, cx| {
        crate::settings::SettingsStore::global(cx).update(cx, |s, cx| {
            s.update(
                |st| {
                    st.theme = crate::settings::ThemeMode::Light;
                    st.material = crate::settings::Material::Acrylic;
                },
                cx,
            );
        });
    });
    settle(cx);
    assert!(theme::acrylic() && !theme::is_dark());
    let (fill, border) = view.update(cx, |v, _| v.path_field_for_test());
    assert_eq!(border, theme::clear());
    assert!(fill.a > theme::wash_strong().a && fill.a < theme::light_address_fill(true).a);
    assert!(theme::sidebar_hover().a > theme::wash_strong().a);
    theme::set_dark(true);
    assert_eq!(theme::sidebar_hover(), theme::wash());
    assert_eq!(
        view.update(cx, |v, _| v.path_field_for_test()),
        crate::components::search_field(false, false)
    );
    theme::set_dark(false);
    theme::set_mica_available(false);
    theme::set_acrylic(false);
}

#[gpui::test]
fn acrylic_sidebar_peek_preserves_the_pane_and_retracts_from_its_current_width(
    cx: &mut TestAppContext,
) {
    let (_ws, view, cx) = open_deep(cx, 1000.);
    theme::set_mica_available(true);
    cx.update(|_, cx| {
        crate::settings::SettingsStore::global(cx).update(cx, |s, cx| {
            s.update(|st| st.material = crate::settings::Material::Acrylic, cx);
        });
    });
    view.update(cx, |v, cx| {
        v.pick_view_mode(crate::explorer::ViewMode::Details, cx);
    });
    settle(cx);
    assert!(theme::acrylic());
    crate::motion::force_for_test(true);
    let frame = |cx: &mut VisualTestContext, ms| {
        cx.executor().advance_clock(Duration::from_millis(ms));
        settle(cx);
    };
    cx.simulate_keystrokes("ctrl-b");
    frame(cx, 180);
    let rail = bounds(cx, "sidebar-rail");
    let pane = bounds(cx, "paper");
    cx.simulate_mouse_move(rail.center(), None, Modifiers::none());
    frame(cx, 45);
    frame(cx, 25);
    let opening = bounds(cx, "sidebar-peek");
    assert_eq!(opening.top(), rail.top());
    assert_eq!(opening.bottom(), rail.bottom());
    assert!(opening.size.width > rail.size.width);
    assert!(opening.size.width < theme::sidebar_full_width());
    assert_eq!(bounds(cx, "paper"), pane);

    cx.simulate_mouse_move(
        point(opening.right() + px(4.), rail.center().y),
        None,
        Modifiers::none(),
    );
    frame(cx, 65);
    let closing = bounds(cx, "sidebar-leaving");
    assert_eq!(closing.top(), rail.top());
    assert_eq!(closing.bottom(), rail.bottom());
    assert!(closing.size.width < theme::sidebar_full_width());
    assert_eq!(bounds(cx, "paper"), pane);
    frame(cx, 25);
    assert!(bounds(cx, "sidebar-leaving").size.width < closing.size.width);
    cx.simulate_mouse_move(rail.center(), None, Modifiers::none());
    frame(cx, 45);
    let reopening = bounds(cx, "sidebar-peek").size.width;
    assert!(reopening > rail.size.width && reopening < closing.size.width);
    frame(cx, 175);
    assert_eq!(
        bounds(cx, "sidebar-peek").size.width,
        theme::sidebar_full_width()
    );
    let sidebar_right = bounds(cx, "sidebar-peek").right();
    cx.update(|window, _| {
        let blur = window
            .painted_backdrop_blurs()
            .iter()
            .find(|blur| blur.feather_right.0 > 0.)
            .expect("the visible Acrylic sidebar paints a gradient");
        assert!(blur.feather_right.0 < blur.bounds.size.width.0);
        let scale = window.scale_factor();
        let above = f32::from(rail.top()) * scale - blur.bounds.top().0;
        assert!((blur.feather_top.0 - f32::from(theme::s_12()) * scale).abs() <= 1.);
        assert!(blur.content_mask.bounds.top().0 <= blur.bounds.top().0);
        assert!((above - blur.feather_top.0 - f32::from(theme::s_4()) * scale).abs() <= 1.);
        assert!((blur.bounds.bottom().0 - f32::from(rail.bottom()) * scale).abs() <= 1.);
        assert_eq!(blur.feather_bottom.0, 0.);
        let overhang = blur.bounds.right().0 - f32::from(sidebar_right) * window.scale_factor();
        assert!(overhang >= f32::from(theme::scaled_px(56.)) * window.scale_factor());
        assert!((0.4..0.5).contains(&(overhang / blur.feather_right.0)));
        assert!((0.55..0.7).contains(&blur.tint.a));
    });
    let row = bounds(cx, "row-0");
    let in_feather = point(bounds(cx, "sidebar-peek").right() + px(4.), row.center().y);
    assert!(row.contains(&in_feather));
    cx.simulate_click(in_feather, Modifiers::none());
    settle(cx);
    assert_eq!(view.update(cx, |v, _| v.selection.len()), 1);
    cx.simulate_mouse_move(pane.center(), None, Modifiers::none());
    frame(cx, 65);
    frame(cx, 175);
    assert!(cx.debug_bounds("sidebar-leaving").is_none());
    assert!(cx.debug_bounds("sidebar-peek").is_none());
    assert_eq!(bounds(cx, "paper"), pane);
    crate::motion::force_for_test(false);
    theme::set_mica_available(false);
    theme::set_acrylic(false);
}

#[gpui::test]
fn manual_sidebar_toggle_continues_from_the_visible_width(cx: &mut TestAppContext) {
    let (_ws, _view, cx) = open_deep(cx, 1000.);
    crate::motion::force_for_test(true);
    let frame = |cx: &mut VisualTestContext, ms| {
        cx.executor().advance_clock(Duration::from_millis(ms));
        settle(cx);
    };
    let path = bounds(cx, "path-bar");
    let width = |cx: &mut VisualTestContext| {
        let sidebar = bounds(cx, "sidebar-column");
        assert_eq!(
            bounds(cx, "tab-strip-tabs").left(),
            theme::horizontal_caption_inset()
        );
        assert_eq!(bounds(cx, "path-bar"), path);
        assert_eq!(sidebar.top(), bounds(cx, "address-row").bottom());
        assert_eq!(sidebar.right(), bounds(cx, "paper").left());
        sidebar.size.width
    };
    let click_toggle = |cx: &mut VisualTestContext| {
        let button = bounds(cx, "sidebar-toggle").center();
        cx.simulate_click(button, Modifiers::none());
        settle(cx);
    };
    let full = width(cx);
    let toggle = bounds(cx, "sidebar-toggle");
    click_toggle(cx);
    frame(cx, 40);
    assert_eq!(bounds(cx, "sidebar-toggle"), toggle);
    assert!(width(cx) < full && width(cx) > theme::rail_w());
    let transitioning_icon = bounds(cx, "rail Home").center().x;
    frame(cx, 160);
    let rail = width(cx);
    assert_eq!(transitioning_icon, bounds(cx, "rail Home").center().x);
    let button = bounds(cx, "sidebar-toggle").center();
    cx.simulate_mouse_move(button, None, Modifiers::none());
    frame(cx, 100);
    assert!(cx.debug_bounds("sidebar-peek").is_none());
    click_toggle(cx);
    frame(cx, 40);
    assert_eq!(bounds(cx, "sidebar-toggle"), toggle);
    assert!(width(cx) > rail && width(cx) < full);
    frame(cx, 160);
    assert_eq!(width(cx), full);

    for (ms, completed) in [(40, false), (175, true)] {
        click_toggle(cx);
        frame(cx, 175);
        let middle = bounds(cx, "sidebar-rail").center();
        cx.simulate_mouse_move(middle, None, Modifiers::none());
        frame(cx, 45);
        frame(cx, ms);
        let peek = bounds(cx, "sidebar-peek");
        assert_eq!(peek.top(), bounds(cx, "address-row").bottom());
        assert_eq!(peek.bottom(), bounds(cx, "sidebar-column").bottom());
        assert_eq!(bounds(cx, "sidebar-toggle"), toggle);
        let visible = peek.size.width;
        if completed {
            assert_eq!(visible, full);
        } else {
            assert!(visible > rail && visible < full);
        }
        let pin = bounds(cx, "sidebar-toggle").center();
        click_toggle(cx);
        assert!((width(cx) - rail).abs() <= px(1.));
        assert!((bounds(cx, "sidebar-docking").size.width - visible).abs() <= px(1.));
        assert!((bounds(cx, "sidebar-toggle").center().x - pin.x).abs() <= px(1.));
        frame(cx, 50);
        assert!(width(cx) > rail && width(cx) < full);
        frame(cx, 150);
        assert_eq!(width(cx), full);
        assert!(cx.debug_bounds("sidebar-peek").is_none());
    }

    crate::motion::force_for_test(false);
    click_toggle(cx);
    assert_eq!(width(cx), rail);
    click_toggle(cx);
    assert_eq!(width(cx), full);
}

#[gpui::test]
fn quick_look_drawer_scrolls_all_items_and_pauses_while_browsing(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_many(DEEP, 100);
    let (ws, cx) = setup_workspace_with(cx, fs, Arc::new(FakeShell::default()), DEEP);
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(DEEP));
    cx.simulate_resize(size(px(1200.), px(650.)));
    view.update(cx, |view, cx| view.select_index(0, cx));
    settle(cx);
    cx.simulate_keystrokes("space");
    settle(cx);

    let card = bounds(cx, "quick-look");
    let stage = bounds(cx, "ql-stage");
    let position = bounds(cx, "ql-position");
    let drawer = bounds(cx, "ql-neighbors");
    let viewport = bounds(cx, "ql-neighbor-viewport");
    assert_eq!(card.bottom() - stage.bottom(), theme::s_8() + px(1.));
    assert_eq!(stage.right() - position.right(), theme::s_8());
    assert_eq!(stage.bottom() - position.bottom(), theme::s_4());
    assert_eq!(drawer.top(), stage.top());
    assert_eq!(drawer.right(), stage.right());
    assert_eq!(drawer.bottom(), stage.bottom());
    assert_eq!(viewport.bottom(), position.top());
    assert!(cx.debug_bounds("ql-neighbor-99").is_none());
    cx.simulate_mouse_move(drawer.center(), None, Modifiers::none());
    cx.simulate_event(gpui::ScrollEvent {
        position: drawer.center(),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-100_000.))),
        ..Default::default()
    });
    settle(cx);
    assert!(cx.debug_bounds("ql-neighbor-99").is_some());
    cx.executor().advance_clock(Duration::from_secs(2));
    settle(cx);
    assert!(cx.debug_bounds("ql-neighbors").is_some());

    let last = bounds(cx, "ql-neighbor-99").center();
    cx.simulate_click(last, Modifiers::none());
    settle(cx);
    let picked = view.update(cx, |view, cx| {
        view.preview
            .read(cx)
            .shown()
            .map(|p| p.entry.name.to_string())
    });
    assert_eq!(picked.as_deref(), Some("file_000099.txt"));

    let thumb = point(viewport.right() - px(4.), viewport.bottom() - px(10.));
    let outside = point(drawer.left() - px(20.), drawer.top() + px(45.));
    cx.simulate_mouse_move(thumb, None, Modifiers::none());
    cx.simulate_mouse_down(thumb, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(outside, Some(MouseButton::Left), Modifiers::none());
    settle(cx);
    assert!(cx.debug_bounds("ql-neighbor-99").is_none());
    cx.executor().advance_clock(Duration::from_secs(2));
    settle(cx);
    assert!(cx.debug_bounds("ql-neighbors").is_some());

    cx.simulate_mouse_up(outside, MouseButton::Left, Modifiers::none());
    settle(cx);
    cx.executor().advance_clock(Duration::from_secs(2));
    settle(cx);
    assert!(cx.debug_bounds("ql-neighbors").is_none());
    let edge = bounds(cx, "ql-neighbor-edge").center();
    cx.simulate_mouse_move(edge, None, Modifiers::none());
    settle(cx);
    assert!(cx.debug_bounds("ql-neighbors").is_some());
    cx.simulate_keystrokes("up");
    settle(cx);
    assert!(cx.debug_bounds("ql-neighbor-98").is_some());
}

#[gpui::test]
fn horizontal_tabs_share_the_window_caption(cx: &mut TestAppContext) {
    let (ws, _view, cx) = open_deep(cx, 1000.);
    let title = bounds(cx, "title-row");
    let strip = bounds(cx, "tab-strip");
    let search = bounds(cx, "path-bar");
    assert_eq!(title.top(), px(0.));
    assert_eq!(title.top(), strip.top());
    assert_eq!(title.left(), strip.left());
    let sidebar = bounds(cx, "sidebar-column");
    let row = bounds(cx, "address-row");
    let toggle = bounds(cx, "sidebar-toggle");
    assert_eq!(title.left(), px(0.));
    assert_eq!(row.left(), px(0.));
    assert_eq!(row.right(), title.right());
    assert_eq!(row.top(), title.bottom());
    assert_eq!(sidebar.top(), row.bottom());
    assert_eq!(toggle.center().y, search.center().y);
    assert!(toggle.right() <= bounds(cx, "pane-row").left());
    assert!(bounds(cx, "pane-row").left() < sidebar.right());
    assert_eq!(sidebar.bottom(), px(650.));
    assert!(cx.debug_bounds("sidebar-header").is_none());
    assert_eq!(title.size.height, theme::h_tab_bar());
    assert_eq!(title.size.height, strip.size.height);
    let tab = bounds(cx, "tab-0");
    assert_eq!(tab.left() - title.left(), tab.top() - title.top());
    assert_eq!(tab.top() - title.top(), search.top() - tab.bottom());
    let tab_center = tab.center().y;
    for id in [
        "strip-new-tab",
        "win-min-icon",
        "win-max-icon",
        "win-close-icon",
    ] {
        assert!(
            (bounds(cx, id).center().y - tab_center).abs() <= px(1.),
            "{id} follows the strip inset"
        );
    }
    for id in ["win-min", "win-max", "win-close"] {
        assert!(
            (bounds(cx, id).center().y - title.center().y).abs() <= px(1.),
            "{id} is centered"
        );
    }
    assert!(bounds(cx, "open-home").top() >= row.bottom());
    assert!(search.top() >= title.bottom());
    assert!(bounds(cx, "caption-lead").size.width >= px(40.));

    // More tabs than fit: the strip scrolls, and the active tab is scrolled into view.
    let paths: Vec<String> = (0..14).map(|i| format!(r"C:\tabs\tab{i}")).collect();
    for path in &paths {
        ws.update_in(cx, |ws, window, cx| {
            let at = ws.tab_views().count();
            ws.open_tab(PathBuf::from(path), at, true, window, cx);
        });
    }
    settle(cx);
    let strip = bounds(cx, "tab-strip-tabs");
    let last = ws.update(cx, |ws, _| ws.tab_views().count() - 1);
    let tab = cx
        .debug_bounds(Box::leak(format!("tab-{last}").into_boxed_str()))
        .expect("the active tab is drawn");
    assert!(
        tab.left() >= strip.left() - px(1.) && tab.right() <= strip.right() + px(1.),
        "the active (last) tab is in view: {tab:?} in {strip:?}"
    );
}

/// Rests the mouse at `at` long enough for gpui to show the tooltip there.
fn hover_for_tooltip(cx: &mut VisualTestContext, at: Point<Pixels>) {
    cx.simulate_mouse_move(at, None, Modifiers::none());
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(800));
    settle(cx);
}

/// What something was just dropped on says nothing until the pointer comes back to it.
#[gpui::test]
fn no_tooltip_where_something_was_dropped(cx: &mut TestAppContext) {
    let (_ws, _view, cx) = open_deep(cx, 1200.);
    let blank = bounds(cx, "path-blank");
    let at = point(blank.center().x, blank.top() + px(4.));
    let away = point(px(600.), px(500.));
    cx.update(|window, cx| {
        window.dispatch_event(
            gpui::PlatformInput::FileDrop(gpui::FileDropEvent::Entered {
                position: at,
                paths: gpui::ExternalPaths(vec![std::path::PathBuf::from("a.txt")].into()),
            }),
            cx,
        );
        window.dispatch_event(
            gpui::PlatformInput::FileDrop(gpui::FileDropEvent::Submit { position: at }),
            cx,
        );
    });
    settle(cx);
    hover_for_tooltip(cx, at + point(px(1.), px(0.)));
    assert!(cx.debug_bounds("tooltip-card").is_none(), "just dropped");
    cx.simulate_mouse_move(away, None, Modifiers::none());
    settle(cx);
    hover_for_tooltip(cx, at + point(px(10.), px(0.)));
    assert!(cx.debug_bounds("tooltip-card").is_some(), "back again");
}

/// #246: a tooltip at the mouse starts below the pointer's arrow, not at its tip, so the arrow
/// doesn't cover it; the sidebar button's sits under the button like Back and Forward beside it.
#[gpui::test]
fn tooltips_clear_the_pointer(cx: &mut TestAppContext) {
    let (_ws, _view, cx) = open_deep(cx, 1200.);
    // The path bar's blank part: a tooltip at the mouse.
    let blank = bounds(cx, "path-blank");
    let at = point(blank.center().x, blank.top() + px(4.));
    hover_for_tooltip(cx, at);
    let card = bounds(cx, "tooltip-card");
    assert!(
        card.top() >= at.y + px(18.),
        "below the arrow: mouse {:?}, tooltip {:?}",
        at.y,
        card.top()
    );
    cx.simulate_mouse_move(point(px(600.), px(500.)), None, Modifiers::none());
    settle(cx);

    // The sidebar button: under the button wherever the mouse is on it.
    let button = bounds(cx, "sidebar-toggle");
    for at in [
        point(button.center().x, button.top() + px(2.)),
        point(button.right() - px(2.), button.bottom() - px(2.)),
    ] {
        hover_for_tooltip(cx, at);
        let card = bounds(cx, "tooltip-card");
        assert!(
            near(card.top(), button.bottom() + theme::s_8(), 1.),
            "under the button: button {:?}, tooltip {:?}",
            button.bottom(),
            card.top()
        );
        cx.simulate_mouse_move(point(px(600.), px(500.)), None, Modifiers::none());
        settle(cx);
    }
}

#[gpui::test]
fn the_omnibox_placeholder_is_shared_across_scopes(cx: &mut TestAppContext) {
    use crate::explorer::scope::Scope;
    let (_ws, view, cx) = open_deep(cx, 1200.);
    cx.dispatch_action(FocusFilter);
    for scope in [Scope::Here, Scope::Subfolders, Scope::Computer, Scope::All] {
        view.update(cx, |v, cx| v.set_scope(scope, cx));
        settle(cx);
        assert_eq!(
            super::search::search_box_name(cx),
            t!("address.placeholder").into_owned()
        );
    }
}

#[gpui::test]
fn dragging_in_the_search_box_while_typing_selects_text(cx: &mut TestAppContext) {
    let (_ws, view, cx) = open_deep(cx, 1600.);
    cx.dispatch_action(FocusFilter);
    cx.simulate_input("quarterly budget");
    settle(cx);
    let input = view.update(cx, |v, _| v.path_input_for_test());
    // From past the text's end back over it.
    let search = bounds(cx, "path-bar");
    let from = point(search.left() + theme::scaled_px(132.), search.center().y);
    let to = point(search.left() + theme::scaled_px(36.), search.center().y);
    cx.set_drag_threshold(size(px(4.), px(4.)));
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    settle(cx);
    assert_eq!(cx.window_moves(), 0);
    assert!(searching(cx, &view));
    assert!(!input.read_with(cx, |i, _| i.selection().is_empty()));
}

/// The single right-edge preview stays visible as the active split pane changes its view.
#[gpui::test]
fn the_column_view_side_of_a_split_keeps_the_shared_preview(cx: &mut TestAppContext) {
    use crate::explorer::ViewMode;
    let (ws, left, cx) = open_deep(cx, 1700.);
    cx.update(|_, cx| {
        crate::settings::SettingsStore::global(cx)
            .update(cx, |s, cx| s.update(|st| st.preview_pane = true, cx));
    });
    let right = split(&ws, &left, cx);
    settle(cx);
    assert!(
        ws.update(cx, |ws, _| ws.shared_preview_for_test())
            .is_some(),
        "the details view gets the shared preview"
    );
    right.update(cx, |v, cx| v.pick_view_mode(ViewMode::Columns, cx));
    settle(cx);
    assert!(
        ws.update(cx, |ws, _| ws.shared_preview_for_test())
            .is_some()
    );
    assert!(cx.debug_bounds("shared-preview").is_some());
    assert!(cx.debug_bounds("preview-pane").is_none());

    right.update(cx, |v, cx| v.pick_view_mode(ViewMode::Details, cx));
    settle(cx);
    assert!(
        ws.update(cx, |ws, _| ws.shared_preview_for_test())
            .is_some(),
        "the preview remains shared after returning to Details"
    );
}

#[gpui::test]
fn home_and_settings_keep_the_omnibox_aligned(cx: &mut TestAppContext) {
    let (_ws, _view, cx) = open_deep(cx, 1100.);
    open_home(cx, false);
    for direction in [
        crate::settings::TabLayout::Horizontal,
        crate::settings::TabLayout::Vertical,
    ] {
        set_tabs(cx, direction);
        settle(cx);
        let home_address = bounds(cx, "path-bar");
        let refresh = bounds(cx, "refresh");
        cx.dispatch_action(crate::workspace::OpenSettings);
        settle(cx);
        assert!(bounds(cx, "settings-dialog").contains(&bounds(cx, "settings-search").center()));
        assert_eq!(bounds(cx, "path-bar"), home_address);
        assert_eq!(bounds(cx, "refresh"), refresh);
        assert!(cx.debug_bounds("filter-box").is_none());
        cx.simulate_keystrokes("escape");
        settle(cx);
    }
}

#[gpui::test]
fn omnibox_favorite_tracks_the_shared_settings_and_hides_on_virtual_pages(cx: &mut TestAppContext) {
    let (_ws, _view, cx) = open_deep(cx, 1100.);
    assert!(cx.debug_bounds("address-favorite").is_some());
    let click = bounds(cx, "address-favorite").center();
    cx.simulate_click(click, Modifiers::none());
    settle(cx);
    assert!(cx.debug_bounds("address-favorite-pinned").is_some());
    assert!(cx.update(|_, cx| {
        crate::settings::SettingsStore::global(cx)
            .read(cx)
            .settings
            .is_pinned(Path::new(DEEP), &[])
    }));
    cx.update(|_, cx| {
        crate::settings::SettingsStore::global(cx).update(cx, |store, cx| {
            store.update(|settings| settings.unpin(Path::new(DEEP), &[]), cx);
        });
    });
    settle(cx);
    assert!(cx.debug_bounds("address-favorite").is_some());
    cx.simulate_keystrokes("ctrl-l");
    settle(cx);
    assert!(cx.debug_bounds("address-favorite").is_none());
    cx.simulate_keystrokes("escape");
    cx.dispatch_action(crate::workspace::OpenSettings);
    settle(cx);
    assert!(cx.debug_bounds("settings-dialog").is_some());
    assert!(cx.debug_bounds("address-favorite").is_some());
    assert!(cx.debug_bounds("address-favorite-pinned").is_none());
    cx.simulate_keystrokes("escape");
    open_home(cx, false);
    settle(cx);
    assert!(cx.debug_bounds("address-favorite").is_none());
}

#[gpui::test]
fn bookmark_popover_renames_assigns_group_and_removes(cx: &mut TestAppContext) {
    let (_ws, _view, cx) = open_deep(cx, 1100.);
    let star = bounds(cx, "address-favorite").center();
    cx.simulate_click(star, Modifiers::none());
    settle(cx);
    assert!(
        cx.debug_bounds("bookmark-popover").is_some(),
        "clicking the star opens the Chrome-style bookmark popover"
    );
    // Type a custom name into the focused name field.
    cx.simulate_input("My Deep");
    settle(cx);
    // Open the group selector and create a new group.
    let select = bounds(cx, "bookmark-group-select").center();
    cx.simulate_click(select, Modifiers::none());
    settle(cx);
    let new_group = bounds(cx, "bookmark-new-group-trigger").center();
    cx.simulate_click(new_group, Modifiers::none());
    settle(cx);
    cx.simulate_input("Work");
    settle(cx);
    // Save via Done.
    let done = bounds(cx, "bookmark-done").center();
    cx.simulate_click(done, Modifiers::none());
    settle(cx);
    assert!(cx.debug_bounds("bookmark-popover").is_none());
    cx.update(|_, cx| {
        let settings = &crate::settings::SettingsStore::global(cx).read(cx).settings;
        assert!(settings.is_pinned(Path::new(DEEP), &[]));
        assert_eq!(settings.favorite_name(Path::new(DEEP)), Some("My Deep"));
        assert_eq!(settings.favorite_group_of(Path::new(DEEP)), Some("Work"));
    });
    // Re-open the popover from the filled star and remove the bookmark.
    let pinned_star = bounds(cx, "address-favorite-pinned").center();
    cx.simulate_click(pinned_star, Modifiers::none());
    settle(cx);
    assert!(cx.debug_bounds("bookmark-popover").is_some());
    let remove = bounds(cx, "bookmark-remove").center();
    cx.simulate_click(remove, Modifiers::none());
    settle(cx);
    assert!(cx.debug_bounds("bookmark-popover").is_none());
    assert!(cx.debug_bounds("address-favorite").is_some());
    assert!(cx.update(|_, cx| {
        !crate::settings::SettingsStore::global(cx)
            .read(cx)
            .settings
            .is_pinned(Path::new(DEEP), &[])
    }));
}

#[gpui::test]
fn disabled_caption_buttons_inherit_the_vertical_drag_area(cx: &mut TestAppContext) {
    use gpui::WindowControlArea::{Client, Drag};
    let (_ws, _view, cx) = open_deep(cx, 1250.);
    place_actions_at_address(cx);
    let control = |cx: &mut VisualTestContext, selector| {
        let at = bounds(cx, selector).center();
        cx.update(|window, _| window.window_control_at_for_test(at))
    };
    set_tabs(cx, crate::settings::TabLayout::Vertical);
    settle(cx);
    assert_eq!(control(cx, "sel-copy"), Some(Drag));
    assert_eq!(control(cx, "refresh"), Some(Client));
    cx.dispatch_action(crate::workspace::OpenSettings);
    settle(cx);
    assert!(cx.debug_bounds("settings-dialog").is_some());
    assert_eq!(control(cx, "refresh"), Some(Client));
    set_tabs(cx, crate::settings::TabLayout::Horizontal);
    settle(cx);
    assert_ne!(control(cx, "refresh"), Some(Drag));
}

#[gpui::test]
fn native_caption_fallback_respects_top_bar_controls(cx: &mut TestAppContext) {
    use gpui::WindowControlArea::{Client, Drag, Max};
    let (_ws, _view, cx) = open_deep(cx, 1100.);
    let check = |cx: &mut VisualTestContext, selector, expected| {
        let at = bounds(cx, selector).center();
        assert_eq!(
            cx.update(|window, _| window.window_control_at_for_test(at)),
            expected,
            "{selector}"
        );
    };
    for direction in [
        crate::settings::TabLayout::Horizontal,
        crate::settings::TabLayout::Vertical,
    ] {
        set_tabs(cx, direction);
        settle(cx);
        let vertical = direction == crate::settings::TabLayout::Vertical;
        check(cx, "caption-lead", Some(Drag));
        check(cx, "win-max", Some(Max));
        check(cx, "sidebar-toggle", vertical.then_some(Client));
        if vertical {
            check(cx, "path-bar", Some(Client));
            check(cx, "toggle-preview", Some(Client));
            check(cx, "toggle-split", Some(Client));
        } else {
            check(cx, "tab-0", Some(Client));
            let at = bounds(cx, "path-bar").center();
            let area = cx.update(|window, _| window.window_control_at_for_test(at));
            assert!(matches!(area, Some(Client) | None));
        }
        let path = bounds(cx, "path-bar");
        let at = point(path.center().x, path.top() - px(1.));
        assert_eq!(
            cx.update(|window, _| window.window_control_at_for_test(at)),
            vertical.then_some(Drag)
        );
    }
}

#[gpui::test]
fn new_tabs_apply_the_configured_default_icon_size(cx: &mut TestAppContext) {
    let (ws, _, cx) = open_deep(cx, 1100.);
    cx.update(|_, cx| {
        crate::settings::SettingsStore::global(cx).update(cx, |store, cx| {
            store.update(
                |s| {
                    s.default_view = crate::explorer::ViewMode::Icons;
                    s.default_icon_size = crate::explorer::IconSize::EXTRA_LARGE;
                },
                cx,
            );
        });
    });
    ws.update_in(cx, |ws, window, cx| {
        ws.open_tab(PathBuf::from(OTHER), 1, true, window, cx);
    });
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(OTHER));
    view.update(cx, |view, _| {
        assert_eq!(view.view_mode, crate::explorer::ViewMode::Icons);
        assert_eq!(view.icons.size, crate::explorer::IconSize::EXTRA_LARGE);
    });
}

#[gpui::test]
fn layout_editor_clicks_hide_and_restore_without_a_drop_target(cx: &mut TestAppContext) {
    let (_, _, cx) = open_deep(cx, 1100.);
    let click = |cx: &mut VisualTestContext, id| {
        let target = bounds(cx, id).center();
        press(cx, target);
        settle(cx);
    };
    let controls = [
        ("sort-options", "layout-toolbar-item-0"),
        ("toggle-preview", "layout-toolbar-item-1"),
        ("refresh", "layout-navigation-item-1"),
        ("new-folder", "layout-action-item-0"),
        ("this-pc-header", "layout-sidebar-item-1"),
    ];
    let address = bounds(cx, "path-bar");
    let normal = controls.map(|(id, _)| bounds(cx, id).size);
    cx.dispatch_action(crate::workspace::edit_layout::EditLayout);
    settle(cx);
    assert_eq!(
        bounds(cx, "path-bar"),
        address,
        "the actual address bar keeps its position and its width"
    );
    for ((id, edit), size) in controls.into_iter().zip(normal) {
        assert_eq!(
            bounds(cx, id).size,
            size,
            "original face {id} must retain its size"
        );
        assert_eq!(bounds(cx, edit).size, size, "hit target must fit {id}");
    }
    assert!(cx.debug_bounds("tab-strip").is_some());
    let section_y = bounds(cx, "layout-sidebar-item-1").center().y;
    click(cx, "layout-sidebar-item-1");
    assert!(bounds(cx, "layout-sidebar-item-1").center().y > section_y);
    click(cx, "layout-sidebar-item-1");
    assert_eq!(bounds(cx, "layout-sidebar-item-1").center().y, section_y);
    click(cx, "layout-tabs-side");
    assert!(cx.debug_bounds("fusion-tab-list").is_some());
    assert!(cx.debug_bounds("tab-strip").is_none());
    assert_eq!(
        settings(cx).tab_layout,
        crate::settings::TabLayout::Horizontal
    );
    click(cx, "layout-tabs-top");
    assert!(cx.debug_bounds("tab-strip").is_some());
    let toolbar_y = bounds(cx, "layout-toolbar-item-1").center().y;
    click(cx, "layout-toolbar-item-1");
    assert!(
        bounds(cx, "layout-toolbar-item-1").center().y > toolbar_y,
        "hidden button moved to the restore row"
    );
    assert!(
        settings(cx).toolbar_hidden.is_empty(),
        "the change is still a draft"
    );
    click(cx, "layout-apply");
    assert!(cx.debug_bounds("toggle-preview").is_none());

    cx.dispatch_action(crate::workspace::edit_layout::EditLayout);
    settle(cx);
    click(cx, "layout-toolbar-item-1");
    click(cx, "layout-close");
    assert!(cx.debug_bounds("toggle-preview").is_none());

    cx.dispatch_action(crate::workspace::edit_layout::EditLayout);
    settle(cx);
    click(cx, "layout-toolbar-item-1");
    click(cx, "layout-apply");
    assert!(cx.debug_bounds("toggle-preview").is_some());

    cx.dispatch_action(crate::workspace::edit_layout::EditLayout);
    settle(cx);
    let from = bounds(cx, "layout-toolbar-item-0").center();
    let to = bounds(cx, "layout-toolbar-item-2").center();
    cx.set_drag_threshold(size(px(4.), px(4.)));
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(
        from + point(px(8.), px(0.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    settle(cx);
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    settle(cx);
    assert!(
        bounds(cx, "toggle-preview").center().x < bounds(cx, "sort-options").center().x,
        "the neighbouring button has already moved before release"
    );
    assert!(cx.debug_bounds("tooltip-card").is_none());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    settle(cx);
    click(cx, "layout-apply");
    assert_eq!(
        &settings(cx).toolbar_order[..3],
        &[ToolbarItem::Preview, ToolbarItem::Split, ToolbarItem::Sort]
    );
    assert!(settings(cx).toolbar_hidden.is_empty(), "drag only reorders");
}

#[gpui::test]
fn layout_editor_slides_neighbours_and_rolls_back_an_outside_drop(cx: &mut TestAppContext) {
    let (_, _, cx) = open_deep(cx, 1100.);
    cx.dispatch_action(crate::workspace::edit_layout::EditLayout);
    settle(cx);
    crate::motion::force_for_test(true);
    let from = bounds(cx, "sort-options").center();
    let to = bounds(cx, "layout-toolbar-item-2").center();
    let preview_x = |cx: &mut VisualTestContext| bounds(cx, "toggle-preview").center().x;
    let before = preview_x(cx);
    cx.set_drag_threshold(size(px(4.), px(4.)));
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(
        from + point(px(8.), px(0.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    settle(cx);
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    settle(cx);
    let icon = bounds(cx, "layout-drag-icon");
    assert_eq!(icon.size, size(theme::icon(), theme::icon()));
    assert_eq!(preview_x(cx), before);
    cx.executor().advance_clock(Duration::from_millis(90));
    settle(cx);
    let middle = preview_x(cx);
    cx.executor().advance_clock(Duration::from_millis(100));
    settle(cx);
    let end = preview_x(cx);
    assert!(end < middle && middle < before);
    let outside = bounds(cx, "path-bar").center();
    cx.simulate_mouse_move(outside, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(outside, MouseButton::Left, Modifiers::none());
    settle(cx);
    cx.executor().advance_clock(Duration::from_millis(190));
    settle(cx);
    assert_eq!(preview_x(cx), before);
    crate::motion::force_for_test(false);
}

#[gpui::test]
fn layout_editor_eases_the_address_bar_when_hiding_and_restoring(cx: &mut TestAppContext) {
    let (_, _, cx) = open_deep(cx, 1100.);
    cx.dispatch_action(crate::workspace::edit_layout::EditLayout);
    settle(cx);
    crate::motion::force_for_test(true);
    let width = |cx: &mut VisualTestContext| bounds(cx, "path-bar").size.width;
    let before = width(cx);
    let hide = bounds(cx, "layout-navigation-item-1").center();
    press(cx, hide);
    settle(cx);
    assert_eq!(width(cx), before);
    cx.executor().advance_clock(Duration::from_millis(90));
    settle(cx);
    let middle = width(cx);
    cx.executor().advance_clock(Duration::from_millis(100));
    settle(cx);
    let end = width(cx);
    assert!(
        end > before && middle < end && middle > before + (end - before) / 2.,
        "the address bar decelerates: {before:?}, {middle:?}, {end:?}"
    );
    let restore = bounds(cx, "layout-navigation-item-1").center();
    press(cx, restore);
    settle(cx);
    assert_eq!(width(cx), end);
    cx.executor().advance_clock(Duration::from_millis(190));
    settle(cx);
    assert_eq!(width(cx), before);
    crate::motion::force_for_test(false);
}

#[gpui::test]
fn layout_editor_explains_visible_and_hidden_controls(cx: &mut TestAppContext) {
    let (_, _, cx) = open_deep(cx, 1100.);
    screen::connect(cx);
    cx.dispatch_action(crate::workspace::edit_layout::EditLayout);
    settle(cx);
    let preview = t!("ctx.preview");
    let describes_preview = |cx: &mut VisualTestContext, description: &str| {
        screen::Screen::read(cx)
            .with_role("Button")
            .any(|button| button.label() == preview && button.description() == description)
    };
    assert!(describes_preview(cx, &t!("settings.layout_hide_reorder")));
    let at = bounds(cx, "layout-toolbar-item-1").center();
    hover_for_tooltip(cx, at);
    assert!(cx.debug_bounds("tooltip-card").is_some());
    press(cx, at);
    settle(cx);
    assert!(describes_preview(cx, &t!("settings.layout_restore_hidden")));
    let at = bounds(cx, "layout-toolbar-item-1").center();
    press(cx, at);
    settle(cx);
    assert!(describes_preview(cx, &t!("settings.layout_hide_reorder")));
}

#[gpui::test]
fn layout_editor_keeps_folded_actions_in_the_overflow(cx: &mut TestAppContext) {
    let (ws, left, cx) = open_deep(cx, 800.);
    split(&ws, &left, cx);
    let delete = "layout-action-item-1-5";
    let more = bounds(cx, "status-actions-more").size;
    cx.dispatch_action(crate::workspace::edit_layout::EditLayout);
    settle(cx);
    assert_eq!(bounds(cx, "status-actions-more").size, more);
    assert!(cx.debug_bounds(delete).is_none());
    let at = bounds(cx, "status-actions-more").center();
    press(cx, at);
    settle(cx);
    assert!(cx.debug_bounds(delete).is_some());
    press(cx, at);
    settle(cx);
    assert!(cx.debug_bounds(delete).is_none());
    press(cx, at);
    settle(cx);
    let action = bounds(cx, delete);
    assert_eq!(action.size, more);
    press(cx, action.center());
    settle(cx);
    assert!(settings(cx).toolbar_hidden.is_empty());
    let apply = bounds(cx, "layout-apply").center();
    press(cx, apply);
    settle(cx);
    assert!(
        settings(cx)
            .toolbar_hidden
            .contains(&crate::workspace::edit_layout::ToolbarItem::Delete)
    );
}

#[gpui::test]
fn layout_editor_returns_to_settings_after_previewing_actual_folder(cx: &mut TestAppContext) {
    use crate::settings::TabLayout;
    let (ws, folder, cx) = open_deep(cx, 1100.);
    cx.dispatch_action(crate::workspace::OpenSettings);
    settle(cx);
    assert!(cx.debug_bounds("settings-dialog").is_some());
    assert_eq!(
        ws.update(cx, |ws, _| ws.active_view().entity_id()),
        folder.entity_id()
    );
    for save in [false, true] {
        cx.dispatch_action(crate::workspace::edit_layout::EditLayout);
        settle(cx);
        assert!(cx.debug_bounds("settings-dialog").is_none());
        assert_eq!(
            ws.update(cx, |ws, _| ws.active_view().entity_id()),
            folder.entity_id()
        );
        let side = bounds(cx, "layout-tabs-side").center();
        press(cx, side);
        settle(cx);
        assert!(cx.debug_bounds("fusion-tab-list").is_some());
        assert!(cx.debug_bounds("editing-pane-row").is_some());
        if save {
            let apply = bounds(cx, "layout-apply").center();
            press(cx, apply);
        } else {
            cx.simulate_keystrokes("escape");
        }
        settle(cx);
        assert_eq!(
            ws.update(cx, |ws, _| ws.active_view().entity_id()),
            folder.entity_id()
        );
        assert!(cx.debug_bounds("settings-dialog").is_some());
        assert_eq!(
            settings(cx).tab_layout,
            if save {
                TabLayout::Vertical
            } else {
                TabLayout::Horizontal
            }
        );
    }
}

#[gpui::test]
fn layout_editor_shows_vertical_tabs_on_a_narrow_window(cx: &mut TestAppContext) {
    let (_, _, cx) = open_deep(cx, 580.);
    cx.dispatch_action(crate::workspace::edit_layout::EditLayout);
    settle(cx);
    let side = bounds(cx, "layout-tabs-side").center();
    press(cx, side);
    settle(cx);
    assert!(cx.debug_bounds("narrow-sidebar").is_some());
    assert!(bounds(cx, "fusion-tab-list").size.height > px(0.));
    cx.simulate_keystrokes("escape");
    settle(cx);
    assert!(cx.debug_bounds("narrow-sidebar").is_none());
    assert!(cx.debug_bounds("tab-strip").is_some());
}

#[gpui::test]
fn vertical_caption_opens_completed_file_operation_history(cx: &mut TestAppContext) {
    use crate::{op_center::OpCenter, shell::OpOutcome};
    use gpui::WindowControlArea::{Client, Drag};

    let (_ws, view, cx) = open_deep(cx, 1100.);
    set_tabs(cx, crate::settings::TabLayout::Vertical);
    settle(cx);
    assert!(cx.debug_bounds("op-center").is_none());
    let blank = bounds(cx, "caption-lead").center();
    assert_eq!(
        cx.update(|window, _| window.window_control_at_for_test(blank)),
        Some(Drag)
    );

    cx.update(|window, cx| {
        let (job, _) = OpCenter::begin(cx, "op.copy", None);
        OpCenter::finish::<String>(cx, job, "op.copy", &Ok(OpOutcome::Done));
        window.refresh();
    });
    settle(cx);
    cx.dispatch_action(crate::workspace::edit_layout::EditLayout);
    settle(cx);
    assert!(cx.debug_bounds("op-center").is_none());
    assert!(cx.debug_bounds("layout-toolbar-item-3").is_none());
    cx.simulate_keystrokes("escape");
    settle(cx);
    let button = bounds(cx, "op-center").center();
    assert_eq!(
        cx.update(|window, _| window.window_control_at_for_test(button)),
        Some(Client)
    );
    press(cx, button);
    settle(cx);
    assert!(view.update(cx, |view, _| view.ops_list.is_open()));
}

#[gpui::test]
fn vertical_caption_preview_and_split_buttons_toggle(cx: &mut TestAppContext) {
    let (ws, _, cx) = open_deep(cx, 1100.);
    set_tabs(cx, crate::settings::TabLayout::Vertical);
    let preview = settings(cx).preview_pane;
    let at = bounds(cx, "toggle-preview").center();
    press(cx, at);
    settle(cx);
    assert_ne!(settings(cx).preview_pane, preview);

    let at = bounds(cx, "toggle-split").center();
    press(cx, at);
    settle(cx);
    assert_eq!(ws.update(cx, |ws, _| ws.pane_views().len()), 2);

    let at = bounds(cx, "toggle-split-off").center();
    press(cx, at);
    settle(cx);
    assert_eq!(ws.update(cx, |ws, _| ws.pane_views().len()), 1);
}

#[gpui::test]
fn split_focus_slides_in_both_tab_layouts(cx: &mut TestAppContext) {
    use crate::settings::TabLayout;
    let (ws, left, cx) = open_deep(cx, 1600.);
    let right = split(&ws, &left, cx);
    for layout in [TabLayout::Horizontal, TabLayout::Vertical] {
        set_tabs(cx, layout);
        let path = right
            .read_with(cx, |e, _| e.path_bar_bounds_for_test())
            .center();
        press(cx, path);
        settle(cx);
        let start = bounds(cx, "split-tab-highlight").center().x;
        crate::motion::force_for_test(true);
        cx.update(|_, cx| cx.set_reduce_motion(false));
        let path = left
            .read_with(cx, |e, _| e.path_bar_bounds_for_test())
            .center();
        press(cx, path);
        cx.executor().advance_clock(Duration::from_millis(60));
        settle(cx);
        let mid = bounds(cx, "split-tab-highlight").center().x;
        cx.executor().advance_clock(Duration::from_millis(160));
        settle(cx);
        let end = bounds(cx, "split-tab-highlight").center().x;
        assert!(end < mid && mid < start, "{end:?} {mid:?} {start:?}");
        crate::motion::force_for_test(false);
    }
}

#[gpui::test]
fn collapsed_split_capsule_shrinks_with_the_closing_pane(cx: &mut TestAppContext) {
    let (ws, left, cx) = open_deep(cx, 1200.);
    set_tabs(cx, crate::settings::TabLayout::Vertical);
    cx.simulate_keystrokes("ctrl-b");
    settle(cx);
    let single = bounds(cx, "rail-tab-0").size.height;
    let right = split(&ws, &left, cx);
    let full = bounds(cx, "rail-tab-0").size.height;
    crate::motion::force_for_test(true);
    cx.update(|_, cx| cx.set_reduce_motion(false));
    right.update(cx, |_, cx| cx.emit(ExplorerEvent::ToggleSplit));
    settle(cx);
    assert_eq!(bounds(cx, "rail-tab-0").size.height, full);
    cx.executor().advance_clock(Duration::from_millis(60));
    settle(cx);
    let mid = bounds(cx, "rail-tab-0").size.height;
    assert!(single < mid && mid < full, "{single:?} {mid:?} {full:?}");
    assert_eq!(bounds(cx, "rail-symbol-0-1").size.width, theme::icon());
    cx.executor().advance_clock(Duration::from_millis(160));
    settle(cx);
    assert_eq!(bounds(cx, "rail-tab-0").size.height, single);
    assert!(cx.debug_bounds("rail-tab-0-pane-1").is_none());
    crate::motion::force_for_test(false);
}

#[gpui::test]
fn collapsed_split_capsule_indicates_but_does_not_switch_panes(cx: &mut TestAppContext) {
    let (ws, left, cx) = open_deep(cx, 1200.);
    set_tabs(cx, crate::settings::TabLayout::Vertical);
    cx.simulate_keystrokes("ctrl-b");
    settle(cx);
    let symbol = bounds(cx, "rail-symbol-0-0").size;
    let badge = bounds(cx, "rail-badge-0-0").size;
    let right = split(&ws, &left, cx);
    assert_eq!(bounds(cx, "rail-symbol-0-0").size, symbol);
    assert_eq!(bounds(cx, "rail-symbol-0-1").size, symbol);
    assert_eq!(bounds(cx, "rail-badge-0-0").size, badge);
    assert_eq!(bounds(cx, "rail-badge-0-1").size, badge);
    let capsule = bounds(cx, "rail-tab-0");
    let first = bounds(cx, "rail-tab-0-pane-0");
    let second = bounds(cx, "rail-tab-0-pane-1");
    assert!(capsule.size.height > capsule.size.width);
    assert!(first.top() >= capsule.top() && second.bottom() <= capsule.bottom());
    assert_eq!(first.bottom(), second.top());
    assert!(bounds(cx, "rail-badge-0-0").bottom() <= first.bottom());
    assert!(bounds(cx, "rail-badge-0-1").bottom() <= second.bottom());
    assert_eq!(first.center().x, second.center().x);
    assert!(second.contains(&bounds(cx, "rail-tab-0-selected-1").center()));
    press(cx, first.center());
    settle(cx);
    assert_eq!(ws.read_with(cx, |ws, _| ws.active_view().clone()), right);
    let path = left
        .read_with(cx, |e, _| e.path_bar_bounds_for_test())
        .center();
    press(cx, path);
    settle(cx);
    assert_eq!(ws.read_with(cx, |ws, _| ws.active_view().clone()), left);
    assert!(first.contains(&bounds(cx, "rail-tab-0-selected-0").center()));
    assert!(cx.debug_bounds("rail-tab-0-selected-1").is_none());
    press(cx, second.center());
    settle(cx);
    assert_eq!(ws.read_with(cx, |ws, _| ws.active_view().clone()), left);
    assert!(first.contains(&bounds(cx, "rail-tab-0-selected-0").center()));
    assert_eq!(capsule, bounds(cx, "rail-tab-0"));
}

#[gpui::test]
fn collapsed_vertical_tabs_animate_their_icon_slots(cx: &mut TestAppContext) {
    use std::time::Duration;

    let (ws, _, cx) = open_deep(cx, 1100.);
    set_tabs(cx, crate::settings::TabLayout::Vertical);
    cx.simulate_keystrokes("ctrl-b");
    settle(cx);
    let initial = bounds(cx, "rail-new-tab").top();
    crate::motion::force_for_test(true);
    ws.update_in(cx, |ws, window, cx| {
        ws.open_tab(PathBuf::from(OTHER), 1, true, window, cx);
    });
    cx.executor().advance_clock(Duration::from_millis(60));
    settle(cx);
    let in_flight = bounds(cx, "rail-new-tab").top();
    cx.executor().advance_clock(Duration::from_millis(160));
    settle(cx);
    let expanded = bounds(cx, "rail-new-tab").top();
    assert!(initial < in_flight && in_flight < expanded);

    ws.update_in(cx, |ws, window, cx| ws.close_tab(1, window, cx));
    settle(cx);
    assert_eq!(ws.update(cx, |ws, _| ws.tab_views().count()), 1);
    assert!(cx.debug_bounds("rail-tab-exit").is_some());
    crate::motion::force_for_test(false);
    settle(cx);
    assert!(cx.debug_bounds("rail-tab-exit").is_none());
    assert_eq!(bounds(cx, "rail-new-tab").top(), initial);
}

fn open_vertical_locations(cx: &mut TestAppContext) -> (Entity<Workspace>, &mut VisualTestContext) {
    let (ws, _, cx) = open_deep(cx, 1000.);
    set_tabs(cx, crate::settings::TabLayout::Vertical);
    // Keep the tree folded so these tests exercise explicit hover expansion.
    ws.update_in(cx, |ws, window, cx| {
        for i in 1..=12 {
            ws.open_tab(
                PathBuf::from(format!(r"C:\tabs\tab{i}")),
                i,
                false,
                window,
                cx,
            );
        }
    });
    settle(cx);
    let fold = bounds(cx, "more-locations-fold");
    cx.simulate_mouse_move(fold.center(), None, Modifiers::none());
    cx.executor().advance_clock(Duration::from_millis(150));
    settle(cx);
    assert!(cx.debug_bounds("more-locations-fold").is_none());
    (ws, cx)
}

#[gpui::test]
fn vertical_more_locations_rechecks_the_menu_before_closing(cx: &mut TestAppContext) {
    use std::time::Duration;

    let (ws, cx) = open_vertical_locations(cx);
    let outside = bounds(cx, "paper").center();
    cx.simulate_mouse_move(outside, None, Modifiers::none());
    settle(cx);
    ws.update_in(cx, |ws, window, cx| {
        ws.open_window_menu(outside, window, cx);
    });
    settle(cx);
    cx.executor().advance_clock(Duration::from_millis(300));
    settle(cx);
    assert!(ws.update(cx, |ws, _| ws.menu_checks().is_some()));
    assert!(cx.debug_bounds("more-locations-fold").is_none());
    cx.simulate_keystrokes("escape");
    settle(cx);
    cx.simulate_mouse_move(outside + point(px(2.), px(2.)), None, Modifiers::none());
    settle(cx);
    cx.executor().advance_clock(Duration::from_millis(300));
    settle(cx);
    assert!(cx.debug_bounds("more-locations-fold").is_some());
}

#[gpui::test]
fn vertical_more_locations_can_exit_while_the_workspace_handles_the_pointer(
    cx: &mut TestAppContext,
) {
    use std::time::Duration;

    let (_ws, cx) = open_vertical_locations(cx);
    // The window exit listener runs inside Workspace::update, including just after a drop.
    cx.simulate_event(gpui::MouseExitEvent {
        position: point(px(-1.), px(-1.)),
        ..Default::default()
    });
    let outside = bounds(cx, "paper").center();
    cx.simulate_mouse_move(outside, None, Modifiers::none());
    settle(cx);
    cx.executor().advance_clock(Duration::from_millis(300));
    settle(cx);
    assert!(cx.debug_bounds("more-locations-fold").is_some());
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "verifies hover expansion, push-up layout, ease-out curve, and scroll expansion"
)]
fn vertical_more_locations_auto_opens_on_hover_and_closes_on_leave(cx: &mut TestAppContext) {
    use std::time::Duration;

    let (ws, _, cx) = open_deep(cx, 1000.);
    set_tabs(cx, crate::settings::TabLayout::Vertical);
    for i in 0..10 {
        ws.update_in(cx, |ws, window, cx| {
            let at = ws.tab_views().count();
            ws.open_tab(
                PathBuf::from(format!(r"C:\tabs\tab{i}")),
                at,
                i == 9,
                window,
                cx,
            );
        });
    }
    screen::connect(cx);
    settle(cx);

    assert!(cx.debug_bounds("more-locations-drawer").is_none());
    assert!(cx.debug_bounds("open-home").is_some());
    assert!(cx.debug_bounds("more-locations-fold").is_some());
    let expanded_attr = |cx: &mut VisualTestContext| {
        let screen = screen::Screen::read(cx);
        let region = screen
            .nodes()
            .find(|node| node.made_as("more-locations"))
            .expect("the More locations section");
        assert_eq!(region.json()["aria"]["role"].as_str(), Some("Region"));
        region.json()["aria"]["expanded"].as_bool()
    };
    assert_eq!(expanded_attr(cx), Some(false));

    // Hovering the visible upper area (Home) does NOT expand or move Home or capsules.
    let peek = bounds(cx, "more-locations");
    let home_before = bounds(cx, "open-home");
    let capsules_before = bounds(cx, "fused-capsules");
    let workspaces_before = bounds(cx, "open-workspaces");
    let tab0_before = bounds(cx, "tab-0").top();
    cx.simulate_mouse_move(home_before.center(), None, gpui::Modifiers::none());
    cx.executor().advance_clock(Duration::from_millis(200));
    settle(cx);
    assert_eq!(expanded_attr(cx), Some(false));
    assert_eq!(bounds(cx, "open-home"), home_before);
    assert_eq!(bounds(cx, "fused-capsules"), capsules_before);

    // Hovering the bottom folded zone expands in-flow, pushes capsules/Workspaces up,
    // and keeps covered tabs stationary instead of scrolling tab-0 upward.
    let fold = bounds(cx, "more-locations-fold");
    cx.simulate_mouse_move(fold.center(), None, gpui::Modifiers::none());
    cx.executor().advance_clock(Duration::from_millis(150));
    settle(cx);
    assert_eq!(expanded_attr(cx), Some(true));
    assert!(cx.debug_bounds("more-locations-fold").is_none());
    let expanded = bounds(cx, "more-locations");
    assert!(
        expanded.size.height > peek.size.height,
        "expanded area ({expanded:?}) is taller than folded area ({peek:?})"
    );
    assert_eq!(
        bounds(cx, "tab-0").top(),
        tab0_before,
        "covering lower tabs must not shove tab-0 upward"
    );
    let capsules_after = bounds(cx, "fused-capsules");
    let workspaces_after = bounds(cx, "open-workspaces");
    assert!(
        capsules_after.top() < capsules_before.top(),
        "capsules pushed up: {capsules_after:?} vs {capsules_before:?}"
    );
    assert!(
        workspaces_after.top() < workspaces_before.top(),
        "workspaces pushed up: {workspaces_after:?} vs {workspaces_before:?}"
    );

    // Moving inside the expanded area keeps it open past the close delay.
    cx.simulate_mouse_move(expanded.center(), None, gpui::Modifiers::none());
    cx.executor().advance_clock(Duration::from_millis(300));
    settle(cx);
    assert_eq!(expanded_attr(cx), Some(true));
    assert_eq!(
        bounds(cx, "more-locations").size.height,
        expanded.size.height
    );

    // Moving away onto the file list folds it back down and restores capsules.
    let outside = bounds(cx, "paper").center();
    cx.simulate_mouse_move(outside, None, gpui::Modifiers::none());
    settle(cx);
    cx.executor().advance_clock(Duration::from_millis(300));
    settle(cx);
    assert_eq!(expanded_attr(cx), Some(false));
    assert_eq!(bounds(cx, "more-locations").size.height, peek.size.height);
    assert_eq!(bounds(cx, "fused-capsules"), capsules_before);
    assert!(cx.debug_bounds("more-locations-fold").is_some());
    assert!(cx.debug_bounds("open-home").is_some());

    // Non-linear ease-out curve during expansion (ease_out_soft at 25% ≈ 57.8%).
    crate::motion::force_for_test(true);
    cx.update(|_, cx| cx.set_reduce_motion(false));
    let fold = bounds(cx, "more-locations-fold");
    cx.simulate_mouse_move(fold.center(), None, gpui::Modifiers::none());
    cx.executor().advance_clock(Duration::from_millis(125));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(70));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let mid_h = bounds(cx, "more-locations").size.height;
    cx.executor().advance_clock(Duration::from_millis(260));
    settle(cx);
    let full_h = bounds(cx, "more-locations").size.height;
    let delta = full_h - peek.size.height;
    assert!(
        mid_h > peek.size.height + delta * 0.40 && mid_h < peek.size.height + delta * 0.85,
        "expected non-linear ease-out mid height: peek={:?}, mid={mid_h:?}, full={full_h:?}",
        peek.size.height
    );
    // After a short grace period, closing covers most of the distance early.
    cx.simulate_mouse_move(outside, None, gpui::Modifiers::none());
    settle(cx);
    let advance = |cx: &mut VisualTestContext, ms| {
        cx.executor().advance_clock(Duration::from_millis(ms));
        settle(cx);
        bounds(cx, "more-locations").size.height
    };
    assert_eq!(advance(cx, 80), full_h);
    let quarter = advance(cx, 40);
    let halfway = advance(cx, 40);
    let late = advance(cx, 40);
    assert!((quarter - (peek.size.height + delta * 0.75_f32.powi(3))).abs() <= px(1.));
    assert!((halfway - (peek.size.height + delta / 8.)).abs() <= px(1.));
    assert!((late - (peek.size.height + delta / 64.)).abs() <= px(1.));
    assert_eq!(advance(cx, 40), peek.size.height);
    crate::motion::force_for_test(false);
    assert_eq!(expanded_attr(cx), Some(false));
    cx.simulate_event(gpui::ScrollEvent {
        position: peek.center(),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-40.))),
        ..gpui::ScrollEvent::default()
    });
    settle(cx);
    assert_eq!(expanded_attr(cx), Some(true));
    assert!(bounds(cx, "more-locations").size.height > peek.size.height);
    cx.simulate_event(gpui::ScrollEvent {
        position: fold.center(),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(40.))),
        ..gpui::ScrollEvent::default()
    });
    settle(cx);
    assert_eq!(expanded_attr(cx), Some(false));
    assert_eq!(bounds(cx, "more-locations"), peek);
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "verifies more-locations stays closed across collapse, peek, retreat, and re-collapse"
)]
fn vertical_more_locations_stays_closed_during_collapse_and_collapsed_peek(
    cx: &mut TestAppContext,
) {
    use std::time::Duration;

    let (ws, _, cx) = open_deep(cx, 1000.);
    set_tabs(cx, crate::settings::TabLayout::Vertical);
    for i in 0..8 {
        ws.update_in(cx, |ws, window, cx| {
            let at = ws.tab_views().count();
            ws.open_tab(
                PathBuf::from(format!(r"C:\tabs\tab{i}")),
                at,
                i == 7,
                window,
                cx,
            );
        });
    }
    screen::connect(cx);
    crate::motion::force_for_test(true);
    settle(cx);

    let peek_h = bounds(cx, "more-locations").size.height;
    let fold_y = bounds(cx, "more-locations-fold").center().y;
    let expanded_attr = |cx: &mut VisualTestContext| {
        let screen = screen::Screen::read(cx);
        screen
            .nodes()
            .find(|node| node.made_as("more-locations"))
            .and_then(|node| node.json()["aria"]["expanded"].as_bool())
    };

    // 1. Open and close "More locations" in expanded sidebar, then collapse via Ctrl+B.
    // Reparenting into `sidebar-dock-content` must NOT replay any shrink animation or bounce.
    let fold = bounds(cx, "more-locations-fold");
    cx.simulate_mouse_move(fold.center(), None, gpui::Modifiers::none());
    cx.executor().advance_clock(Duration::from_millis(150));
    settle(cx);
    assert_eq!(expanded_attr(cx), Some(true));
    assert!(bounds(cx, "more-locations").size.height > peek_h + px(1.));

    let outside = bounds(cx, "paper").center();
    cx.simulate_mouse_move(outside, None, gpui::Modifiers::none());
    settle(cx);
    cx.executor().advance_clock(Duration::from_millis(300));
    settle(cx);
    cx.executor().advance_clock(Duration::from_millis(260));
    settle(cx);
    assert_eq!(expanded_attr(cx), Some(false));

    cx.simulate_keystrokes("ctrl-b");
    for step_ms in [50, 60] {
        cx.executor().advance_clock(Duration::from_millis(step_ms));
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        if let Some(b) = cx.debug_bounds("more-locations") {
            assert!(
                b.size.height <= peek_h + px(1.),
                "collapsing sidebar replayed/bounced more-locations height: {:?} vs peek {peek_h:?}",
                b.size.height
            );
        }
    }
    cx.executor().advance_clock(Duration::from_millis(160));
    settle(cx);
    assert!(cx.debug_bounds("sidebar-rail").is_some());

    // 2. Hovering bottom of collapsed `sidebar-rail` (same Y as `more-locations-fold`) opens
    // `sidebar-peek` directly under the cursor, which must NOT auto-open `more-locations`.
    let rail = bounds(cx, "sidebar-rail");
    let rail_bottom = point(rail.center().x, fold_y);
    cx.simulate_mouse_move(rail_bottom, None, gpui::Modifiers::none());
    cx.executor().advance_clock(Duration::from_millis(220));
    settle(cx);
    assert!(
        cx.debug_bounds("sidebar-peek").is_some(),
        "rail hover opens peek"
    );
    cx.executor().advance_clock(Duration::from_millis(240));
    settle(cx);
    cx.executor().advance_clock(Duration::from_millis(180));
    settle(cx);
    assert_eq!(expanded_attr(cx), Some(false));
    assert!(
        bounds(cx, "more-locations").size.height <= peek_h + px(1.),
        "stationary pointer after peek open must not auto-open more-locations"
    );

    // 3. Moving off `sidebar-peek` into `paper` closes peek and retreats without bouncing.
    cx.simulate_mouse_move(outside, None, gpui::Modifiers::none());
    settle(cx);
    cx.executor().advance_clock(Duration::from_millis(240));
    settle(cx);
    for step_ms in [50, 70] {
        cx.executor().advance_clock(Duration::from_millis(step_ms));
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        if let Some(b) = cx.debug_bounds("more-locations") {
            assert!(
                b.size.height <= peek_h + px(1.),
                "peek retreat bounced more-locations height: {:?} vs peek {peek_h:?}",
                b.size.height
            );
        }
    }
    cx.executor().advance_clock(Duration::from_millis(160));
    settle(cx);
    assert!(cx.debug_bounds("sidebar-leaving").is_none());

    // 4. Expand sidebar, open `more-locations`, then collapse while open: closes cleanly without bounce.
    cx.simulate_keystrokes("ctrl-b");
    cx.executor().advance_clock(Duration::from_millis(240));
    settle(cx);
    let fold = bounds(cx, "more-locations-fold");
    cx.simulate_mouse_move(fold.center(), None, gpui::Modifiers::none());
    cx.executor().advance_clock(Duration::from_millis(160));
    settle(cx);
    assert_eq!(expanded_attr(cx), Some(true));

    cx.simulate_keystrokes("ctrl-b");
    for step_ms in [50, 60] {
        cx.executor().advance_clock(Duration::from_millis(step_ms));
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        if let Some(b) = cx.debug_bounds("more-locations") {
            assert!(
                b.size.height <= peek_h + px(1.),
                "collapsing while open bounced more-locations: {:?} vs peek {peek_h:?}",
                b.size.height
            );
        }
    }
    cx.executor().advance_clock(Duration::from_millis(160));
    settle(cx);
    assert!(cx.debug_bounds("sidebar-rail").is_some());

    crate::motion::force_for_test(false);
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "verifies Windows icon retention on scroll alongside Home and This PC Windows icons"
)]
fn vertical_more_locations_scroll_keeps_windows_icons_and_home_this_pc_use_windows_icons(
    cx: &mut TestAppContext,
) {
    use crate::settings::{SettingsStore, TabLayout};
    use crate::shell::{KnownFolder, Place, PlaceKind};

    let fs = FakeFs::new();
    let desktop = PathBuf::from(r"C:\home\Desktop");
    let downloads = PathBuf::from(r"C:\home\Downloads");
    let extra_folders = [
        ("Downloads", downloads.as_path(), KnownFolder::Downloads),
        (
            "Documents",
            Path::new(r"C:\home\Documents"),
            KnownFolder::Documents,
        ),
        (
            "Pictures",
            Path::new(r"C:\home\Pictures"),
            KnownFolder::Pictures,
        ),
        ("Music", Path::new(r"C:\home\Music"), KnownFolder::Music),
        ("Videos", Path::new(r"C:\home\Videos"), KnownFolder::Videos),
    ];
    fs.insert_many(DEEP, 3);
    fs.insert_many(desktop.clone(), 1);
    for (_, path, _) in extra_folders {
        fs.insert_many(path.to_path_buf(), 1);
    }
    fs.insert_many(r"C:\", 1);
    fs.insert_many(r"D:\", 1);
    fs.insert_many(r"E:\", 1);

    let shell = Arc::new(FakeShell::default());
    shell.enable_stock_icons();
    {
        let mut places = shell.extra_places.lock();
        for (label, path, kf) in extra_folders {
            places.push(Place {
                label: label.into(),
                path: path.to_path_buf(),
                kind: PlaceKind::Folder(kf),
            });
        }
        for drive in [r"C:\", r"D:\", r"E:\"] {
            places.push(Place {
                label: drive.into(),
                path: PathBuf::from(drive),
                kind: PlaceKind::Drive {
                    remote: false,
                    locked: false,
                    space: Some((50 * 1024 * 1024, 100 * 1024 * 1024)),
                },
            });
        }
    }

    let (ws, cx) = setup_workspace_with(cx, fs, Arc::clone(&shell), DEEP);
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(DEEP));
    let pinned: Vec<PathBuf> = std::iter::once(desktop.clone())
        .chain(extra_folders.iter().map(|(_, p, _)| p.to_path_buf()))
        .collect();
    cx.update(|_, cx| {
        SettingsStore::global(cx).update(cx, |s, cx| {
            s.update(
                |st| {
                    st.tab_layout = TabLayout::Vertical;
                    st.pinned = pinned;
                },
                cx,
            );
        });
    });
    cx.simulate_resize(size(px(1000.), px(460.)));
    settle(cx);

    let sidebar = ws.read_with(cx, |ws, _| ws.sidebar().clone());
    let resting = bounds(cx, "more-locations").size.height;
    let fold = bounds(cx, "more-locations-fold");
    cx.simulate_mouse_move(fold.center(), None, Modifiers::none());
    cx.executor().advance_clock(Duration::from_millis(160));
    settle(cx);

    // Wait for background icon loader threads (`system-icon`) to deliver all Windows icons.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        settle(cx);
        let ready = sidebar.read_with(cx, |s, _| {
            s.has_rendered_home_win_icon()
                && s.has_rendered_this_pc_win_icon()
                && s.has_rendered_recycle_win_icon()
                && s.has_rendered_place_win_icon(&desktop)
                && s.has_rendered_place_win_icon(&downloads)
        });
        if ready || Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    assert!(
        sidebar.read_with(cx, |s, _| s.has_rendered_home_win_icon()),
        "Home row should render native Windows icon"
    );
    assert!(
        sidebar.read_with(cx, |s, _| s.has_rendered_this_pc_win_icon()),
        "This PC heading should render native Windows icon"
    );
    assert!(
        sidebar.read_with(cx, |s, _| s.has_rendered_place_win_icon(&desktop)),
        "Desktop should render native Windows icon before scrolling"
    );
    assert!(
        sidebar.read_with(cx, |s, _| s.has_rendered_place_win_icon(&downloads)),
        "Downloads should render native Windows icon before scrolling"
    );

    // Scroll `places_scroll` past the rule + Favorites heading (`> 36 px`) so the buggy
    // index-0/1 check previously hid Desktop/Downloads' Windows icons.
    assert!(
        sidebar.read_with(cx, |s, _| s.places_overflow() > px(0.)),
        "expanded more-locations should overflow places_scroll for this window height"
    );
    sidebar.update(cx, |s, cx| s.scroll_places(px(48.), cx));
    settle(cx);
    assert!(sidebar.read_with(cx, |s, _| s.places_offset() < px(-20.)));

    assert!(
        sidebar.read_with(cx, |s, _| s.has_rendered_place_win_icon(&desktop)),
        "Desktop must keep its Windows icon after scrolling downward"
    );
    assert!(
        sidebar.read_with(cx, |s, _| s.has_rendered_place_win_icon(&downloads)),
        "Downloads must keep its Windows icon after scrolling downward"
    );
    assert!(
        sidebar.read_with(cx, |s, _| s.has_rendered_home_win_icon()),
        "Home row must keep its Windows icon"
    );
    assert!(
        sidebar.read_with(cx, |s, _| s.has_rendered_this_pc_win_icon()),
        "This PC heading must keep its Windows icon after scrolling"
    );
    assert!(
        sidebar.read_with(cx, |s, _| s.has_rendered_recycle_win_icon()),
        "Recycle Bin row must render its Windows icon"
    );
    assert!(
        crate::media::stock_file_icon(iris_core::filetype::FileKind::Folder, theme::icon())
            .is_some(),
        "stock folder icon should be pre-warmed"
    );
    assert!(
        crate::media::stock_recycle_bin_icon(theme::icon()).is_some(),
        "stock Recycle Bin icon should be pre-warmed"
    );

    // The scrolled tree and its frame should return together to their resting positions.
    crate::motion::force_for_test(true);
    cx.update(|_, cx| cx.set_reduce_motion(false));
    let full = bounds(cx, "more-locations").size.height;
    let scroll = sidebar.read_with(cx, |s, _| s.places_offset());
    // The fade wrapper must not change the heading's layout as it crosses the clip.
    let heading_position = |cx: &mut VisualTestContext| {
        let heading = bounds(cx, "pin-list-label");
        let frame = bounds(cx, "sidebar-places-frame");
        heading.top() - frame.top() - sidebar.read_with(cx, |s, _| s.places_offset())
    };
    let heading_y = heading_position(cx);
    let outside = bounds(cx, "paper").center();
    cx.simulate_mouse_move(outside, None, Modifiers::none());
    settle(cx);
    cx.executor().advance_clock(Duration::from_millis(80));
    settle(cx);
    assert_eq!(sidebar.read_with(cx, |s, _| s.places_offset()), scroll);
    cx.executor().advance_clock(Duration::from_millis(80));
    settle(cx);
    let mid = bounds(cx, "more-locations").size.height;
    assert!(
        (mid - (resting + (full - resting) / 8.)).abs() <= px(1.),
        "{resting:?} {mid:?} {full:?}"
    );
    assert!((sidebar.read_with(cx, |s, _| s.places_offset()) - scroll / 8.).abs() <= px(1.));
    assert!((heading_position(cx) - heading_y).abs() <= px(1.));
    cx.executor().advance_clock(Duration::from_millis(80));
    settle(cx);
    assert_eq!(bounds(cx, "more-locations").size.height, resting);
    assert_eq!(sidebar.read_with(cx, |s, _| s.places_offset()), px(0.));
    assert!((heading_position(cx) - heading_y).abs() <= px(1.));
    crate::motion::force_for_test(false);

    let wheel = |cx: &mut VisualTestContext, delta| {
        let position = bounds(cx, "sidebar-places-frame").center();
        cx.simulate_mouse_move(position, None, Modifiers::none());
        cx.simulate_event(gpui::ScrollEvent {
            position,
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(delta))),
            ..gpui::ScrollEvent::default()
        });
        settle(cx);
    };
    wheel(cx, -48.);
    assert_eq!(bounds(cx, "more-locations").size.height, full);
    assert_eq!(sidebar.read_with(cx, |s, _| s.places_offset()), px(0.));
    wheel(cx, -48.);
    assert!(sidebar.read_with(cx, |s, _| s.places_offset()) < px(0.));
    wheel(cx, 96.);
    assert_eq!(bounds(cx, "more-locations").size.height, full);
    assert_eq!(sidebar.read_with(cx, |s, _| s.places_offset()), px(0.));
    wheel(cx, 48.);
    assert_eq!(bounds(cx, "more-locations").size.height, resting);
}

#[gpui::test]
fn vertical_peek_scroll_down_keeps_first_tab_visible(cx: &mut TestAppContext) {
    use gpui::{ScrollDelta, ScrollEvent};

    let (ws, _, cx) = open_deep(cx, 1000.);
    set_tabs(cx, crate::settings::TabLayout::Vertical);
    for i in 0..2 {
        ws.update_in(cx, |ws, window, cx| {
            let at = ws.tab_views().count();
            ws.open_tab(
                PathBuf::from(format!(r"C:\tabs\fit{i}")),
                at,
                i == 1,
                window,
                cx,
            );
        });
    }
    cx.simulate_resize(size(px(1000.), px(720.)));
    settle(cx);

    cx.simulate_keystrokes("ctrl-b");
    cx.executor().advance_clock(Duration::from_millis(320));
    settle(cx);
    assert!(cx.debug_bounds("sidebar-rail").is_some());

    let rail = bounds(cx, "sidebar-rail");
    cx.simulate_mouse_move(
        point(rail.center().x, rail.top() + px(80.)),
        None,
        Modifiers::none(),
    );
    cx.executor().advance_clock(Duration::from_millis(240));
    settle(cx);
    cx.executor().advance_clock(Duration::from_millis(240));
    settle(cx);
    assert!(cx.debug_bounds("sidebar-peek").is_some());
    assert!(cx.debug_bounds("vertical-tab-slot-0").is_some());

    let list = bounds(cx, "fusion-tab-list");
    cx.simulate_event(ScrollEvent {
        position: list.center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(-96.))),
        ..ScrollEvent::default()
    });
    settle(cx);
    assert!(
        cx.debug_bounds("vertical-tab-slot-0").is_some(),
        "first tab must remain visible after scrolling down when all tabs fit"
    );

    // Also verify scrolling a long tab list past its bounds in peek keeps valid rendering.
    for i in 0..14 {
        ws.update_in(cx, |ws, window, cx| {
            let at = ws.tab_views().count();
            ws.open_tab(
                PathBuf::from(format!(r"C:\tabs\many{i}")),
                at,
                false,
                window,
                cx,
            );
        });
    }
    settle(cx);
    let list = bounds(cx, "fusion-tab-list");
    for _ in 0..12 {
        cx.simulate_event(ScrollEvent {
            position: list.center(),
            delta: ScrollDelta::Pixels(point(px(0.), px(-120.))),
            ..ScrollEvent::default()
        });
    }
    settle(cx);
    assert!(
        cx.debug_bounds("tab-list-end").is_some(),
        "scrolling down past bottom of overflowing peek tab list should still render the end slot"
    );
    for _ in 0..16 {
        cx.simulate_event(ScrollEvent {
            position: list.center(),
            delta: ScrollDelta::Pixels(point(px(0.), px(120.))),
            ..ScrollEvent::default()
        });
    }
    settle(cx);
    assert!(
        cx.debug_bounds("vertical-tab-slot-0").is_some(),
        "scrolling back to top in peek must show the first tab"
    );
}

#[gpui::test]
fn vertical_more_locations_scroll_down_does_not_dim_downloads_or_show_false_shadow(
    cx: &mut TestAppContext,
) {
    use crate::settings::{SettingsStore, TabLayout};
    use crate::shell::{KnownFolder, Place, PlaceKind};
    use gpui::{ScrollDelta, ScrollEvent};

    let fs = FakeFs::new();
    let desktop = PathBuf::from(r"C:\home\Desktop");
    let downloads = PathBuf::from(r"C:\home\Downloads");
    let extra_folders = [
        ("Downloads", downloads.as_path(), KnownFolder::Downloads),
        (
            "Documents",
            Path::new(r"C:\home\Documents"),
            KnownFolder::Documents,
        ),
        (
            "Pictures",
            Path::new(r"C:\home\Pictures"),
            KnownFolder::Pictures,
        ),
        ("Music", Path::new(r"C:\home\Music"), KnownFolder::Music),
        ("Videos", Path::new(r"C:\home\Videos"), KnownFolder::Videos),
    ];
    fs.insert_many(DEEP, 3);
    fs.insert_many(desktop.clone(), 1);
    for (_, path, _) in extra_folders {
        fs.insert_many(path.to_path_buf(), 1);
    }

    let shell = Arc::new(FakeShell::default());
    {
        let mut places = shell.extra_places.lock();
        for (label, path, kf) in extra_folders {
            places.push(Place {
                label: label.into(),
                path: path.to_path_buf(),
                kind: PlaceKind::Folder(kf),
            });
        }
    }

    let (ws, cx) = setup_workspace_with(cx, fs, shell, DEEP);
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(DEEP));
    let pinned: Vec<PathBuf> = std::iter::once(desktop)
        .chain(extra_folders.iter().map(|(_, p, _)| p.to_path_buf()))
        .collect();
    cx.update(|_, cx| {
        SettingsStore::global(cx).update(cx, |s, cx| {
            s.update(
                |st| {
                    st.tab_layout = TabLayout::Vertical;
                    st.pinned = pinned;
                },
                cx,
            );
        });
    });
    cx.simulate_resize(size(px(1000.), px(780.)));
    settle(cx);

    assert!(cx.debug_bounds("more-locations-fold").is_none());
    assert_eq!(
        bounds(cx, "more-locations").bottom(),
        bounds(cx, "fusion-sidebar").bottom()
    );

    let sidebar = ws.read_with(cx, |ws, _| ws.sidebar().clone());
    assert!(
        sidebar.read_with(cx, |s, _| s.places_overflow() <= px(0.5)),
        "expanded more-locations should fit all places in a tall window"
    );

    let places_frame = bounds(cx, "sidebar-places-frame");
    cx.simulate_event(ScrollEvent {
        position: places_frame.center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(-96.))),
        ..ScrollEvent::default()
    });
    settle(cx);

    assert!(
        cx.debug_bounds("cut-row-dimmed").is_none(),
        "non-overflowing expanded more-locations must not dim Favorites rows such as Downloads on downward scroll"
    );
    assert!(
        cx.debug_bounds("sidebar-scroll-shadow").is_none(),
        "non-overflowing expanded more-locations must not draw a false scroll shadow"
    );
}

#[gpui::test]
fn vertical_split_caption_keeps_equal_address_widths_and_hides_left_op_center(
    cx: &mut TestAppContext,
) {
    use crate::{op_center::OpCenter, shell::OpOutcome};

    let (ws, left, cx) = open_deep(cx, 1600.);
    set_tabs(cx, crate::settings::TabLayout::Vertical);
    let right = split(&ws, &left, cx);
    settle(cx);

    let check_vertical = |cx: &mut VisualTestContext, has_op_center: bool| {
        let title = bounds(cx, "title-row");
        let left_bar = bounds(cx, "left-pane-toolbar");
        let right_bar = bounds(cx, "right-pane-toolbar");
        assert_eq!(title.left(), px(0.));
        assert!(left_bar.left() < bounds(cx, "sidebar-column").right());
        assert!(left_bar.left() >= bounds(cx, "sidebar-toggle").right());
        assert!(left_bar.right() <= right_bar.left());
        assert!(
            left_bar.top() >= title.top() && left_bar.bottom() <= title.bottom(),
            "left={left_bar:?}, title={title:?}"
        );
        assert!(
            right_bar.top() >= title.top() && right_bar.bottom() <= title.bottom(),
            "right={right_bar:?}, title={title:?}"
        );

        let left_path = left.read_with(cx, |e, _| e.path_bar_bounds_for_test());
        let right_path = right.read_with(cx, |e, _| e.path_bar_bounds_for_test());
        assert!(
            left_path.top() >= title.top() && left_path.bottom() <= title.bottom(),
            "left_path={left_path:?}, title={title:?}"
        );
        assert!(
            right_path.top() >= title.top() && right_path.bottom() <= title.bottom(),
            "right_path={right_path:?}, title={title:?}"
        );
        assert!(
            (left_path.size.width - right_path.size.width).abs() <= px(1.),
            "split address widths must match: left={:?}, right={:?}",
            left_path.size.width,
            right_path.size.width
        );

        if has_op_center {
            let op = bounds(cx, "op-center").center();
            assert!(
                right_bar.contains(&op),
                "op-center ({op:?}) should be inside right toolbar ({right_bar:?})"
            );
            assert!(
                !left_bar.contains(&op),
                "op-center ({op:?}) must not be inside left toolbar ({left_bar:?})"
            );
            screen::connect(cx);
            let op_count = screen::Screen::read(cx)
                .with_role("Button")
                .filter(|node| {
                    node.json()["element_id"]
                        .as_str()
                        .is_some_and(|id| id.contains("\"op-center\""))
                })
                .count();
            assert_eq!(
                op_count, 1,
                "expected exactly one op-center button in split view"
            );
        }
    };

    check_vertical(cx, false);

    // Add an operation history entry so op-center is rendered, then verify only the right pane shows it
    // and both address bars remain the same width.
    cx.update(|window, cx| {
        let (job, _) = OpCenter::begin(cx, "op.copy", None);
        OpCenter::finish::<String>(cx, job, "op.copy", &Ok(OpOutcome::Done));
        window.refresh();
    });
    settle(cx);
    check_vertical(cx, true);

    // Clicking the inactive left pane's toolbar inside title-row activates the left pane.
    assert_eq!(ws.read_with(cx, |ws, _| ws.active_pane()), 1);
    let left_path_center = left
        .read_with(cx, |e, _| e.path_bar_bounds_for_test())
        .center();
    press(cx, left_path_center);
    settle(cx);
    assert_eq!(ws.read_with(cx, |ws, _| ws.active_pane()), 0);
    cx.simulate_keystrokes("escape");
    settle(cx);

    // Horizontal split view must also hide op-center on the left split pane.
    set_tabs(cx, crate::settings::TabLayout::Horizontal);
    settle(cx);
    let right_bar = bounds(cx, "right-pane-toolbar");
    let left_bar = bounds(cx, "left-pane-toolbar");
    let op = bounds(cx, "op-center").center();
    assert!(right_bar.contains(&op));
    assert!(!left_bar.contains(&op));
    screen::connect(cx);
    let op_count = screen::Screen::read(cx)
        .with_role("Button")
        .filter(|node| {
            node.json()["element_id"]
                .as_str()
                .is_some_and(|id| id.contains("\"op-center\""))
        })
        .count();
    assert_eq!(op_count, 1);
}

#[gpui::test]
fn long_split_titles_resize_and_retain_the_text_inset(cx: &mut TestAppContext) {
    let long = format!(r"C:\{}", "LongDirectory".repeat(9));
    let fs = FakeFs::new();
    fs.insert_many(DEEP, 1);
    fs.insert_many(&long, 1);
    let (ws, cx) = setup_workspace_with(cx, fs, Arc::new(FakeShell::default()), DEEP);
    let left = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &left, "load", loaded(DEEP));
    set_tabs(cx, crate::settings::TabLayout::Horizontal);
    cx.simulate_resize(size(px(1400.), px(650.)));
    settle(cx);
    let width = |cx: &mut VisualTestContext| bounds(cx, "tab-0").size.width;
    let initial = width(cx);
    assert_eq!(initial, theme::scaled_px(200.));
    let x = bounds(cx, "tab-title-0").left();
    crate::motion::force_for_test(true);
    ws.update_in(cx, |ws, window, cx| {
        ws.split(0, PathBuf::from(&long), window, cx);
    });
    let right = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &right, "load long name", loaded(&long));
    settle(cx);
    let frame = |cx: &mut VisualTestContext, ms| {
        cx.executor().advance_clock(Duration::from_millis(ms));
        settle(cx);
    };
    frame(cx, 65);
    let mid = width(cx);
    assert!(
        mid > initial && mid < initial * 2.,
        "intermediate width {mid:?}"
    );
    frame(cx, 160);
    assert_eq!(width(cx), initial * 2.);
    assert!(
        bounds(cx, "horizontal-tab-0-pane-1").size.width
            > bounds(cx, "horizontal-tab-0-pane-0").size.width
    );
    assert!((bounds(cx, "tab-title-0-0").left() - x).abs() <= px(1.));
    ws.update(cx, |ws, cx| ws.toggle_pin(0, cx));
    settle(cx);
    frame(cx, 225);
    assert_eq!(width(cx), theme::scaled_px(264.));
    ws.update(cx, |ws, cx| ws.toggle_pin(0, cx));
    settle(cx);
    frame(cx, 225);
    assert_eq!(width(cx), initial * 2.);
    left.update(cx, |_, cx| cx.emit(ExplorerEvent::Activated));
    settle(cx);
    let at = bounds(cx, "toggle-split-off").center();
    press(cx, at);
    frame(cx, 65);
    assert!(width(cx) > initial && width(cx) < initial * 2.);
    assert!((bounds(cx, "tab-title-0-0").left() - x).abs() <= px(1.));
    frame(cx, 160);
    assert_eq!(width(cx), initial);
    assert_eq!(bounds(cx, "tab-title-0").left(), x);
    crate::motion::force_for_test(false);
}

#[gpui::test]
fn split_exit_animates_in_both_horizontal_and_vertical_layouts(cx: &mut TestAppContext) {
    use std::time::Duration;

    let (ws, left, cx) = open_deep(cx, 1600.);

    // Horizontal tabs: the shared toggle must preserve the selected left pane.
    set_tabs(cx, crate::settings::TabLayout::Horizontal);
    let _right = split(&ws, &left, cx);
    left.update(cx, |_, cx| cx.emit(ExplorerEvent::Activated));
    settle(cx);
    crate::motion::force_for_test(true);
    let toggle = bounds(cx, "toggle-split-off").center();
    press(cx, toggle);
    settle(cx);

    cx.executor().advance_clock(Duration::from_millis(65));
    settle(cx);
    let exit_pane = bounds(cx, "split-pane-exit");
    assert!(
        exit_pane.left() > px(800.)
            && exit_pane.size.width > px(0.)
            && exit_pane.size.width < px(700.),
        "horizontal split-pane-exit should animate mid-flight: {exit_pane:?}"
    );
    let tab_w = bounds(cx, "tab-0").size.width;
    let half_w = bounds(cx, "horizontal-tab-0-pane-0").size.width;
    assert!(
        half_w > px(0.) && half_w < tab_w,
        "horizontal split tab title should ease toward full width: half={half_w:?}, tab={tab_w:?}"
    );

    cx.executor().advance_clock(Duration::from_millis(160));
    settle(cx);
    assert!(cx.debug_bounds("split-pane-exit").is_none());
    assert_eq!(ws.update(cx, |ws, _| ws.active_view().clone()), left);
    crate::motion::force_for_test(false);

    // Vertical tabs: the right toolbar retracts the left pane and its caption.
    set_tabs(cx, crate::settings::TabLayout::Vertical);
    let right = split(&ws, &left, cx);
    let split_path_w = right.read_with(cx, |e, _| e.path_bar_bounds_for_test().size.width);
    crate::motion::force_for_test(true);
    let toggle = bounds(cx, "toggle-split-off").center();
    press(cx, toggle);
    settle(cx);

    cx.executor().advance_clock(Duration::from_millis(65));
    settle(cx);
    let exit_pane = bounds(cx, "split-pane-exit");
    let exit_caption = bounds(cx, "split-caption-exit");
    assert!(
        exit_pane.right() < px(800.) && exit_pane.size.width > px(0.),
        "vertical split-pane-exit should animate mid-flight: {exit_pane:?}"
    );
    assert!(
        exit_caption.right() < px(800.) && exit_caption.size.width > px(0.),
        "vertical split-caption-exit should animate mid-flight: {exit_caption:?}"
    );

    cx.executor().advance_clock(Duration::from_millis(160));
    settle(cx);
    assert!(cx.debug_bounds("split-pane-exit").is_none());
    assert!(cx.debug_bounds("split-caption-exit").is_none());
    assert_eq!(ws.update(cx, |ws, _| ws.active_view().clone()), right);
    let final_path_w = right.read_with(cx, |e, _| e.path_bar_bounds_for_test().size.width);
    assert!(
        final_path_w > split_path_w,
        "surviving address bar should expand after split exit: {split_path_w:?} -> {final_path_w:?}"
    );
    crate::motion::force_for_test(false);
}

#[gpui::test]
fn collapsed_rail_recycle_bin_uses_windows_icon(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_many(DEEP, 3);
    let shell = Arc::new(FakeShell::default());
    shell.enable_stock_icons();
    let (ws, cx) = setup_workspace_with(cx, fs, shell, DEEP);
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(DEEP));
    cx.simulate_resize(size(px(1100.), px(650.)));
    settle(cx);

    cx.simulate_keystrokes("ctrl-b");
    settle(cx);
    let sidebar = ws.read_with(cx, |ws, _| ws.sidebar().clone());
    sidebar.read_with(cx, |s, _| s.reset_rendered_recycle_win_icon());

    let rail_selector: &'static str =
        Box::leak(format!("rail {}", t!("recycle.title")).into_boxed_str());
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        sidebar.update(cx, |_, cx| cx.notify());
        settle(cx);
        if cx.debug_bounds(rail_selector).is_some()
            && sidebar.read_with(cx, |s, _| s.has_rendered_recycle_win_icon())
        {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "collapsed rail Recycle Bin button must render the Windows Recycle Bin icon"
        );
        std::thread::sleep(Duration::from_millis(15));
    }
}

/// A pointer that jumps off a button and out of the window takes the button's tooltip with it, and
/// none comes up for a button it had left before its tooltip was due. Nothing in the window was
/// moved over on the way out, so only the window's "the pointer is gone" tells.
#[gpui::test]
fn a_tooltip_goes_when_the_pointer_leaves_the_window(cx: &mut TestAppContext) {
    let (_ws, _view, cx) = open_deep(cx, 1200.);
    let button = bounds(cx, "sidebar-toggle").center();
    let leave = |cx: &mut VisualTestContext| {
        cx.simulate_event(gpui::MouseExitEvent {
            position: button,
            ..Default::default()
        });
        settle(cx);
    };
    hover_for_tooltip(cx, button);
    assert!(cx.debug_bounds("tooltip-card").is_some(), "over the button");
    leave(cx);
    assert!(cx.debug_bounds("tooltip-card").is_none(), "gone with it");

    cx.simulate_mouse_move(button, None, Modifiers::none());
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(100));
    leave(cx);
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(1500));
    settle(cx);
    assert!(cx.debug_bounds("tooltip-card").is_none(), "left too soon");

    hover_for_tooltip(cx, button);
    assert!(cx.debug_bounds("tooltip-card").is_some(), "back over it");
}

/// #3042: the row comes to rest however wide the pane is. At 125 % and 150 %, where widths have
/// fractions, a row that fits to the pixel went back and forth between two layouts for ever: at
/// 125 % in the reporter's window with a sidebar of 248 px and several items selected. The
/// sidebar goes through every width it can have on that screen.
#[gpui::test]
fn the_pane_row_comes_to_rest_at_every_width(cx: &mut TestAppContext) {
    /// More frames than any change takes.
    const FRAMES: usize = 12;
    let (_ws, view, cx) = open_deep(cx, 1600.);
    cx.simulate_keystrokes("ctrl-a");
    for scale in [1.25_f32, 1.5] {
        cx.simulate_scale_factor_change(scale);
        cx.simulate_resize(size(px(1395. / scale), px(650.)));
        settle(cx);
        let on_screen = |width: f32| (width * scale).ceil() as u16;
        for sidebar in on_screen(180.)..=on_screen(420.) {
            cx.update(|window, _| {
                crate::theme::set_sidebar_base(f32::from(sidebar) / scale);
                window.refresh();
            });
            cx.run_until_parked();
            let mut frames = 0;
            while cx.update(gpui::Window::simulate_next_frame) > 0 {
                cx.run_until_parked();
                frames += 1;
                assert!(
                    frames < FRAMES,
                    "at {scale} with a sidebar {sidebar} pixels wide it never rests: {}",
                    view.update(cx, |v, _| v.row_debug_for_test())
                );
            }
        }
    }
}

/// #2129: going up selects the folder left, which swaps the row's info for the selection's
/// buttons and takes room from the path bar. The levels of a long path fold for the room of that
/// very frame, not the frame before, so the first frame draws what the settled row does.
#[gpui::test]
#[cfg_attr(not(windows), ignore = "Windows drive letters")]
fn the_path_settles_in_the_frame_the_row_changes(cx: &mut TestAppContext) {
    let (_ws, view, cx) = open_deep(cx, 1600.);
    for width in (700..=1600_u16).rev().step_by(30) {
        cx.simulate_resize(size(px(f32::from(width)), px(650.)));
        settle(cx);
        view.update(cx, |v, cx| {
            v.selection.clear();
            cx.notify();
        });
        settle(cx);
        // The selection appears: one frame, as the platform draws it.
        view.update(cx, |v, cx| {
            if let Some(entry) = v.view().and_then(|entries| entries.first().cloned()) {
                v.selection.select_name(entry.name);
            }
            cx.notify();
        });
        cx.run_until_parked();
        let first = crumbs_drawn(cx);
        settle(cx);
        assert_eq!(
            crumbs_drawn(cx),
            first,
            "{width} px: the path drew what it settles on in the first frame"
        );
    }
}

/// The breadcrumbs as drawn now: where each level and the "…" are.
fn crumbs_drawn(cx: &mut VisualTestContext) -> Vec<(&'static str, Option<Bounds<Pixels>>)> {
    const PIECES: [&str; 7] = [
        "crumb-0",
        "crumb-1",
        "crumb-2",
        "crumb-3",
        "crumb-4",
        "crumb-5",
        "crumb-more",
    ];
    PIECES
        .into_iter()
        .map(|id| (id, cx.debug_bounds(id)))
        .collect()
}
