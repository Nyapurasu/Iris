//! GPUI tests for the setup guide, including layout, search, migration and reopening it.

use std::time::{Duration, Instant};

use gpui::Modifiers;

use super::*;
use crate::build_info::Channel;
use crate::onboarding::Source;
use crate::settings::{Accent, Density, Settings, SettingsStore, TabLayout, ThemeMode};

const STEPS: usize = 7;
const LAYOUT: usize = 0;
const SEARCH: usize = 1;
const LAUNCHER: usize = 2;
const APPEARANCE: usize = 3;
const MIGRATION: usize = 4;
const WINDOWS: usize = 5;
const PINS: usize = 6;

fn start(cx: &mut TestAppContext) -> (Entity<Workspace>, &mut VisualTestContext) {
    start_with(cx, Arc::new(FakeShell::default()))
}

fn start_with(
    cx: &mut TestAppContext,
    shell: Arc<FakeShell>,
) -> (Entity<Workspace>, &mut VisualTestContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\o", vec![file("a.txt", 1)]);
    let (ws, cx) = setup_workspace_with(cx, fs, shell, r"C:\o");
    // Room for the whole card, so nothing in it scrolls.
    cx.simulate_resize(gpui::size(gpui::px(1400.), gpui::px(1000.)));
    cx.run_until_parked();
    (ws, cx)
}

fn first_run(cx: &mut VisualTestContext) {
    cx.update(|_, cx| {
        SettingsStore::global(cx).update(cx, |s, cx| {
            s.set_first_run_for_test(true);
            cx.notify();
        });
    });
    cx.run_until_parked();
}

fn change(cx: &mut VisualTestContext, f: impl FnOnce(&mut Settings)) {
    cx.update(|_, cx| SettingsStore::global(cx).update(cx, |s, cx| s.update(f, cx)));
    cx.run_until_parked();
}

fn click(cx: &mut VisualTestContext, id: &'static str) {
    let bounds = cx
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("{id} should be drawn"));
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
}

/// The settings without what the window itself records as it goes (its tabs, place and
/// recent folders), which no step of the guide sets.
fn chosen(cx: &mut VisualTestContext) -> Settings {
    let mut s = settings(cx);
    s.session = crate::settings::Session::default();
    s.session_windows.clear();
    s.window = None;
    s.recent.clear();
    s
}

/// The guide's step as a screen reader reads it on the guide; `None` while it is
/// closed.
pub(super) fn step(cx: &mut VisualTestContext) -> Option<usize> {
    screen::connect(cx);
    let screen = screen::Screen::read(cx);
    let welcome = t!("onboarding.welcome");
    let guide = screen.with_role("Dialog").find(|d| d.label() == welcome)?;
    let read = guide.description();
    let step =
        (0..STEPS).find(|&ix| read.starts_with(&*t!("onboarding.step", n = ix + 1, total = STEPS)));
    assert!(step.is_some(), "the guide reads its step: {read:?}");
    step
}

fn shown(cx: &mut VisualTestContext) -> bool {
    cx.debug_bounds("welcome").is_some()
}

fn advance_to(cx: &mut VisualTestContext, target: usize) {
    let at = step(cx).expect("the guide is open");
    assert!(target >= at);
    for _ in at..target {
        click(cx, "welcome-next");
    }
    assert_eq!(step(cx), Some(target));
}

/// The guide shows on a first run only, and not again once it was skipped.
#[gpui::test]
fn shows_on_a_first_run_until_skipped(cx: &mut TestAppContext) {
    let (_ws, cx) = start(cx);
    assert!(!shown(cx), "not a first run");
    first_run(cx);
    assert!(shown(cx));
    assert_eq!(step(cx), Some(LAYOUT));
    let before = chosen(cx);
    click(cx, "welcome-skip");
    assert!(!shown(cx));
    let after = chosen(cx);
    assert!(after.onboarding_done && after.start_menu_offered);
    let mut expected = before;
    expected.onboarding_done = true;
    expected.start_menu_offered = true;
    assert_eq!(after, expected, "skipping changes nothing else");
}

