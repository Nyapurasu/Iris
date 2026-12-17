//! GPUI tests for the keyboard on the Home page (#322): Tab brings it there with a ring on a
//! card, the arrow keys move between the cards (and on into the next section at an edge), Enter
//! opens the card and Shift+F10 opens its menu, while Tab keeps walking the window's stops.

use std::sync::Arc;

use super::*;
use crate::home::RecentFile;
use crate::settings::SettingsStore;
use crate::shell::{Place, PlaceKind};

fn drive(letter: char) -> Place {
    Place {
        label: format!("Local Disk ({letter}:)"),
        path: PathBuf::from(format!(r"{letter}:\")),
        kind: PlaceKind::Drive {
            remote: false,
            locked: false,
            space: None,
        },
    }
}

fn refresh(cx: &mut VisualTestContext) {
    for _ in 0..3 {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }
}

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

fn key(cx: &mut VisualTestContext, keys: &str) {
    cx.simulate_keystrokes(keys);
    refresh(cx);
}

fn stop(_ws: &Entity<Workspace>, cx: &mut VisualTestContext) -> String {
    super::sidebar_keys::keyboard_stop(cx)
}

/// The card or recent file a screen reader reports as focused while Home has the keyboard: its
/// name, without the details after it (a drive's space, a file's folder).
fn cursor(_ws: &Entity<Workspace>, cx: &mut VisualTestContext) -> Option<String> {
    let screen = screen::Screen::read(cx);
    if !screen.focus_holder()?.made_as("home-scroll") {
        return None;
    }
    let label = screen.focused()?.label();
    Some(label.split(", ").next().unwrap_or(label).to_owned())
}

/// The recent files Home lists, by name.
fn recent_rows(cx: &mut VisualTestContext) -> Vec<String> {
    let screen = screen::Screen::read(cx);
    screen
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
}

fn bounds(cx: &mut VisualTestContext, selector: &str) -> gpui::Bounds<gpui::Pixels> {
    let id: &'static str = Box::leak(selector.to_owned().into_boxed_str());
    cx.debug_bounds(id)
        .unwrap_or_else(|| panic!("{selector} is drawn"))
}

/// The ring is drawn around the card whose text is drawn at `selector`.
fn ring_on(cx: &mut VisualTestContext, selector: &str) -> bool {
    let card = bounds(cx, selector);
    cx.debug_bounds("home-focus-ring")
        .is_some_and(|ring| ring.contains(&card.center()))
}

/// Home over `C:\work`: favorites `C:\music`, `C:\work` and `D:\games` (one row of cards), drives
/// `C:` and `D:`, and two recent files.
fn window(cx: &mut TestAppContext) -> (Entity<Workspace>, Arc<FakeShell>, &mut VisualTestContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\", vec![dir("music"), dir("work")]);
    fs.insert_dir(r"C:\music", Vec::new());
    fs.insert_dir(r"C:\work", vec![file("a.txt", 1), file("b.txt", 1)]);
    fs.insert_dir(r"D:\", vec![dir("games")]);
    fs.insert_dir(r"D:\games", Vec::new());
    let shell = Arc::new(FakeShell::default());
    shell.extra_places.lock().extend([drive('C'), drive('D')]);
    let now = SystemTime::now();
    *shell.recent.lock() = ["a.txt", "b.txt"]
        .iter()
        .map(|name| RecentFile {
            path: PathBuf::from(r"C:\work").join(name),
            used: now,
        })
        .collect();
    let (ws, cx) = setup_workspace_with(cx, fs, Arc::clone(&shell), r"C:\work");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", |v| {
        loaded(r"C:\work")(v) && v.places.len() > 2
    });
    cx.simulate_resize(gpui::size(gpui::px(1500.), gpui::px(900.)));
    cx.update(|_, cx| {
        SettingsStore::global(cx).update(cx, |s, cx| {
            s.update(
                |st| {
                    st.tab_layout = crate::settings::TabLayout::Horizontal;
                    st.favorites = Some(vec![
                        PathBuf::from(r"C:\music"),
                        PathBuf::from(r"C:\work"),
                        PathBuf::from(r"D:\games"),
                    ]);
                },
                cx,
            );
        });
    });
    screen::connect(cx);
    open_home(cx, false);
    settle(cx, "the Recent tab", |cx| {
        cx.debug_bounds("home-files-recent-tab").is_some()
    });
    refresh(cx);
    click_drawn(cx, "home-files-recent-tab");
    settle(cx, "the recent files", |cx| recent_rows(cx).len() == 2);
    (ws, shell, cx)
}

// The cards and recent files as a screen reader names them.
const MUSIC: &str = "music";
const WORK: &str = "work";
const GAMES: &str = "games";
const DRIVE_C: &str = "Local Disk (C:)";
const DRIVE_D: &str = "Local Disk (D:)";
const RECENT_A: &str = "a.txt";
const RECENT_B: &str = "b.txt";

/// Tab brings the keyboard to Home with a ring on the first card; the arrows walk the grid of
/// cards (Left and Right inside a section, Up and Down to the nearest card above or below, into
/// the next section at an edge) and the recent files as a column; Tab still goes to the sidebar
/// and back, to the card it was on.
#[gpui::test]
fn arrows_move_between_the_home_cards(cx: &mut TestAppContext) {
    let (ws, _shell, cx) = window(cx);
    assert_eq!(stop(&ws, cx), "list0", "the page has the keyboard");
    assert!(
        cx.debug_bounds("home-focus-ring").is_none(),
        "opened with the mouse: no ring yet"
    );

    // The keyboard is on the first section: Shift+Tab leaves the page.
    key(cx, "shift-tab");
    assert_eq!(stop(&ws, cx), "sidebar");
    assert!(cx.debug_bounds("home-focus-ring").is_none());
    key(cx, "shift-tab");
    assert_eq!(stop(&ws, cx), "list0", "back on the page");
    // Shift+Tab comes in at the last section.
    assert_eq!(cursor(&ws, cx).as_deref(), Some(RECENT_A));
    assert!(cx.debug_bounds("home-focus-ring").is_some(), "a ring");
    key(cx, "home");
    assert_eq!(cursor(&ws, cx).as_deref(), Some(DRIVE_C));
    assert!(ring_on(cx, "home-card Local Disk (C:)"));

    let walk = [
        ("right", DRIVE_D),
        ("right", RECENT_A),
        ("down", RECENT_B),
        ("down", RECENT_B),
        ("right", RECENT_B),
        ("up", RECENT_A),
        ("left", DRIVE_D),
        ("home", DRIVE_C),
        ("down", MUSIC),
        ("right", WORK),
        ("right", GAMES),
        ("up", DRIVE_D),
        ("end", RECENT_B),
    ];
    for (keys, to) in walk {
        key(cx, keys);
        assert_eq!(cursor(&ws, cx).as_deref(), Some(to), "{keys}");
        assert!(
            cx.debug_bounds("home-focus-ring").is_some(),
            "{keys}: the ring follows"
        );
    }

    // Tab and Shift+Tab still walk the window's stops; the page keeps its card.
    key(cx, "tab");
    assert_eq!(stop(&ws, cx), "sidebar");
    key(cx, "shift-tab");
    assert_eq!(stop(&ws, cx), "list0");
    assert_eq!(
        cursor(&ws, cx).as_deref(),
        Some(RECENT_A),
        "the last section"
    );
    key(cx, "left");
    assert_eq!(cursor(&ws, cx).as_deref(), Some(DRIVE_D));
    assert!(ring_on(cx, "home-card Local Disk (D:)"));
}

#[gpui::test]
fn home_file_filter_dropdown_fits_labels_and_aligns_below_button(cx: &mut TestAppContext) {
    let (ws, _, cx) = window(cx);
    // The mock screen is 1920 physical pixels at 2x. Leave room for a dropdown.
    cx.simulate_resize(gpui::size(gpui::px(880.), gpui::px(720.)));
    refresh(cx);
    let button = bounds(cx, "quick-filter");
    let control = cx.update(|w, _| crate::popup::rect_to_screen(w, button));
    click_drawn(cx, "quick-filter");
    cx.run_until_parked();
    let menu = ws.update(cx, |ws, _| ws.menu_rect()).unwrap();
    assert!(
        (menu.right - control.right).abs() <= 1,
        "{menu:?} vs {control:?}"
    );
    assert!(
        (0..=8).contains(&(menu.top - control.bottom)),
        "{menu:?} vs {control:?}"
    );
    assert!((90..180).contains(&menu.width()), "{menu:?}");
}

#[gpui::test]
fn home_file_filter_is_compact_and_shared_by_both_tabs(cx: &mut TestAppContext) {
    let (ws, _, cx) = window(cx);
    let button = bounds(cx, "quick-filter");
    let tab = bounds(cx, "home-files-recent-tab");
    assert!(button.left() > tab.right());
    assert!((button.center().y - tab.center().y).abs() <= gpui::px(1.));
    assert!(button.size.width < gpui::px(90.));
    assert_eq!(button.right(), bounds(cx, "home-files-column").right());
    let samples = ["a.DOCX", "b.xlsx", "c.pptx", "d.jpg", "e.mp4", "f.pdf"];
    cx.update(|_, cx| {
        SettingsStore::global(cx).update(cx, |s, cx| {
            s.update(
                |st| {
                    st.home_pinned_files = samples
                        .iter()
                        .map(|name| PathBuf::from(r"C:\work").join(name))
                        .collect();
                },
                cx,
            );
        });
    });
    click_drawn(cx, "home-files-favorites-tab");
    for (i, name) in samples.iter().enumerate() {
        click_drawn(cx, "quick-filter");
        let checks = ws.update(cx, |ws, _| ws.menu_checks().unwrap());
        assert_eq!(checks.len(), 7);
        assert!(checks[i]);
        key(cx, &format!("home {}enter", "down ".repeat(i + 1)));
        assert_eq!(recent_rows(cx), [*name]);
    }
    click_drawn(cx, "home-files-recent-tab");
    assert!(recent_rows(cx).is_empty());
    click_drawn(cx, "quick-filter");
    key(cx, "home enter");
    assert_eq!(recent_rows(cx), [RECENT_A, RECENT_B]);
    click_drawn(cx, "home-files-favorites-tab");
    assert_eq!(recent_rows(cx).len(), samples.len());
}

#[gpui::test]
fn home_places_drives_above_folders_and_shows_file_favorites_separately(cx: &mut TestAppContext) {
    let (_ws, _shell, cx) = window(cx);
    let drive = bounds(cx, "home-card Local Disk (C:)");
    let favorite = bounds(cx, "home-favorite music");
    let recent = bounds(cx, "home-files-column");
    assert!(drive.bottom() < favorite.top());
    assert!(recent.left() > drive.right());
    assert!(recent.top() < favorite.top());

    let pin = bounds(cx, "home-pin-file-1").center();
    cx.simulate_click(pin, gpui::Modifiers::none());
    settle(cx, "file added to Favorites", |cx| {
        !settings(cx).home_pinned_files.is_empty()
    });
    assert_eq!(recent_rows(cx), [RECENT_A, RECENT_B]);
    click_drawn(cx, "home-files-favorites-tab");
    assert_eq!(recent_rows(cx), [RECENT_B]);
    let saved = serde_json::to_vec(&settings(cx)).unwrap();
    let restored: crate::settings::Settings = serde_json::from_slice(&saved).unwrap();
    assert_eq!(
        restored.home_pinned_files,
        [PathBuf::from(r"C:\work\b.txt")]
    );
    let unpin = bounds(cx, "home-pin-file-0").center();
    cx.simulate_click(unpin, gpui::Modifiers::none());
    settle(cx, "file removed from Favorites", |cx| {
        recent_rows(cx).is_empty()
    });
    assert!(settings(cx).home_pinned_files.is_empty());
    click_drawn(cx, "home-files-recent-tab");
    assert_eq!(recent_rows(cx), [RECENT_A, RECENT_B]);

    cx.simulate_resize(gpui::size(gpui::px(640.), gpui::px(900.)));
    refresh(cx);
    assert!(bounds(cx, "home-files-column").top() > bounds(cx, "home-favorite music").bottom());
}

#[gpui::test]
fn home_favorites_default_and_round_trip_through_explorer(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\t", vec![file("added.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    let external = PathBuf::from(r"C:\t\external.txt");
    *shell.file_favorites.lock() = Some(vec![external]);
    let (ws, cx) = setup_workspace_with(cx, fs, Arc::clone(&shell), r"C:\t");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(r"C:\t"));
    screen::connect(cx);
    view.update_in(cx, |view, window, cx| {
        view.select_index(0, cx);
        view.open_context_menu(gpui::point(gpui::px(400.), gpui::px(240.)), window, cx);
    });
    assert!(
        menu_labels(&view, cx)
            .unwrap()
            .iter()
            .any(|row| row == "Add to Favorites")
    );
    run_command(&view, cx, MenuCommand::SetFileFavorite(true));
    let added = PathBuf::from(r"C:\t\added.txt");
    settle(cx, "Explorer receives the favorite", |_| {
        shell.file_favorite_writes.lock().as_slice() == [(added.clone(), true)]
    });

    open_home(cx, false);
    settle(cx, "both file Favorites", |cx| recent_rows(cx).len() == 2);
    assert_eq!(recent_rows(cx), ["added.txt", "external.txt"]);
    assert!(
        settings(cx).home_pinned_files.is_empty(),
        "Windows owns these Favorites"
    );

    click_drawn(cx, "home-pin-file-0");
    settle(cx, "Explorer removes the favorite", |cx| {
        recent_rows(cx) == ["external.txt"]
    });
    assert_eq!(
        shell.file_favorite_writes.lock().as_slice(),
        [(added.clone(), true), (added, false)]
    );

    *shell.file_favorites.lock() = Some(Vec::new());
    click_drawn(cx, "refresh");
    settle(cx, "an Explorer change is reflected", |cx| {
        recent_rows(cx).is_empty()
    });
}