#[gpui::test]
fn the_guide_previews_both_tab_layouts_and_migration_keeps_the_choice(cx: &mut TestAppContext) {
    let (_ws, cx) = start(cx);
    first_run(cx);
    click(cx, "welcome-layout-0");
    assert_eq!(settings(cx).tab_layout, TabLayout::Horizontal);
    click(cx, "welcome-layout-1");
    assert_eq!(settings(cx).tab_layout, TabLayout::Vertical);
    advance_to(cx, MIGRATION);
    click(cx, "welcome-source-0");
    click(cx, "welcome-next");
    assert_eq!(settings(cx).tab_layout, TabLayout::Vertical);
}

#[gpui::test]
fn the_search_step_explains_the_address_bar_and_confirms_index_preparation(
    cx: &mut TestAppContext,
) {
    let (_ws, cx) = start(cx);
    first_run(cx);
    advance_to(cx, SEARCH);
    let screen = screen::Screen::read(cx);
    let guide = screen.with_role("Dialog").next().expect("the setup guide");
    assert!(guide.description().contains(&*t!("onboarding.search_desc")));
    assert!(settings(cx).global_search);
    assert!(cx.debug_bounds("welcome-index-monitor").is_some());
    click(cx, "welcome-search-index");
    assert!(cx.debug_bounds("welcome-index-monitor").is_none());
    assert!(settings(cx).global_search, "only on Next");
    click(cx, "welcome-next");
    assert!(!settings(cx).global_search);
    assert_eq!(step(cx), Some(LAUNCHER));
    let files = settings(cx).launcher_results.files;
    click(cx, "welcome-launcher-src-files");
    click(cx, "welcome-next");
    assert_eq!(settings(cx).launcher_results.files, files);
    assert!(!settings(cx).global_search);
}

#[gpui::test]
fn search_schedule_fits_before_footer_without_scrolling(cx: &mut TestAppContext) {
    let (_, cx) = start(cx);
    first_run(cx);
    advance_to(cx, SEARCH);
    for (w, h) in [(1280., 720.), (800., 650.), (700., 620.)] {
        cx.simulate_resize(gpui::size(gpui::px(w), gpui::px(h)));
        cx.run_until_parked();
        let bottom = cx
            .debug_bounds("welcome-index-schedule-3")
            .unwrap()
            .bottom();
        let footer = cx.debug_bounds("welcome-next").unwrap().top();
        assert!(
            bottom < footer,
            "{w}x{h} schedule {bottom:?} footer {footer:?}"
        );
    }
}

#[gpui::test]
fn the_industry_choice_previews_formats_and_applies_them_to_file_search(cx: &mut TestAppContext) {
    use crate::search_formats::Industry;
    use iris_core::index_query::{FileFormat, SoftwareFormat, split_file_formats};

    let (workspace, cx) = start(cx);
    first_run(cx);
    advance_to(cx, SEARCH);
    click(cx, "welcome-industry-3");
    assert!(cx.debug_bounds("industry-format-3").is_some());
    assert_eq!(settings(cx).search_industry, Industry::General);
    click(cx, "welcome-next");
    assert_eq!(settings(cx).search_industry, Industry::Development);
    click(cx, "welcome-skip");

    cx.dispatch_action(crate::explorer::FocusFilter);
    cx.simulate_input("notes");
    cx.run_until_parked();
    assert!(cx.debug_bounds("format-option-4").is_none());
    assert!(cx.debug_bounds("format-more").is_some());
    click(cx, "format-option-0");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let query = workspace.update(cx, |ws, cx| ws.active_view().read(cx).query.clone());
    assert_eq!(
        split_file_formats(&query),
        (
            vec![FileFormat::Software(SoftwareFormat::CodeEditor)],
            "notes".into()
        ),
    );
}

#[gpui::test]
fn the_guide_saves_custom_search_shortcuts_on_next(cx: &mut TestAppContext) {
    use crate::search_formats::Industry;
    use iris_core::index_query::{FileFormat, SoftwareFormat, split_file_formats};

    let (_ws, cx) = start(cx);
    first_run(cx);
    advance_to(cx, SEARCH);
    let original = cx.debug_bounds("welcome-industry-1").unwrap().origin;
    click(cx, "welcome-industry-1");
    assert_eq!(
        cx.debug_bounds("welcome-industry-1").unwrap().origin,
        original
    );
    assert!(cx.debug_bounds("welcome-custom-formats").is_some());
    // The format list can extend past the viewport. Only scroll after checking
    // that selecting Custom itself left the picker stationary.
    for id in ["format-menu-option-7", "format-add"] {
        let body = cx.debug_bounds("welcome-body").unwrap();
        let target = cx.debug_bounds(id).unwrap().center();
        if !body.contains(&target) {
            cx.simulate_event(gpui::ScrollEvent {
                position: body.center(),
                delta: gpui::ScrollDelta::Pixels(gpui::point(
                    gpui::px(0.),
                    body.center().y - target.y,
                )),
                ..gpui::ScrollEvent::default()
            });
            cx.run_until_parked();
        }
        assert!(body.contains(&cx.debug_bounds(id).unwrap().center()));
        click(cx, id);
    }
    assert!(cx.debug_bounds("format-extension").is_some());
    cx.simulate_input(".rs");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(settings(cx).search_custom_formats.is_empty());
    click(cx, "welcome-next");
    let settings = settings(cx);
    assert_eq!(settings.search_industry, Industry::Custom);
    assert_eq!(
        split_file_formats(&settings.search_custom_formats).0,
        vec![
            FileFormat::Software(SoftwareFormat::WordProcessor),
            FileFormat::extension("rs").unwrap(),
        ],
    );
}

#[gpui::test]
fn the_launcher_step_saves_the_choice_only_after_next(cx: &mut TestAppContext) {
    let (_ws, cx) = start(cx);
    first_run(cx);
    advance_to(cx, LAUNCHER);
    assert!(settings(cx).launcher_enabled);
    click(cx, "welcome-launcher-enabled");
    assert!(settings(cx).launcher_enabled);
    click(cx, "welcome-next");
    assert!(!settings(cx).launcher_enabled);
    click(cx, "welcome-back");
    assert_eq!(step(cx), Some(LAUNCHER));
    click(cx, "welcome-launcher-enabled");
    click(cx, "welcome-skip");
    assert!(!settings(cx).launcher_enabled);
}
#[gpui::test]
fn skipping_the_search_step_leaves_index_preparation_unchanged(cx: &mut TestAppContext) {
    let (_ws, cx) = start(cx);
    first_run(cx);
    advance_to(cx, SEARCH);
    click(cx, "welcome-search-index");
    click(cx, "welcome-skip");
    assert!(settings(cx).global_search);
}

/// Picking a program changes nothing; its Next sets exactly that preset's settings.
#[gpui::test]
fn each_preset_applies_exactly_its_settings_on_next(cx: &mut TestAppContext) {
    let (_ws, cx) = start(cx);
    let tiles = [
        "welcome-source-0",
        "welcome-source-1",
        "welcome-source-2",
        "welcome-source-3",
    ];
    for (tile, source) in tiles.into_iter().zip(Source::ALL) {
        // Back to the defaults and the first step for each program.
        change(cx, |s| *s = Settings::default());
        cx.dispatch_action(crate::workspace::OpenSetupGuide);
        cx.run_until_parked();
        advance_to(cx, MIGRATION);
        let before = chosen(cx);
        click(cx, tile);
        assert_eq!(chosen(cx), before, "{source:?}: nothing until Next");
        let current = cx
            .debug_bounds("welcome-preset-before")
            .expect("current view");
        let preview = cx
            .debug_bounds("welcome-preset-after")
            .expect("preset preview");
        assert!(
            preview.left() >= current.right(),
            "{source:?}: preview beside current view"
        );
        click(cx, "welcome-next");
        assert_eq!(step(cx), Some(WINDOWS));
        let mut expected = before;
        source.apply(&mut expected);
        assert_eq!(chosen(cx), expected, "{source:?}");
    }
}