#[gpui::test]
fn home_recent_excludes_selected_files_and_folder_contents(cx: &mut TestAppContext) {
    struct ResetExclusions;
    impl Drop for ResetExclusions {
        fn drop(&mut self) {
            crate::home::apply_recent_exclusions(&[]);
        }
    }
    let _reset = ResetExclusions;
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\t", vec![dir("private"), file("solo.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    *shell.recent.lock() = [
        r"C:\t\solo.txt",
        r"C:\t\private\hide.txt",
        r"C:\t\private\sub\deep.txt",
        r"C:\t\private-elsewhere\keep.txt",
    ]
    .into_iter()
    .map(|path| RecentFile {
        path: PathBuf::from(path),
        used: SystemTime::now(),
    })
    .collect();
    let (ws, cx) = setup_workspace_with(cx, fs, Arc::clone(&shell), r"C:\t");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(r"C:\t"));
    screen::connect(cx);
    settle(cx, "Windows Recent is enabled", |cx| {
        cx.update(|_, cx| {
            crate::home::RecentFiles::existing(cx).is_some_and(|recent| {
                recent.read(cx).visibility == Some(crate::shell::RecentFilesVisibility::Shown)
            })
        })
    });
    for (name, title) in [
        ("private", "Exclude this folder from Recent"),
        ("solo.txt", "Exclude from Recent"),
    ] {
        view.update_in(cx, |view, window, cx| {
            let ix = view
                .view()
                .unwrap()
                .iter()
                .position(|entry| entry.name.as_ref() == name)
                .unwrap();
            view.select_index(ix, cx);
            view.open_context_menu(gpui::point(gpui::px(400.), gpui::px(240.)), window, cx);
        });
        assert!(
            menu_labels(&view, cx)
                .unwrap()
                .iter()
                .any(|row| row == title)
        );
        run_command(&view, cx, MenuCommand::SetRecentExcluded(true));
    }
    assert_eq!(settings(cx).recent_exclusions.len(), 2);
    assert!(crate::home::recent_excluded(Path::new(
        r"C:\t\private\sub\deep.txt"
    )));
    open_home(cx, false);
    assert!(recent_rows(cx).is_empty(), "a new Home starts on Favorites");
    click_drawn(cx, "home-files-recent-tab");
    settle(cx, "only the eligible file remains", |cx| {
        recent_rows(cx) == ["keep.txt"]
    });
    cx.update(|_, cx| {
        crate::home::set_recent_exclusions(
            vec![(PathBuf::from(r"C:\t\solo.txt"), false)],
            false,
            cx,
        );
    });
    settle(cx, "the restored file is visible again", |cx| {
        let rows = recent_rows(cx);
        rows.len() == 2 && rows.iter().any(|name| name == "solo.txt")
    });
}