/// Next without a program goes on and changes nothing.
#[gpui::test]
fn no_program_picked_changes_nothing(cx: &mut TestAppContext) {
    let (_ws, cx) = start(cx);
    first_run(cx);
    advance_to(cx, MIGRATION);
    assert!(
        cx.debug_bounds("welcome-preset-after").is_some(),
        "Explorer preview on entry"
    );
    let before = chosen(cx);
    click(cx, "welcome-next");
    assert_eq!(step(cx), Some(WINDOWS));
    assert_eq!(chosen(cx), before);
}

/// The look applies as it is picked (the window behind shows it), as in Settings; Back keeps it.
#[gpui::test]
fn the_look_applies_as_it_is_picked(cx: &mut TestAppContext) {
    let (_ws, cx) = start(cx);
    first_run(cx);
    advance_to(cx, APPEARANCE);
    click(cx, "welcome-density-0");
    assert_eq!(settings(cx).density, Density::Compact);
    click(cx, "theme-1");
    let s = settings(cx);
    assert_eq!(s.theme, ThemeMode::Dark);
    click(cx, "welcome-back");
    assert_eq!(step(cx), Some(LAUNCHER));
    assert_eq!(settings(cx).density, Density::Compact);
}

/// Folder handling and the Start menu shortcut are only written by the step's Next, by the
/// same rules as Settings › Startup.
#[gpui::test]
fn folder_handling_waits_for_next(cx: &mut TestAppContext) {
    let (_ws, cx) = start(cx);
    first_run(cx);
    advance_to(cx, WINDOWS);
    let before = chosen(cx);
    click(cx, "welcome-takeover-2");
    click(cx, "welcome-autostart");
    assert_eq!(chosen(cx), before, "nothing until Next");
    assert!(!before.open_folders_in_iris && !before.win_e_opens_iris);

    click(cx, "welcome-next");
    let s = settings(cx);
    assert!(s.open_folders_in_iris && s.win_e_opens_iris && s.keep_running);
    assert!(s.autostart);
    assert!(
        s.start_menu && s.start_menu_offered,
        "the shortcut is proposed"
    );
    assert_eq!(step(cx), Some(PINS));
}

/// Keep File Explorer: nothing is registered, and keeping Iris in the background can be turned
/// off; it can't while Iris opens folders.
#[gpui::test]
fn keep_running_can_only_go_off_without_taking_over(cx: &mut TestAppContext) {
    let (_ws, cx) = start(cx);
    first_run(cx);
    advance_to(cx, WINDOWS);
    click(cx, "welcome-takeover-1");
    click(cx, "welcome-keep-running");
    click(cx, "welcome-takeover-0");
    click(cx, "welcome-keep-running");
    click(cx, "welcome-start-menu");
    click(cx, "welcome-next");
    let s = settings(cx);
    assert!(!s.open_folders_in_iris && !s.win_e_opens_iris && !s.keep_running);
    assert!(!s.start_menu && s.start_menu_offered);
}

fn wait_for(cx: &mut VisualTestContext, what: &str, done: impl Fn(&mut VisualTestContext) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The last step lists Quick access pins that aren't favorites; Done adds the ticked ones and
/// closes the guide.
#[gpui::test]
fn quick_access_pins_are_added_on_done(cx: &mut TestAppContext) {
    let a = PathBuf::from(r"C:\w\a");
    let b = PathBuf::from(r"C:\w\b");
    let shell = Arc::new(FakeShell::default());
    *shell.quick_access.lock() = Some(vec![a.clone(), b.clone()]);
    let (_ws, cx) = start_with(cx, shell);
    // Arranged favorites that already know these pins, so the background sync adds nothing.
    change(cx, |s| {
        s.favorites = Some(Vec::new());
        s.quick_access_seen = Some(vec![a.clone(), b.clone()]);
    });
    first_run(cx);
    advance_to(cx, PINS);
    wait_for(cx, "the pins", |cx| {
        cx.debug_bounds("welcome-pin-1").is_some()
    });
    assert!(settings(cx).favorites == Some(Vec::new()), "nothing yet");
    click(cx, "welcome-pin-1");
    click(cx, "welcome-next");
    let s = settings(cx);
    assert_eq!(s.favorites, Some(vec![a]));
    assert!(!s.pinned.contains(&b));
    assert!(s.onboarding_done);
    assert!(!shown(cx));
}

/// Pins already in the favorites aren't offered again.
#[gpui::test]
fn favorites_already_pinned_are_not_offered(cx: &mut TestAppContext) {
    let a = PathBuf::from(r"C:\w\a");
    let shell = Arc::new(FakeShell::default());
    *shell.quick_access.lock() = Some(vec![a.clone()]);
    let (_ws, cx) = start_with(cx, shell);
    change(cx, |s| {
        s.favorites = Some(vec![a.clone()]);
        s.quick_access_seen = Some(vec![a.clone()]);
    });
    first_run(cx);
    advance_to(cx, PINS);
    wait_for(cx, "the read", |cx| {
        cx.debug_bounds("welcome-pins-none").is_some()
    });
    assert!(cx.debug_bounds("welcome-pin-0").is_none());
    click(cx, "welcome-next");
    assert_eq!(settings(cx).favorites, Some(vec![a]), "unchanged");
}

/// Ctrl+Shift+P › Setup guide opens it again at the first step.
#[gpui::test]
fn opens_again_from_the_palette(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    change(cx, |s| s.onboarding_done = true);
    assert!(!shown(cx));
    cx.simulate_keystrokes("ctrl-shift-p");
    cx.run_until_parked();
    cx.simulate_input("setup guide");
    cx.run_until_parked();
    let first = ws.update(cx, |ws, cx| {
        ws.palette
            .open
            .as_ref()
            .map(|(p, _)| p.read(cx).row_labels())
            .and_then(|rows| rows.first().cloned())
    });
    assert_eq!(first, Some(t!("cmd.open_setup_guide").into_owned()));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(shown(cx));
    assert_eq!(step(cx), Some(LAYOUT));
    click(cx, "welcome-skip");
    assert!(!shown(cx));
}

/// Settings › About › Setup guide opens it again at the first step.
#[gpui::test]
fn opens_again_from_settings_about(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\o", vec![file("a.txt", 1)]);
    let (_ws, cx) = setup_workspace(cx, fs, r"C:\o");
    cx.simulate_resize(gpui::size(gpui::px(1400.), gpui::px(3000.)));
    change(cx, |s| s.onboarding_done = true);
    cx.dispatch_action(crate::workspace::OpenSettings);
    cx.run_until_parked();
    settings_category(cx, &t!("settings.about"));
    cx.run_until_parked();
    assert!(!shown(cx));
    click(cx, "setup-guide-open");
    assert!(shown(cx));
    assert_eq!(step(cx), Some(LAYOUT));
}

/// Whether a tab of the window shows What's new.
fn whats_new_tab(cx: &mut VisualTestContext) -> bool {
    let title = t!("whats_new.title");
    tab_names(cx).iter().any(|name| *name == title)
}

/// Someone who updates gets an entry in What's new, not the guide itself; the entry opens it,
/// and is gone once the guide was done.
#[gpui::test]
fn an_update_offers_the_guide_in_whats_new(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    change(cx, |s| s.whats_new_seen = Some("0.2.0".into()));
    cx.update(|_, cx| {
        SettingsStore::global(cx).update(cx, |s, _| s.set_first_run_for_test(false));
        Workspace::pretend_build_for_test("0.3.0", Some(Channel::Stable), cx);
    });
    ws.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    assert!(whats_new_tab(cx));
    assert!(!shown(cx), "not the guide itself");
    click(cx, "whats-new-guide-open");
    assert!(shown(cx));
    click(cx, "welcome-skip");
    assert!(cx.debug_bounds("whats-new-guide").is_none(), "done");
}

/// The entry shows after the first update that has the guide only, even if it wasn't used.
#[gpui::test]
fn the_whats_new_entry_shows_once(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    change(cx, |s| s.whats_new_seen = Some("0.2.0".into()));
    for (version, entry) in [("0.3.0", true), ("0.4.0", false)] {
        cx.update(|_, cx| {
            SettingsStore::global(cx).update(cx, |s, _| s.set_first_run_for_test(false));
            Workspace::pretend_build_for_test(version, Some(Channel::Stable), cx);
        });
        ws.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        assert!(whats_new_tab(cx), "{version}: What's new opens");
        assert_eq!(
            cx.debug_bounds("whats-new-guide").is_some(),
            entry,
            "{version}"
        );
    }
    let s = settings(cx);
    assert!(s.onboarding_offered && !s.onboarding_done);
}

#[gpui::test]
fn first_run_guide_opens_as_a_large_centered_modal(cx: &mut TestAppContext) {
    let (_ws, cx) = start(cx);
    first_run(cx);
    let veil = cx.debug_bounds("welcome-veil").expect("full-window veil");
    assert_eq!(veil.size, gpui::size(gpui::px(1400.), gpui::px(1000.)));
    let modal = cx.debug_bounds("welcome").expect("centered modal");
    assert!(modal.size.width >= gpui::px(760.), "wide modal: {modal:?}");
    assert!(modal.size.height >= gpui::px(480.), "tall modal: {modal:?}");
    assert!(
        (modal.center().x - gpui::px(700.)).abs() < gpui::px(24.),
        "horizontally centered: {modal:?}"
    );
    assert!(
        (modal.center().y - gpui::px(500.)).abs() < gpui::px(24.),
        "vertically centered: {modal:?}"
    );
    assert!(
        cx.debug_bounds("welcome-stage").is_some(),
        "left OOBE stage shown on wide window"
    );

    let skip = cx.debug_bounds("welcome-skip").expect("skip button");
    assert!(
        skip.origin.x < modal.center().x && skip.origin.y > modal.center().y,
        "skip sits cleanly in the bottom-left corner: skip={skip:?} modal={modal:?}"
    );

    for step_ix in [SEARCH, LAUNCHER, APPEARANCE, MIGRATION, WINDOWS] {
        advance_to(cx, step_ix);
        let step_bounds = cx.debug_bounds("welcome").expect("modal across steps");
        assert_eq!(
            step_bounds.size, modal.size,
            "step {step_ix} keeps uniform dimensions"
        );
    }

    cx.simulate_resize(gpui::size(gpui::px(640.), gpui::px(700.)));
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("welcome-stage").is_none(),
        "left OOBE stage collapses on narrow window"
    );
    let narrow = cx.debug_bounds("welcome").expect("narrow centered modal");
    assert!(
        narrow.origin.x >= gpui::px(0.)
            && narrow.origin.y >= gpui::px(0.)
            && narrow.right() <= gpui::px(640.)
            && narrow.bottom() <= gpui::px(700.)
            && (narrow.center().x - gpui::px(320.)).abs() < gpui::px(24.),
        "fits and stays centered: {narrow:?}"
    );
}