#[gpui::test]
fn home_file_tabs_slide_toward_the_selected_list(cx: &mut TestAppContext) {
    struct ResetMotion;
    impl Drop for ResetMotion {
        fn drop(&mut self) {
            crate::motion::force_for_test(false);
        }
    }

    let (_ws, _shell, cx) = window(cx);
    let rest = bounds(cx, "home-file-list").left();
    let _reset_motion = ResetMotion;
    crate::motion::force_for_test(true);

    click_drawn(cx, "home-files-favorites-tab");
    assert!(bounds(cx, "home-file-list").left() < rest);
    assert!(recent_rows(cx).is_empty());

    click_drawn(cx, "home-files-recent-tab");
    assert!(bounds(cx, "home-file-list").left() > rest);
    assert_eq!(recent_rows(cx), [RECENT_A, RECENT_B]);
    settle(cx, "the file list reaches its resting position", |cx| {
        bounds(cx, "home-file-list").left() == rest
    });
}

#[gpui::test]
fn home_background_toggles_sections_without_changing_sidebar(cx: &mut TestAppContext) {
    let (ws, _shell, cx) = window(cx);
    let toggle = |cx: &mut VisualTestContext, checks: [bool; 3], ix: usize| {
        let at = bounds(cx, "home-paper").origin + gpui::point(gpui::px(12.), gpui::px(20.));
        cx.simulate_mouse_down(at, gpui::MouseButton::Right, gpui::Modifiers::none());
        cx.simulate_mouse_up(at, gpui::MouseButton::Right, gpui::Modifiers::none());
        refresh(cx);
        assert_eq!(
            ws.update(cx, |ws, _| ws.menu_checks()),
            Some(checks.to_vec())
        );
        side_menus::pick_row(cx, ix);
        refresh(cx);
    };
    toggle(cx, [true, true, true], 0);
    assert!(cx.debug_bounds("home-favorite music").is_none());
    assert!(!settings(cx).is_hidden(crate::settings::SidebarSection::Favorites));
    toggle(cx, [false, true, true], 1);
    assert!(cx.debug_bounds("home-files-recent-tab").is_none());
    assert!(cx.debug_bounds("home-files-favorites-tab").is_some());
    toggle(cx, [false, false, true], 2);
    assert!(cx.debug_bounds("home-files-column").is_none());
    assert!(cx.debug_bounds("home-recent-divider").is_none());
    let saved = serde_json::to_vec(&settings(cx)).unwrap();
    let restored: crate::settings::Settings = serde_json::from_slice(&saved).unwrap();
    assert_eq!(restored.home_show_folders, Some(false));
    assert!(!restored.home_show_recent && !restored.home_show_files);
    toggle(cx, [false, false, false], 1);
    assert_eq!(recent_rows(cx), [RECENT_A, RECENT_B]);
    assert!(cx.debug_bounds("home-files-favorites-tab").is_none());
    toggle(cx, [false, true, false], 2);
    toggle(cx, [false, true, true], 0);
    assert!(cx.debug_bounds("home-favorite music").is_some());
    assert!(cx.debug_bounds("home-files-favorites-tab").is_some());
    let at = bounds(cx, "home-favorite music").center();
    cx.simulate_mouse_down(at, gpui::MouseButton::Right, gpui::Modifiers::none());
    cx.simulate_mouse_up(at, gpui::MouseButton::Right, gpui::Modifiers::none());
    refresh(cx);
    assert!(
        ws.update(cx, |ws, _| ws.menu_labels())
            .unwrap()
            .contains(&t!("sidebar.remove_favorite").into_owned())
    );
}

#[gpui::test]
fn home_recent_column_remembers_the_dragged_width(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton, point, px, size};

    let (_ws, _shell, cx) = window(cx);
    let initial = bounds(cx, "home-files-column").size.width;
    let preference = settings(cx).home_recent_width;
    let start = bounds(cx, "home-recent-divider").center();
    let end = point(start.x - px(65.), start.y);
    cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    refresh(cx);
    cx.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::none());
    refresh(cx);
    let resized = bounds(cx, "home-files-column").size.width;
    assert!(resized > initial + px(60.));
    assert_eq!(settings(cx).home_recent_width, preference);
    cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
    refresh(cx);
    let preference_after_drag = settings(cx).home_recent_width;
    assert!(preference_after_drag > preference);
    let saved = serde_json::to_vec(&settings(cx)).unwrap();
    let restored: crate::settings::Settings = serde_json::from_slice(&saved).unwrap();
    assert_eq!(restored.home_recent_width, preference_after_drag);

    cx.simulate_resize(size(px(640.), px(900.)));
    refresh(cx);
    assert!(cx.debug_bounds("home-recent-divider").is_none());
    assert_eq!(settings(cx).home_recent_width, preference_after_drag);
    cx.simulate_resize(size(px(1500.), px(900.)));
    refresh(cx);
    assert_eq!(bounds(cx, "home-files-column").size.width, resized);

    let at = bounds(cx, "home-recent-divider").center();
    cx.simulate_event(gpui::MouseDownEvent {
        button: MouseButton::Left,
        position: at,
        modifiers: Modifiers::none(),
        click_count: 2,
        first_mouse: false,
    });
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    refresh(cx);
    assert_eq!(settings(cx).home_recent_width, preference);
    assert_eq!(bounds(cx, "home-files-column").size.width, initial);
}