#[gpui::test]
fn search_index_updates_and_launcher_sources_commit_on_next(cx: &mut TestAppContext) {
    use crate::settings::IndexScheduleMode;

    let (_ws, cx) = start(cx);
    first_run(cx);
    advance_to(cx, SEARCH);

    let before = chosen(cx);
    assert!(before.search_index_updates.realtime);
    assert_eq!(
        before.search_index_updates.schedule,
        IndexScheduleMode::Automatic
    );

    assert!(before.global_search);
    click(cx, "welcome-index-monitor");
    click(cx, "welcome-index-schedule-2");
    assert_eq!(chosen(cx), before, "search/index choices wait for Next");

    click(cx, "welcome-next");
    assert_eq!(step(cx), Some(LAUNCHER));
    let after_search = chosen(cx);
    assert!(after_search.global_search);
    assert!(!after_search.search_index_updates.realtime);
    assert_eq!(
        after_search.search_index_updates.schedule,
        IndexScheduleMode::Interval
    );

    let before_launcher = chosen(cx);
    click(cx, "welcome-launcher-english");
    click(cx, "welcome-launcher-src-actions");
    assert_eq!(
        chosen(cx),
        before_launcher,
        "launcher choices wait for Next"
    );

    click(cx, "welcome-next");
    assert_eq!(step(cx), Some(APPEARANCE));
    let after_launcher = chosen(cx);
    assert_eq!(
        after_launcher.launcher_results.english_input,
        !before_launcher.launcher_results.english_input
    );
    assert_eq!(
        after_launcher.launcher_results.actions,
        !before_launcher.launcher_results.actions
    );
}