/// Enter opens the card under the ring, in double-click mode too (the click setting is about
/// the mouse): a recent file opens, a favorite opens its folder in the tab.
#[gpui::test]
fn enter_opens_the_home_card(cx: &mut TestAppContext) {
    let (ws, shell, cx) = window(cx);
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    cx.update(|_, cx| crate::prefs::apply(&crate::settings::Settings::default(), cx));
    key(cx, "end");
    assert_eq!(cursor(&ws, cx).as_deref(), Some(RECENT_B));
    key(cx, "enter");
    settle(cx, "the file opens", |_| {
        shell
            .opened
            .lock()
            .contains(&PathBuf::from(r"C:\work\b.txt"))
    });
    assert!(cursor(&ws, cx).is_some(), "Home stays");

    key(cx, "home down right");
    assert_eq!(cursor(&ws, cx).as_deref(), Some(WORK));
    key(cx, "left");
    key(cx, "enter");
    wait_until(cx, &view, "the folder", loaded(r"C:\music"));
    assert!(shown_page(cx).is_none(), "Home gave way to the folder");
}

/// With nothing picked and no ring showing (Home opened with the mouse), the first key only
/// brings the ring up on the first card; Enter doesn't open a card the user couldn't see picked.
#[gpui::test]
fn the_first_key_shows_the_ring(cx: &mut TestAppContext) {
    let (ws, _shell, cx) = window(cx);
    key(cx, "enter");
    assert!(
        shown_page(cx) == Some(t!("home.title").into_owned()),
        "Home is still open"
    );
    assert_eq!(cursor(&ws, cx).as_deref(), Some(DRIVE_C));
    assert!(ring_on(cx, "home-card Local Disk (C:)"));
    key(cx, "down");
    assert_eq!(cursor(&ws, cx).as_deref(), Some(MUSIC), "now it moves");
}