#[gpui::test]
fn clicking_visited_steps_in_the_rail_jumps_directly_there(cx: &mut TestAppContext) {
    let (_ws, cx) = start(cx);
    first_run(cx);
    advance_to(cx, APPEARANCE);

    click(cx, "welcome-step-4");
    assert_eq!(step(cx), Some(APPEARANCE), "uncompleted step does not jump");

    click(cx, "welcome-step-0");
    assert_eq!(step(cx), Some(LAYOUT), "jumps back to completed first step");

    click(cx, "welcome-step-3");
    assert_eq!(
        step(cx),
        Some(LAYOUT),
        "cannot skip back to uncompleted step"
    );

    click(cx, "welcome-step-2");
    assert_eq!(step(cx), Some(LAUNCHER), "jumps to completed launcher step");

    click(cx, "welcome-step-1");
    assert_eq!(step(cx), Some(SEARCH), "jumps to completed search step");
}

#[gpui::test]
fn layout_step_opens_and_resumes_from_layout_editor(cx: &mut TestAppContext) {
    let (_ws, cx) = start(cx);
    first_run(cx);
    assert!(
        cx.debug_bounds("welcome-layout-diagram").is_some(),
        "top-bar customization diagram renders in Step 1"
    );
    click(cx, "welcome-edit-layout");
    assert!(!shown(cx), "guide pauses while layout editor is open");
    assert!(cx.debug_bounds("layout-apply").is_some());

    click(cx, "layout-tabs-side");
    click(cx, "layout-apply");
    assert!(shown(cx), "guide resumes after layout editor closes");
    assert_eq!(step(cx), Some(LAYOUT));
    assert_eq!(settings(cx).tab_layout, TabLayout::Vertical);
}

#[gpui::test]
fn appearance_step_applies_accent_color_live(cx: &mut TestAppContext) {
    let (_ws, cx) = start(cx);
    first_run(cx);
    advance_to(cx, APPEARANCE);
    click(cx, "accent-1");
    assert_eq!(
        settings(cx).accent,
        Accent::Color(crate::theme::ACCENT_PRESETS[0].1)
    );
}

#[gpui::test]
fn guide_exit_animation_draws_leaving_ghost_when_motion_is_on(cx: &mut TestAppContext) {
    let (_ws, cx) = start(cx);
    crate::motion::force_for_test(true);
    first_run(cx);
    click(cx, "welcome-skip");
    assert!(!shown(cx), "guide closes immediately on Skip");
    let leaving = cx
        .debug_bounds("welcome-leaving")
        .expect("closing animation ghost renders while fading out");
    assert!(
        (leaving.center().x - gpui::px(700.)).abs() < gpui::px(24.)
            && (leaving.center().y - gpui::px(500.)).abs() < gpui::px(24.),
        "closing animation ghost stays centered: {leaving:?}"
    );
    cx.executor()
        .advance_clock(crate::motion::EXIT + Duration::from_millis(40));
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("welcome-leaving").is_none(),
        "closing animation ghost clears once finished"
    );
    crate::motion::force_for_test(false);
}