/// Shift+F10 (or the Menu key) opens the card's menu, the one its right click opens, and Esc
/// closes it back on the card.
#[gpui::test]
fn shift_f10_opens_the_home_cards_menu(cx: &mut TestAppContext) {
    let (ws, _shell, cx) = window(cx);
    let menu = |ws: &Entity<Workspace>, cx: &mut VisualTestContext| {
        ws.update(cx, |ws, _| ws.menu_labels())
    };
    key(cx, "home down right");
    assert_eq!(menu(&ws, cx), None);
    key(cx, "shift-f10");
    let labels = menu(&ws, cx).expect("the favorite's menu");
    assert!(!labels.is_empty());
    // The menu has the keys while it is open (#795); Esc gives them back to the card.
    key(cx, "escape");
    assert_eq!(menu(&ws, cx), None);
    assert_eq!(cursor(&ws, cx).as_deref(), Some(WORK), "on the same card");
}

/// Where the keyboard is: the page with its card, or the stop.
fn at(ws: &Entity<Workspace>, cx: &mut VisualTestContext) -> String {
    match stop(ws, cx).as_str() {
        "list0" => format!("page {}", cursor(ws, cx).unwrap_or_default()),
        other => other.to_owned(),
    }
}

/// Tab from the sidebar enters the page on the first section, drives, and walks on in the
/// order the sections are drawn: favorites, recent files, then out of the page. Shift+Tab from the
/// first section goes back to the sidebar. When the mouse moved after Tab came in, so the ring
/// isn't on screen, the next Tab shows the first card instead of walking past it (#322).
#[gpui::test]
fn tab_enters_the_home_page_on_drives(cx: &mut TestAppContext) {
    let (ws, _shell, cx) = window(cx);
    key(cx, "shift-tab");
    assert_eq!(stop(&ws, cx), "sidebar");

    let page = |card: &str| format!("page {card}");
    let mut went = Vec::new();
    for _ in 0..4 {
        key(cx, "tab");
        went.push(at(&ws, cx));
    }
    assert_eq!(
        went,
        [
            page(DRIVE_C),
            page(MUSIC),
            page(RECENT_A),
            "sidebar".to_owned()
        ]
    );

    // Shift+Tab from the first section leaves the page.
    key(cx, "tab");
    assert_eq!(at(&ws, cx), page(DRIVE_C));
    key(cx, "shift-tab");
    assert_eq!(stop(&ws, cx), "sidebar");

    // The mouse moves after Tab came in: the ring is gone, and Tab brings it back on the drives.
    key(cx, "tab");
    assert_eq!(at(&ws, cx), page(DRIVE_C));
    cx.simulate_mouse_move(
        gpui::point(gpui::px(900.), gpui::px(800.)),
        None,
        gpui::Modifiers::none(),
    );
    refresh(cx);
    assert!(cx.debug_bounds("home-focus-ring").is_none(), "no ring");
    key(cx, "tab");
    assert_eq!(at(&ws, cx), page(DRIVE_C), "the first card");
    assert!(ring_on(cx, "home-card Local Disk (C:)"));
    key(cx, "tab");
    assert_eq!(at(&ws, cx), page(MUSIC));
}

/// Tab walks the page's sections (drives, favorites, recent files), then leaves it for the
/// sidebar, and Shift+Tab walks them back: a round visits more than two stops, and the arrow keys
/// still move inside a section (#322).
#[gpui::test]
fn tab_walks_the_home_sections_then_leaves_the_page(cx: &mut TestAppContext) {
    let (ws, _shell, cx) = window(cx);
    // The ring is up on the first card.
    key(cx, "home");
    assert_eq!(at(&ws, cx), format!("page {DRIVE_C}"));
    let mut forward = Vec::new();
    for _ in 0..4 {
        key(cx, "tab");
        forward.push(at(&ws, cx));
    }
    let page = |card: &str| format!("page {card}");
    assert_eq!(
        forward,
        [
            page(MUSIC),
            page(RECENT_A),
            "sidebar".to_owned(),
            page(DRIVE_C)
        ]
    );
    // The arrow keys stay inside the section.
    key(cx, "right");
    assert_eq!(at(&ws, cx), page(DRIVE_D));

    let mut back = Vec::new();
    for _ in 0..5 {
        key(cx, "shift-tab");
        back.push(at(&ws, cx));
    }
    assert_eq!(
        back,
        [
            "sidebar".to_owned(),
            page(RECENT_A),
            page(MUSIC),
            page(DRIVE_C),
            "sidebar".to_owned()
        ]
    );
    let mut distinct: Vec<&String> = forward.iter().chain(&back).collect();
    distinct.sort();
    distinct.dedup();
    assert!(distinct.len() > 2, "{distinct:?}");
}
