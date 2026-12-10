//! The setup guide introduces the Iris workspace, search/indexing, and launcher before optional migration.
//!
//! Shown as a centered, Windows-OOBE-inspired modal wizard on first launch (or when reopened from
//! Settings › About / the command palette): a compact step rail on the left tracks progress across
//! all seven steps at a consistent modal size, while the carded right pane walks through each choice.
//!
//! Tab layout and appearance apply as picked, like in Settings. Index preparation, presets,
//! folder handling and pins apply when their step is confirmed. Skip closes it for good
//! (`onboarding_done`); it opens again from Settings › About, the command palette, and
//! for someone who updated, from What's new.
//!
//! From the keyboard (#322): the dialog takes the focus when it shows, so a screen reader reads it
//! out; Tab and Shift+Tab go round its controls, Esc is Skip, and closing it puts the focus back
//! where it was (the button that opened it, else the list or page shown). F6 still leaves it.

use std::borrow::Cow;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{
    AnimationExt, AnyElement, AnyWindowHandle, App, ClickEvent, Context, FocusHandle, Global,
    KeyBinding, ScrollHandle, SharedString, Window, actions, div, prelude::*, px, svg,
};
use rust_i18n::t;

use super::Workspace;
use super::settings_panel::{self as panel, OnPick, TileLook};
use crate::a11y::A11yExt as _;
use crate::assets::Icon;
use crate::keynav::KeyStop as _;
use crate::onboarding::{Connect, Item, Source, Takeover};
use crate::search_formats::{self, Industry};
use crate::settings::{
    Density, IndexScheduleMode, IndexUpdates, LauncherResults, Material, Settings, SettingsStore,
    TabLayout,
};
use crate::theme;
use iris_core::index_query::{FileFormat, with_file_formats};

actions!(workspace, [GuideNextStop, GuidePrevStop, GuideSkip]);

const CONTEXT: &str = "SetupGuide";
// Test harnesses simulate first run explicitly. Debug application builds show the guide
// once per process even if the regular profile has already completed onboarding.
const SHOW_ON_DEBUG_START: bool = cfg!(all(debug_assertions, not(test)));

pub(super) fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("tab", GuideNextStop, Some(CONTEXT)),
        KeyBinding::new("shift-tab", GuidePrevStop, Some(CONTEXT)),
        KeyBinding::new("escape", GuideSkip, Some(CONTEXT)),
    ]);
}

/// The steps, in order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Step {
    #[default]
    Layout,
    Search,
    Launcher,
    Look,
    Source,
    Connect,
    Pins,
}

impl Step {
    const ALL: [Self; 7] = [
        Self::Layout,
        Self::Search,
        Self::Launcher,
        Self::Look,
        Self::Source,
        Self::Connect,
        Self::Pins,
    ];

    fn index(self) -> usize {
        Self::ALL.iter().position(|s| *s == self).unwrap_or(0)
    }

    fn next(self) -> Option<Self> {
        Self::ALL.get(self.index() + 1).copied()
    }

    fn prev(self) -> Option<Self> {
        self.index().checked_sub(1).map(|ix| Self::ALL[ix])
    }
}

/// Quick access pins for the last step, read when it is reached.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum Pins {
    #[default]
    NotRead,
    Reading,
    Failed,
    /// The pinned folders that aren't favorites yet, and whether each is ticked.
    Read(Vec<(PathBuf, bool)>),
}

/// Tile groups, one tab stop each.
#[derive(Clone, Copy)]
enum Group {
    Layout,
    IndexSchedule,
    Source,
    Theme,
    Accent,
    Material,
    Density,
    Takeover,
    Industry,
}

impl Group {
    const COUNT: usize = Self::Industry as usize + 1;
}

#[derive(Default)]
enum GuideRequest {
    #[default]
    Startup,
    OpenedByUser,
    Dismissed,
}

static NEXT_OPEN_SERIAL: AtomicU64 = AtomicU64::new(1);

fn next_open_serial() -> u64 {
    NEXT_OPEN_SERIAL.fetch_add(1, Ordering::Relaxed)
}

/// Snapshot kept while the guide fades out after closing or pausing for the layout editor.
#[derive(Clone, Copy)]
pub(crate) struct ClosingGuide {
    step: Step,
    completed: [bool; Step::ALL.len()],
}

/// The guide's state, shared by every window but shown in one.
#[derive(Default)]
pub(crate) struct Guide {
    request: GuideRequest,
    step: Step,
    /// Steps confirmed via Next (only finished steps can be jumped back to from the rail).
    completed: [bool; Step::ALL.len()],
    /// Temporarily hidden while the user customizes the layout in the interactive layout editor.
    paused: bool,
    /// Replay key for the dialog & veil entrance animation when opened or resumed.
    open_serial: u64,
    /// Gliding highlight behind the active step row in the left rail.
    rail_glide: crate::motion::Glide<usize>,
    rail_bounds: ScrollHandle,
    /// The index startup preference, if changed on the Search step.
    index_at_startup: Option<bool>,
    /// Staged index update preferences on the Search & indexing step.
    index_updates: Option<IndexUpdates>,
    search_industry: Option<Industry>,
    search_custom_formats: Option<Vec<FileFormat>>,
    industry_revision: u64,
    industry_motion: search_formats::PresetMotion,
    industry_format_bar: search_formats::Bar,
    launcher_enabled: Option<bool>,
    /// Staged launcher result sources and input behavior on the Launcher step.
    launcher_results: Option<LauncherResults>,
    /// The migration preset picked, applied by its Next.
    source: Option<Source>,
    /// The Windows integration choices; `None` until changed (the settings' values).
    connect: Option<Connect>,
    pins: Pins,
    /// The window it is shown in.
    window: Option<AnyWindowHandle>,
    focus: Vec<FocusHandle>,
    /// The card's own focus, which it takes when it shows (#322).
    card: Option<FocusHandle>,
    /// Where the focus goes back to when it closes; `None`: the list or page shown.
    back: Option<FocusHandle>,
    /// The card has been drawn and took the focus.
    shown: bool,
    /// Each navigation gets its own animation, even when returning to the same step.
    transition: usize,
    backwards: bool,
}

impl Global for Guide {}

/// Whether to show the guide at startup or when opened by hand.
pub(crate) fn welcome_due(cx: &App) -> bool {
    if let Some(guide) = cx.try_global::<Guide>() {
        if guide.paused {
            return false;
        }
        match guide.request {
            GuideRequest::OpenedByUser => return true,
            GuideRequest::Dismissed => return false,
            GuideRequest::Startup => {}
        }
    }
    SettingsStore::try_global(cx).is_some_and(|store| {
        let store = store.read(cx);
        store.loaded
            && startup_due(
                SHOW_ON_DEBUG_START,
                store.first_run,
                store.settings.onboarding_done,
            )
    })
}

const fn startup_due(debug: bool, first_run: bool, done: bool) -> bool {
    debug || (first_run && !done)
}

#[cfg(test)]
mod startup_tests {
    #[test]
    fn debug_start_offers_the_guide_even_after_onboarding() {
        assert!(super::startup_due(true, false, true));
        assert!(super::startup_due(false, true, false));
        assert!(!super::startup_due(false, false, false));
        assert!(!super::startup_due(false, true, true));
    }
}

/// Opens the guide again at its first step, in `window` (the one it was asked from). The focus
/// goes back to `back` when it closes (`None`: the list or page shown).
pub(crate) fn open_guide(back: Option<FocusHandle>, window: &Window, cx: &mut App) {
    cx.set_global(Guide {
        request: GuideRequest::OpenedByUser,
        open_serial: next_open_serial(),
        window: Some(window.window_handle()),
        back,
        ..Guide::default()
    });
    cx.refresh_windows();
}

/// Resumes the guide after leaving the layout editor if it was opened from Step 1.
pub(super) fn resume_after_layout_editor(cx: &mut App) -> bool {
    if !cx.try_global::<Guide>().is_some_and(|g| g.paused) {
        return false;
    }
    let guide = guide(cx);
    guide.paused = false;
    guide.shown = false;
    guide.open_serial = next_open_serial();
    cx.refresh_windows();
    true
}

/// Closes the guide for good, applying nothing that wasn't confirmed.
fn close_guide(cx: &mut App) {
    cx.set_global(Guide {
        request: GuideRequest::Dismissed,
        ..Guide::default()
    });
    set(cx, |s| {
        s.onboarding_done = true;
        // As "Not now" on the old first-run card: the shortcut was offered.
        s.start_menu_offered = true;
    });
    cx.refresh_windows();
}

fn set(cx: &mut App, f: impl FnOnce(&mut Settings)) {
    SettingsStore::global(cx).update(cx, |s, cx| s.update(f, cx));
}

/// The settings as they are now, from a read-only context.
fn current(cx: &App) -> Option<&Settings> {
    SettingsStore::try_global(cx).map(|store| &store.read(cx).settings)
}

fn guide(cx: &mut App) -> &mut Guide {
    cx.default_global::<Guide>()
}

fn go_to_step(step: Step, cx: &mut App) {
    let guide = guide(cx);
    guide.industry_format_bar.close();
    guide.backwards = step.index() < guide.step.index();
    guide.step = step;
    guide.transition = guide.transition.wrapping_add(1);
    cx.refresh_windows();
}

/// Whether the Start menu row is offered: not when the installer made its own shortcut.
fn offers_start_menu() -> bool {
    !crate::update::installed_by_setup()
}

/// The Windows integration choices as they stand.
fn connect_now(cx: &App) -> Connect {
    cx.try_global::<Guide>()
        .and_then(|g| g.connect)
        .unwrap_or_else(|| {
            let default = Settings::default();
            Connect::from_settings(current(cx).unwrap_or(&default), offers_start_menu())
        })
}

fn change_connect(cx: &mut App, f: impl FnOnce(&mut Connect)) {
    let mut connect = connect_now(cx);
    f(&mut connect);
    guide(cx).connect = Some(connect);
    cx.refresh_windows();
}

impl Workspace {
    /// Temporarily hides the setup guide so the user can edit toolbars & sidebar, then resumes.
    fn open_layout_editor_from_guide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let snapshot = {
            let g = guide(cx);
            g.paused = true;
            g.shown = false;
            ClosingGuide {
                step: g.step,
                completed: g.completed,
            }
        };
        crate::motion::Leaving::start(self, snapshot, |ws| &mut ws.welcome_closing, cx);
        self.open_layout_editor(window, cx);
        cx.refresh_windows();
    }

    /// Skip, Esc, or Done: closes the guide for good (see [`close_guide`]). The focus goes back
    /// where it was before the guide took it, if it is still in the guide.
    fn leave_guide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (card, back, snapshot) = {
            let g = guide(cx);
            (
                g.card.clone(),
                g.back.take(),
                ClosingGuide {
                    step: g.step,
                    completed: g.completed,
                },
            )
        };
        let inside = card.is_some_and(|card| card.contains_focused(window, cx));
        close_guide(cx);
        crate::motion::Leaving::start(self, snapshot, |ws| &mut ws.welcome_closing, cx);
        if inside {
            match back {
                Some(back) => window.focus(&back, cx),
                None => self.focus_active(window, cx),
            }
        }
    }

    /// Confirms the step shown and moves on (or, after the last, closes the guide).
    fn guide_next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (
            step,
            index_at_startup,
            index_updates,
            industry,
            custom_formats,
            launcher_results,
            source,
        ) = {
            let g = guide(cx);
            g.completed[g.step.index()] = true;
            (
                g.step,
                g.index_at_startup.take_if(|_| g.step == Step::Search),
                g.index_updates.take_if(|_| g.step == Step::Search),
                g.search_industry.take_if(|_| g.step == Step::Search),
                g.search_custom_formats.take_if(|_| g.step == Step::Search),
                g.launcher_results.take_if(|_| g.step == Step::Launcher),
                g.source,
            )
        };
        match step {
            Step::Layout | Step::Look => {}
            Step::Search => {
                if index_at_startup.is_some()
                    || index_updates.is_some()
                    || industry.is_some()
                    || custom_formats.is_some()
                {
                    set(cx, |s| {
                        if let Some(on) = index_at_startup {
                            s.global_search = on;
                        }
                        if let Some(updates) = index_updates {
                            s.search_index_updates = updates;
                        }
                        if let Some(industry) = industry {
                            s.search_industry = industry;
                        }
                        if let Some(formats) = custom_formats {
                            s.search_custom_formats = with_file_formats("", &formats);
                        }
                    });
                }
            }
            Step::Launcher => {
                let enabled = guide(cx).launcher_enabled.take();
                if enabled.is_some() || launcher_results.is_some() {
                    set(cx, |s| {
                        if let Some(on) = enabled {
                            s.launcher_enabled = on;
                        }
                        if let Some(results) = launcher_results {
                            s.launcher_results = results;
                        }
                    });
                }
            }
            Step::Source => {
                if let Some(source) = source {
                    set(cx, |s| source.apply(s));
                }
            }
            Step::Connect => {
                let connect = connect_now(cx);
                set(cx, |s| connect.apply(s));
            }
            Step::Pins => {
                if let Pins::Read(list) = &guide(cx).pins {
                    let list = list.clone();
                    let places = Arc::clone(&self.active_view().read(cx).places);
                    set(cx, |s| {
                        for (path, _) in list.iter().filter(|(_, on)| *on) {
                            s.pin(path, &places);
                        }
                    });
                }
            }
        }
        match step.next() {
            Some(next) => {
                go_to_step(next, cx);
                if next == Step::Pins {
                    self.read_pins(cx);
                }
            }
            None => self.leave_guide(window, cx),
        }
    }

    /// Reads Quick access in the background for the last step, keeping the folders that aren't
    /// favorites yet.
    fn read_pins(&self, cx: &mut Context<Self>) {
        guide(cx).pins = Pins::Reading;
        let shell = Arc::clone(&self.services.shell);
        let places = Arc::clone(&self.active_view().read(cx).places);
        let (tx, rx) = flume::bounded(1);
        crate::explorer::spawn_thread("guide-pins", move || {
            let _ = tx.send(shell.quick_access_pinned());
        });
        cx.spawn(async move |_, cx| {
            let pinned = rx.recv_async().await.ok().flatten();
            cx.update(|cx| {
                let pins = match pinned {
                    None => Pins::Failed,
                    Some(pinned) => {
                        let settings = &SettingsStore::global(cx).read(cx).settings;
                        Pins::Read(
                            pinned
                                .into_iter()
                                .filter(|p| !crate::quick_access::is_favorite(settings, p, &places))
                                .map(|p| (p, true))
                                .collect(),
                        )
                    }
                };
                let g = guide(cx);
                if g.pins == Pins::Reading {
                    g.pins = pins;
                    cx.refresh_windows();
                }
            });
        })
        .detach();
    }
}

/// The guide's centered modal wizard, or `None` when it isn't showing here.
pub(super) fn welcome_card(window: &Window, cx: &mut Context<Workspace>) -> Option<AnyElement> {
    if !welcome_due(cx) {
        return None;
    }
    // One window shows it: the first that draws it, or another once that one is gone.
    let here = window.window_handle();
    let windows = cx.windows();
    let handles: Vec<FocusHandle> = if guide(cx).focus.is_empty() {
        (0..Group::COUNT)
            .map(|_| cx.focus_handle().tab_index(0).tab_stop(true))
            .collect()
    } else {
        Vec::new()
    };
    let no_card = guide(cx).card.is_none();
    let new_card = no_card.then(|| cx.focus_handle());
    let g = guide(cx);
    match g.window {
        Some(w) if w != here && windows.contains(&w) => return None,
        _ => g.window = Some(here),
    }
    if g.focus.is_empty() {
        g.focus = handles;
    }
    if let Some(card) = new_card {
        g.card = Some(card);
    }
    let card_focus = g.card.clone()?;
    let first = !std::mem::replace(&mut g.shown, true);
    if g.open_serial == 0 {
        g.open_serial = next_open_serial();
    }
    let (step, completed, transition, backwards, open_serial) = (
        g.step,
        g.completed,
        g.transition,
        g.backwards,
        g.open_serial,
    );
    // It takes the focus once, when it first shows, so a screen reader reads it out and the
    // keyboard can reach it (#322). After this frame, once the dialog is drawn.
    if first {
        let focus = card_focus.clone();
        cx.defer_in(window, move |_, window, cx| window.focus(&focus, cx));
    }
    let body = step_body(step, window, cx);
    let step_panel = {
        let content = div().flex().flex_col().gap(theme::s_12()).child(body);
        if transition > 0 && crate::motion::enabled() {
            content
                .with_animation(
                    ("welcome-step", transition),
                    crate::motion::drawer(),
                    move |el, t| {
                        crate::motion::slide_in(el, t, if backwards { -20. } else { 20. }, 0.)
                    },
                )
                .into_any_element()
        } else {
            content.into_any_element()
        }
    };
    Some(welcome_dialog(
        step,
        completed,
        transition,
        backwards,
        open_serial,
        step_panel,
        &card_focus,
        window,
        cx,
    ))
}

fn step_body(step: Step, window: &Window, cx: &mut Context<Workspace>) -> AnyElement {
    match step {
        Step::Layout => layout_step(window, cx),
        Step::Search => search_step(window, cx),
        Step::Launcher => launcher_step(cx),
        Step::Source => source_step(window, cx),
        Step::Look => look_step(window, cx),
        Step::Connect => connect_step(window, cx),
        Step::Pins => pins_step(cx),
    }
}

fn dialog_dimensions(window: &Window) -> (bool, gpui::Pixels, gpui::Pixels) {
    let viewport = window.viewport_size();
    let wide = viewport.width >= theme::scaled_px(760.);
    let max_w = (viewport.width - theme::scaled_px(48.)).max(theme::scaled_px(320.));
    let max_h = (viewport.height - theme::scaled_px(48.)).max(theme::scaled_px(320.));
    let width = theme::scaled_px(if wide { 860. } else { 520. }).min(max_w);
    let height = theme::scaled_px(if wide { 680. } else { 540. }).min(max_h);
    (wide, width, height)
}

/// Centered modal backdrop and uniform-size Acrylic OOBE split container framing the active step.
#[expect(
    clippy::too_many_arguments,
    reason = "gathers active step, rail completion state, transition state, and window handles"
)]
fn welcome_dialog(
    step: Step,
    completed: [bool; Step::ALL.len()],
    transition: usize,
    backwards: bool,
    open_serial: u64,
    step_panel: AnyElement,
    card_focus: &FocusHandle,
    window: &Window,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let (wide, width, height) = dialog_dimensions(window);

    let main_pane = div()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .flex()
        .flex_col()
        .child(guide_header(step, wide, transition, backwards))
        .child(
            div()
                .id("welcome-body")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .px(theme::s_24())
                .py(theme::s_8())
                .child(div().overflow_hidden().child(step_panel)),
        );

    let rail_glide = cx
        .try_global::<Guide>()
        .map(|g| (&g.rail_glide, g.rail_bounds.clone()));
    let split_area = div()
        .flex_1()
        .min_h_0()
        .flex()
        .when(wide, |d| d.child(guide_stage(step, completed, rail_glide)))
        .child(main_pane);

    let dialog = div()
        .id("welcome")
        .debug_selector(|| "welcome".to_owned())
        .a11y(gpui::Role::Dialog, t!("onboarding.welcome"))
        .when(crate::a11y::active(), |d| d.aria_description(step_text(step)))
        // The new step is read out after Next or Back, as the focus stays on the button.
        .a11y_announce(|| (transition > 0).then(|| step_text(step)))
        .map(|card| card_keys(card, card_focus, cx))
        .occlude()
        .w(width)
        .h(height)
        .map(theme::acrylic_modal_surface)
        .overflow_hidden()
        .text_size(theme::fs_13())
        .flex()
        .flex_col()
        .child(split_area)
        .child(footer(step, cx))
        .with_animation(
            ("welcome-appear", open_serial),
            crate::motion::enter(),
            |el, t| crate::motion::slide_in(el, t, 0., crate::motion::SLIDE),
        );

    div()
        .id("welcome-veil")
        .debug_selector(|| "welcome-veil".to_owned())
        .absolute()
        .inset_0()
        .occlude()
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .absolute()
                .inset_0()
                .bg(theme::scrim())
                .with_animation(
                    ("welcome-veil-enter", open_serial),
                    crate::motion::enter(),
                    crate::motion::fade_in,
                ),
        )
        .child(
            div()
                .absolute()
                .inset_0()
                .p(theme::s_24())
                .flex()
                .items_center()
                .justify_center()
                .child(dialog),
        )
        .into_any_element()
}

/// Inert exit ghost drawn while the guide fades and nudges out after closing or pausing.
pub(super) fn render_closing(
    snapshot: ClosingGuide,
    veil_id: gpui::ElementId,
    modal_id: gpui::ElementId,
    window: &Window,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let ClosingGuide { step, completed } = snapshot;
    let (wide, width, height) = dialog_dimensions(window);
    let main_pane = div()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .flex()
        .flex_col()
        .child(guide_header(step, wide, 0, false))
        .child(
            div()
                .id("welcome-leaving-body")
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .px(theme::s_24())
                .py(theme::s_8())
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(theme::s_12())
                        .child(step_body(step, window, cx)),
                ),
        );
    let split_area = div()
        .flex_1()
        .min_h_0()
        .flex()
        .when(wide, |d| d.child(guide_stage(step, completed, None)))
        .child(main_pane);
    let modal = div()
        .debug_selector(|| "welcome-leaving".to_owned())
        .w(width)
        .h(height)
        .map(theme::acrylic_modal_surface)
        .overflow_hidden()
        .text_size(theme::fs_13())
        .flex()
        .flex_col()
        .child(split_area)
        .child(static_footer(step));
    div()
        .absolute()
        .inset_0()
        .child(
            div()
                .absolute()
                .inset_0()
                .bg(theme::scrim())
                .with_animation(veil_id, crate::motion::exit(), |el, t| {
                    let t = t.clamp(0., 1.);
                    el.opacity(1. - t * t * (3. - 2. * t))
                }),
        )
        .child(
            div()
                .absolute()
                .inset_0()
                .p(theme::s_24())
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .relative()
                        .child(crate::motion::inert(modal))
                        .with_animation(modal_id, crate::motion::exit(), |el, t| {
                            let t = t.clamp(0., 1.);
                            let fade = t * t * (3. - 2. * t);
                            el.opacity(1. - fade).top(px(crate::motion::SLIDE * t * t))
                        }),
                ),
        )
        .into_any_element()
}

/// The card's keys: Tab and Shift+Tab go round its controls, Esc is Skip.
fn card_keys(
    card: gpui::Stateful<gpui::Div>,
    focus: &FocusHandle,
    cx: &mut Context<Workspace>,
) -> gpui::Stateful<gpui::Div> {
    card.key_context(CONTEXT)
        .track_focus(focus)
        .on_action(|_: &GuideNextStop, window, cx| {
            if let Some(card) = guide(cx).card.clone() {
                crate::keynav::next_within(&card, window, cx);
            }
        })
        .on_action(|_: &GuidePrevStop, window, cx| {
            if let Some(card) = guide(cx).card.clone() {
                crate::keynav::prev_within(&card, window, cx);
            }
        })
        .on_action(cx.listener(|this, _: &GuideSkip, window, cx| this.leave_guide(window, cx)))
}

/// The step's title and line.
fn step_title(step: Step) -> (Cow<'static, str>, Cow<'static, str>) {
    match step {
        Step::Layout => (t!("onboarding.layout_title"), t!("onboarding.layout_desc")),
        Step::Search => (t!("onboarding.search_title"), t!("onboarding.search_desc")),
        Step::Launcher => (t!("launcher.title"), t!("onboarding.launcher_desc")),
        Step::Source => (t!("onboarding.source_title"), t!("onboarding.source_desc")),
        Step::Look => (t!("onboarding.look_title"), t!("onboarding.look_desc")),
        Step::Connect => (
            t!("onboarding.connect_title"),
            t!("onboarding.connect_desc"),
        ),
        Step::Pins => (t!("onboarding.pins_title"), t!("onboarding.pins_desc")),
    }
}

/// The step as a screen reader reads it: position, title, then its description.
fn step_text(step: Step) -> String {
    let (title, desc) = step_title(step);
    let at = t!(
        "onboarding.step",
        n = step.index() + 1,
        total = Step::ALL.len()
    );
    format!("{at}. {title}. {desc}")
}

/// Icon representing a wizard step in the left roadmap.
const fn step_icon(step: Step) -> Icon {
    match step {
        Step::Layout => Icon::TabsTop,
        Step::Search => Icon::Search,
        Step::Launcher => Icon::Bolt,
        Step::Look => Icon::Theme,
        Step::Source => Icon::Restore,
        Step::Connect => Icon::Settings,
        Step::Pins => Icon::Pin,
    }
}

/// Compact Windows-OOBE-style left sidebar: Iris brand header and 7-step progress rail.
fn guide_stage(
    step: Step,
    completed: [bool; Step::ALL.len()],
    rail_motion: Option<(&crate::motion::Glide<usize>, ScrollHandle)>,
) -> AnyElement {
    div()
        .id("welcome-stage")
        .debug_selector(|| "welcome-stage".to_owned())
        .w(theme::scaled_px(236.))
        .flex_none()
        .p(theme::s_24())
        .flex()
        .flex_col()
        .gap(theme::s_20())
        .bg(theme::acrylic_pane_bg())
        .border_r_1()
        .border_color(theme::acrylic_border())
        .child(
            div()
                .flex()
                .items_center()
                .gap(theme::s_12())
                .child(crate::brand::guide_mark())
                .child(
                    div()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            theme::type_window_title(div())
                                .line_height(gpui::relative(theme::LH_TIGHT))
                                .child("Iris"),
                        )
                        .child(
                            div()
                                .text_size(theme::fs_12())
                                .text_color(theme::text_muted())
                                .truncate()
                                .child(t!("onboarding.welcome").into_owned()),
                        ),
                ),
        )
        .child(step_rail(step, completed, rail_motion))
        .into_any_element()
}

/// 7-step progress roadmap in the left OOBE rail; only completed steps can be clicked to jump back.
fn step_rail(
    active: Step,
    completed: [bool; Step::ALL.len()],
    rail_motion: Option<(&crate::motion::Glide<usize>, ScrollHandle)>,
) -> AnyElement {
    let at = active.index();
    let (glide, bounds) = match rail_motion {
        Some((g, b)) => {
            g.target(Some(&at));
            (Some(g), Some(b))
        }
        None => (None, None),
    };
    let moving = glide.is_some_and(crate::motion::Glide::moving);
    let active_look = crate::motion::Look {
        fill: theme::signal_wash(),
        line: Some(theme::signal_line()),
        radius: theme::r_8(),
    };
    let mut rail = div()
        .id("welcome-step-rail")
        .flex_1()
        .relative()
        .flex()
        .flex_col()
        .gap(theme::s_6());
    if let (Some(g), Some(b)) = (glide, bounds) {
        rail = rail.track_scroll(&b).child(g.layer(b));
    }
    rail.children(
        Step::ALL
            .iter()
            .enumerate()
            .map(|(ix, &s)| step_rail_item(ix, s, at, completed[ix], glide, moving, active_look)),
    )
    .into_any_element()
}

/// Single row in the 7-step progress roadmap, clickable only after completion.
fn step_rail_item(
    ix: usize,
    s: Step,
    at: usize,
    done: bool,
    glide: Option<&crate::motion::Glide<usize>>,
    moving: bool,
    active_look: crate::motion::Look,
) -> AnyElement {
    let current = ix == at;
    let clickable = done && !current;
    let (title, _) = step_title(s);
    let spoken = title.to_string();
    let badge = if done {
        div()
            .size(theme::scaled_px(20.))
            .flex_none()
            .rounded(theme::R_FULL)
            .bg(theme::signal())
            .flex()
            .items_center()
            .justify_center()
            .child(
                svg()
                    .path(Icon::Check.path())
                    .size(theme::icon_sm())
                    .text_color(theme::pure_white()),
            )
    } else {
        div()
            .size(theme::scaled_px(20.))
            .flex_none()
            .rounded(theme::R_FULL)
            .bg(if current {
                theme::signal_wash()
            } else {
                theme::wash()
            })
            .flex()
            .items_center()
            .justify_center()
            .child(
                svg()
                    .path(step_icon(s).path())
                    .size(theme::icon_sm())
                    .text_color(if current {
                        theme::signal()
                    } else {
                        theme::text_subtle()
                    }),
            )
    };
    div()
        .id(("welcome-rail-step", ix))
        .debug_selector(move || format!("welcome-step-{ix}"))
        .when(clickable, |d| {
            d.a11y_button(spoken)
                .cursor_pointer()
                .hover(|h| h.bg(theme::wash()).border_color(theme::line()))
                .on_click(move |_, _, cx| go_to_step(s, cx))
        })
        .relative()
        .px(theme::s_8())
        .py(theme::s_6())
        .rounded(theme::r_8())
        .flex()
        .items_center()
        .gap(theme::s_8())
        .when(current && !moving, |d| {
            d.bg(active_look.fill)
                .border_1()
                .border_color(active_look.line.unwrap_or_else(theme::clear))
        })
        .when(!current || moving, |d| {
            d.border_1().border_color(theme::clear())
        })
        .when(current, |d| d.children(glide.map(|g| g.mark(active_look))))
        .child(badge)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(theme::fs_12())
                .when(current, |d| {
                    d.font_weight(theme::FW_STRONG).text_color(theme::text())
                })
                .when(clickable, |d| d.text_color(theme::text_muted()))
                .when(!current && !done, |d| d.text_color(theme::text_subtle()))
                .child(title.into_owned()),
        )
        .into_any_element()
}

/// Top header of the right interactive pane: step progress bar, large title, and description.
fn guide_header(step: Step, wide: bool, transition: usize, backwards: bool) -> AnyElement {
    let (title, desc) = step_title(step);
    let at = step.index();
    let count = Step::ALL.len();
    let heading = div()
        .flex()
        .flex_col()
        .gap(theme::s_4())
        .child(theme::type_window_title(div()).child(title.into_owned()))
        .child(
            div()
                .text_size(theme::fs_13())
                .text_color(theme::text_muted())
                .child(desc.into_owned()),
        );
    let heading = if transition > 0 && crate::motion::enabled() {
        heading
            .with_animation(
                ("welcome-header", transition),
                crate::motion::drawer(),
                move |el, t| crate::motion::slide_in(el, t, if backwards { -10. } else { 10. }, 0.),
            )
            .into_any_element()
    } else {
        heading.into_any_element()
    };
    div()
        .px(theme::s_24())
        .pt(theme::s_20())
        .pb(theme::s_8())
        .flex()
        .flex_col()
        .gap(theme::s_6())
        .child(
            div()
                .flex()
                .items_center()
                .gap(theme::s_8())
                .text_size(theme::fs_12())
                .text_color(theme::text_muted())
                .when(!wide, |d| {
                    d.child(crate::brand::guide_mark()).child(
                        div()
                            .font_weight(theme::FW_STRONG)
                            .text_color(theme::text())
                            .child(t!("onboarding.welcome").into_owned()),
                    )
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(t!("onboarding.step", n = at + 1, total = count).into_owned()),
                ),
        )
        // Progress: one segment per step, filled up to this one.
        .child(
            div()
                .flex()
                .gap(theme::s_4())
                .children((0..count).map(|ix| {
                    div()
                        .flex_1()
                        .h(px(3.))
                        .rounded(theme::R_FULL)
                        .bg(if ix <= at {
                            theme::signal()
                        } else {
                            theme::line()
                        })
                })),
        )
        .child(div().pt(theme::s_4()).overflow_hidden().child(heading))
        .into_any_element()
}

/// Skip anchored bottom-left; Back and Next (Done on the last step) on the bottom-right.
fn footer(step: Step, cx: &mut Context<Workspace>) -> AnyElement {
    let last = step.next().is_none();
    let next_label = if last {
        t!("onboarding.done")
    } else {
        t!("onboarding.next")
    };
    div()
        .px(theme::s_24())
        .py(theme::s_16())
        .border_t_1()
        .border_color(theme::acrylic_border())
        .bg(theme::acrylic_pane_bg())
        .flex()
        .items_center()
        .justify_between()
        .gap(theme::s_12())
        .child(div().flex_none().child(
            button("welcome-skip", t!("onboarding.skip"), Look::Quiet).on_click(
                cx.listener(|this, _: &ClickEvent, window, cx| this.leave_guide(window, cx)),
            ),
        ))
        .child(
            div()
                .flex()
                .items_center()
                .gap(theme::s_8())
                .children(step.prev().map(|prev| {
                    button("welcome-back", t!("onboarding.back"), Look::Outline).on_click(
                        move |_, _, cx| {
                            go_to_step(prev, cx);
                        },
                    )
                }))
                .child(button("welcome-next", next_label, Look::Primary).on_click(
                    cx.listener(|this, _: &ClickEvent, window, cx| this.guide_next(window, cx)),
                )),
        )
        .into_any_element()
}

/// Non-interactive footer chrome used in the closing animation ghost.
fn static_footer(step: Step) -> AnyElement {
    let last = step.next().is_none();
    let next_label = if last {
        t!("onboarding.done")
    } else {
        t!("onboarding.next")
    };
    div()
        .px(theme::s_24())
        .py(theme::s_16())
        .border_t_1()
        .border_color(theme::acrylic_border())
        .bg(theme::acrylic_pane_bg())
        .flex()
        .items_center()
        .justify_between()
        .gap(theme::s_12())
        .child(button(
            "welcome-leave-skip",
            t!("onboarding.skip"),
            Look::Quiet,
        ))
        .child(
            div()
                .flex()
                .items_center()
                .gap(theme::s_8())
                .children(
                    step.prev().map(|_| {
                        button("welcome-leave-back", t!("onboarding.back"), Look::Outline)
                    }),
                )
                .child(button("welcome-leave-next", next_label, Look::Primary)),
        )
        .into_any_element()
}

/// The guide's buttons: Next primary, Back standard, Skip quiet.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Look {
    Primary,
    Outline,
    /// Text only, for Skip.
    Quiet,
}

fn button(
    id: &'static str,
    label: std::borrow::Cow<'static, str>,
    look: Look,
) -> gpui::Stateful<gpui::Div> {
    use crate::components::{Button, ButtonVariant};
    let label = SharedString::from(label.into_owned());
    Button::new(id, label.clone())
        .variant(match look {
            Look::Primary => ButtonVariant::Primary,
            Look::Outline => ButtonVariant::Standard,
            Look::Quiet => ButtonVariant::Quiet,
        })
        .into_div()
        .debug_selector(move || id.to_owned())
        .a11y_button(label)
        .key_stop()
}

/// Focus and keyboard state of a tile group.
fn held(group: Group, window: &Window, cx: &App) -> (FocusHandle, panel::Held) {
    let focus = cx
        .try_global::<Guide>()
        .and_then(|g| g.focus.get(group as usize).cloned());
    let focus = focus.unwrap_or_else(|| cx.focus_handle());
    let focused = focus.is_focused(window);
    let keys = focused && window.last_input_was_keyboard();
    (focus, (focused, keys))
}

/// A labelled row of tiles.
fn section(label: std::borrow::Cow<'static, str>, tiles: impl IntoElement) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(theme::s_6())
        .child(
            div()
                .text_size(theme::fs_12())
                .font_weight(theme::FW_STRONG)
                .text_color(theme::text_muted())
                .child(label.into_owned()),
        )
        .child(tiles)
}

/// Picks made in the guide (not a setting yet) as tile clicks and arrow keys.
fn picks<T: Copy + 'static>(options: &[T], pick: impl Fn(T, &mut App) + 'static) -> Vec<OnPick> {
    let pick = Rc::new(pick);
    options
        .iter()
        .map(|&option| -> OnPick {
            let pick = Rc::clone(&pick);
            Rc::new(move |cx: &mut App| pick(option, cx))
        })
        .collect()
}

/// Card wrapper used inside wizard steps to group related choices visually.
fn option_box(content: impl IntoElement) -> gpui::Div {
    div()
        .p(theme::s_12())
        .rounded(theme::r_8())
        .bg(theme::card())
        .border_1()
        .border_color(theme::line())
        .flex()
        .flex_col()
        .gap(theme::s_8())
        .child(content)
}

/// Tab layout tiles: generous side-by-side preview size.
const LAYOUT_TILE: (f32, f32) = (256., 124.);
/// Source tiles: preview width and height.
const SOURCE_TILE: (f32, f32) = (256., 82.);
/// Theme tiles in the guide (four across).
const THEME_TILE: (f32, f32) = (122., 64.);
/// Material and density tiles in the guide.
const MATERIAL_TILE: (f32, f32) = (122., 44.);
const DENSITY_TILE: (f32, f32) = (166., 46.);

fn index_updates_now(cx: &App) -> IndexUpdates {
    cx.try_global::<Guide>()
        .and_then(|g| g.index_updates)
        .unwrap_or_else(|| {
            current(cx).map_or_else(IndexUpdates::default, |s| s.search_index_updates)
        })
}

fn change_index_updates(cx: &mut App, f: impl FnOnce(&mut IndexUpdates)) {
    let mut updates = index_updates_now(cx);
    f(&mut updates);
    guide(cx).index_updates = Some(updates);
    cx.refresh_windows();
}

fn launcher_results_now(cx: &App) -> LauncherResults {
    cx.try_global::<Guide>()
        .and_then(|g| g.launcher_results)
        .unwrap_or_else(|| {
            current(cx).map_or_else(LauncherResults::default, |s| s.launcher_results)
        })
}

fn change_launcher_results(cx: &mut App, f: impl FnOnce(&mut LauncherResults)) {
    let mut results = launcher_results_now(cx);
    f(&mut results);
    guide(cx).launcher_results = Some(results);
    cx.refresh_windows();
}

fn layout_step(window: &Window, cx: &mut Context<Workspace>) -> AnyElement {
    let Some(s) = current(cx) else {
        return div().into_any_element();
    };
    let tiles = live_tiles_sized(
        (
            "welcome-layout",
            Group::Layout,
            t!("onboarding.layout_title"),
        ),
        &[TabLayout::Horizontal, TabLayout::Vertical],
        &[t!("settings.tabs_top"), t!("settings.tabs_side")],
        s.tab_layout,
        LAYOUT_TILE,
        |layout, s| s.tab_layout = layout,
        layout_preview,
        (window, cx),
    );
    let editor_card = option_box(
        div()
            .flex()
            .flex_col()
            .gap(theme::s_8())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::s_12())
                    .child(
                        svg()
                            .path(Icon::Sidebar.path())
                            .size(theme::icon())
                            .text_color(theme::signal())
                            .flex_none(),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(theme::s_2())
                            .child(
                                div()
                                    .font_weight(theme::FW_STRONG)
                                    .child(t!("settings.edit_layout").into_owned()),
                            )
                            .child(
                                div()
                                    .text_size(theme::fs_12())
                                    .text_color(theme::text_muted())
                                    .child(t!("settings.edit_layout_desc").into_owned()),
                            ),
                    )
                    .child(
                        button(
                            "welcome-edit-layout",
                            t!("settings.edit_layout"),
                            Look::Outline,
                        )
                        .on_click(cx.listener(
                            |this, _: &ClickEvent, window, cx| {
                                this.open_layout_editor_from_guide(window, cx);
                            },
                        )),
                    ),
            )
            .child(layout_editor_preview()),
    );
    div()
        .flex()
        .flex_col()
        .gap(theme::s_12())
        .child(tiles)
        .child(editor_card)
        .into_any_element()
}

/// Schematic preview highlighting the dashed, customizable zones along the top bar.
fn layout_editor_preview() -> AnyElement {
    let c = colors();
    let dashed_group = |icons: &[Icon], emphasized: bool| {
        div()
            .px(theme::s_6())
            .py(theme::s_4())
            .rounded(theme::r_4())
            .border_1()
            .border_dashed()
            .border_color(if emphasized {
                theme::signal()
            } else {
                theme::signal_line()
            })
            .bg(theme::signal_wash())
            .flex()
            .items_center()
            .gap(theme::s_4())
            .children(icons.iter().map(|icon| {
                svg()
                    .path(icon.path())
                    .size(theme::icon_sm())
                    .text_color(if emphasized {
                        theme::signal()
                    } else {
                        theme::text()
                    })
            }))
    };
    let address_bar = div()
        .flex_1()
        .min_w_0()
        .h(theme::scaled_px(24.))
        .px(theme::s_8())
        .rounded(theme::r_4())
        .bg(c.paper)
        .border_1()
        .border_color(theme::line())
        .flex()
        .items_center()
        .gap(theme::s_6())
        .child(bar(22., c.faint))
        .child(bar(34., c.ink))
        .child(div().flex_1())
        .child(
            svg()
                .path(Icon::Search.path())
                .size(theme::icon_sm())
                .text_color(theme::text_subtle()),
        );
    let top_toolbar = div()
        .flex()
        .items_center()
        .gap(theme::s_6())
        .child(dashed_group(
            &[Icon::ArrowLeft, Icon::ArrowUp, Icon::Refresh],
            false,
        ))
        .child(address_bar)
        .child(dashed_group(&[Icon::FolderPlus, Icon::Copy], true))
        .child(dashed_group(
            &[Icon::Sort, Icon::Preview, Icon::Split],
            false,
        ));
    let body_context = div()
        .h(theme::scaled_px(28.))
        .flex()
        .gap(theme::s_6())
        .opacity(0.65)
        .child(
            div()
                .w(theme::scaled_px(64.))
                .rounded(theme::r_4())
                .bg(c.paper)
                .p(theme::s_4())
                .flex()
                .flex_col()
                .gap(theme::s_4())
                .child(bar(36., c.faint))
                .child(bar(28., c.faint)),
        )
        .child(paper(c).children((0..2).map(|row| list_row(&[36., 18.], row == 0, c))));
    div()
        .debug_selector(|| "welcome-layout-diagram".to_owned())
        .w_full()
        .p(theme::s_8())
        .rounded(theme::r_8())
        .border_1()
        .border_color(theme::line())
        .bg(c.frame)
        .flex()
        .flex_col()
        .gap(theme::s_6())
        .child(top_toolbar)
        .child(body_context)
        .into_any_element()
}

fn search_step(window: &Window, cx: &Context<Workspace>) -> AnyElement {
    let on = cx
        .try_global::<Guide>()
        .and_then(|g| g.index_at_startup)
        .unwrap_or_else(|| current(cx).is_some_and(|s| s.global_search));
    let updates = index_updates_now(cx);
    let (wide, width, _) = dialog_dimensions(window);
    let custom = selected_industry(cx) == Industry::Custom;
    let split = !custom && wide && width >= theme::scaled_px(800.);
    div()
        .flex()
        .flex_col()
        .gap(theme::s_12())
        .when(custom, |d| d.child(search_industry_box(window, cx)))
        .child(
            div()
                .flex()
                .items_center()
                .gap(theme::s_8())
                .p(theme::s_12())
                .rounded(theme::r_8())
                .border_1()
                .border_color(theme::line())
                .bg(theme::surface())
                .child(
                    svg()
                        .path(Icon::Search.path())
                        .size(theme::icon())
                        .text_color(theme::signal())
                        .flex_none(),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(t!("onboarding.search_example").into_owned()),
                )
                .child(crate::components::Keycap::new(
                    t!("onboarding.search_shortcut").into_owned(),
                )),
        )
        .child(option_box(
            div()
                .flex()
                .flex_col()
                .gap(theme::s_4())
                .child(super::report_page::check_row(
                    "welcome-search-index",
                    t!("settings.index_at_startup"),
                    on,
                    move |cx| {
                        guide(cx).index_at_startup = Some(!on);
                        cx.refresh_windows();
                    },
                ))
                .child(
                    div()
                        .pl(theme::icon() + theme::s_8())
                        .text_size(theme::fs_12())
                        .text_color(theme::text_muted())
                        .child(t!("onboarding.search_index_hint").into_owned()),
                ),
        ))
        .child(
            div()
                .flex()
                .when(!split, gpui::Styled::flex_col)
                .items_start()
                .gap(theme::s_12())
                .when(!custom, |d| {
                    d.child(search_industry_box(window, cx).min_w_0().when_else(
                        split,
                        gpui::Styled::flex_1,
                        gpui::Styled::w_full,
                    ))
                })
                .child(
                    div()
                        .min_w_0()
                        .when_else(split, gpui::Styled::flex_1, gpui::Styled::w_full)
                        .child(search_index_updates_box(window, cx, on, updates)),
                ),
        )
        .into_any_element()
}

fn selected_industry(cx: &App) -> Industry {
    cx.try_global::<Guide>()
        .and_then(|g| g.search_industry)
        .unwrap_or_else(|| Industry::current(cx))
}

#[expect(
    clippy::too_many_lines,
    reason = "keeps the industry picker layout and navigation together"
)]
fn search_industry_box(window: &Window, cx: &Context<Workspace>) -> gpui::Div {
    let industry = selected_industry(cx);
    let (focus, (focused, keyboard)) = held(Group::Industry, window, cx);
    let on_pick = picks(&Industry::ALL, |industry, cx| {
        let current = Industry::current(cx);
        let g = guide(cx);
        let previous = g.search_industry.unwrap_or(current);
        if previous != industry {
            g.industry_motion.switch(previous, industry);
            g.search_industry = Some(industry);
            g.industry_revision = g.industry_revision.wrapping_add(1);
            g.industry_format_bar.close();
            cx.refresh_windows();
        }
    });
    let at = Industry::ALL.iter().position(|value| *value == industry);
    let choices = Industry::ALL
        .into_iter()
        .enumerate()
        .map(|(index, value)| {
            let selected = value == industry;
            let name = value.label();
            let on_pick = Rc::clone(&on_pick[index]);
            div()
                .id(("welcome-industry", index))
                .debug_selector(move || format!("welcome-industry-{index}"))
                .a11y(gpui::Role::RadioButton, name.clone())
                .aria_toggled(crate::a11y::toggled(selected))
                .when(
                    focused && selected,
                    gpui::StatefulInteractiveElement::aria_active_descendant,
                )
                .when(keyboard && selected, |d| d.shadow(theme::focus_ring()))
                .px(theme::s_8())
                .py(theme::s_4())
                .rounded(theme::r_8())
                .border_1()
                .when(selected, |d| {
                    d.border_color(theme::signal()).bg(theme::signal_wash())
                })
                .when(!selected, |d| {
                    d.border_color(theme::line())
                        .hover(|style| style.bg(theme::wash_strong()))
                })
                .cursor_pointer()
                .child(name.into_owned())
                .on_click(move |_, _, cx| on_pick(cx))
                .into_any_element()
        })
        .collect();
    let format_choices = cx.try_global::<Guide>().map(|g| {
        if industry != Industry::Custom {
            return search_formats::preset_preview(
                industry,
                g.industry_revision,
                &g.industry_motion,
            );
        }
        let selected = g
            .search_custom_formats
            .clone()
            .unwrap_or_else(|| search_formats::custom_presets(cx));
        let row = div()
            .relative()
            .flex()
            .flex_col()
            .gap(theme::s_4())
            .child(
                div()
                    .text_color(theme::text_muted())
                    .child(t!("onboarding.custom_format_hint").into_owned()),
            )
            .child(search_formats::custom_chooser(
                &g.industry_format_bar,
                &selected,
                cx,
                change_welcome_formats,
            ));
        if crate::motion::enabled() {
            row.with_animation(
                ("industry-custom", g.industry_revision),
                crate::motion::drawer(),
                |el, t| crate::motion::slide_in(el, t, 0., 5.),
            )
            .into_any_element()
        } else {
            row.into_any_element()
        }
    });
    option_box(
        div()
            .flex()
            .flex_col()
            .gap(theme::s_8())
            .text_size(theme::fs_12())
            .child(
                div()
                    .font_weight(theme::FW_STRONG)
                    .child(t!("onboarding.search_industry").into_owned()),
            )
            .child(
                div()
                    .text_color(theme::text_muted())
                    .child(t!("onboarding.search_industry_hint").into_owned()),
            )
            .child(panel::radio_group_with(
                "welcome-search-industry",
                t!("onboarding.search_industry"),
                &focus,
                on_pick,
                at,
                choices,
            ))
            .children(format_choices),
    )
}

fn change_welcome_formats(
    _: &mut Workspace,
    action: search_formats::Action,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let stored = search_formats::custom_presets(cx);
    let (mut bar, mut selected) = {
        let g = guide(cx);
        (
            std::mem::take(&mut g.industry_format_bar),
            g.search_custom_formats.clone().unwrap_or(stored),
        )
    };
    let change = bar.change(
        &[],
        &mut selected,
        action,
        window,
        cx,
        change_welcome_formats,
    );
    let g = guide(cx);
    g.industry_format_bar = bar;
    if change.filters {
        g.search_custom_formats = Some(selected);
    }
    if change.restore_focus {
        let focus = g.focus[Group::Industry as usize].clone();
        window.focus(&focus, cx);
    }
    cx.refresh_windows();
}

/// Staged index update options: real-time USN monitoring and scheduled rescan cadence.
fn search_index_updates_box(
    window: &Window,
    cx: &App,
    index_on: bool,
    updates: IndexUpdates,
) -> AnyElement {
    let modes = [
        IndexScheduleMode::Calendar,
        IndexScheduleMode::Interval,
        IndexScheduleMode::Never,
    ];
    let labels = [
        t!("settings.index_calendar"),
        t!("settings.index_scheduled"),
        t!("settings.index_never"),
    ];
    let (focus, (focused, keys)) = held(Group::IndexSchedule, window, cx);
    let on_pick = picks(&modes, |mode, cx| {
        change_index_updates(cx, |u| u.schedule = mode);
    });
    let at = modes.iter().position(|m| *m == updates.schedule);
    let choices = modes
        .iter()
        .zip(labels)
        .enumerate()
        .map(|(ix, (&mode, label))| {
            let selected = updates.schedule == mode;
            schedule_choice_item(
                ix,
                label.into_owned(),
                selected,
                (focused && selected, keys && selected),
                Rc::clone(&on_pick[ix]),
            )
        })
        .collect();
    let schedule_group = panel::radio_group_with(
        "welcome-index-schedule",
        t!("settings.index_policy"),
        &focus,
        on_pick,
        at,
        choices,
    );
    option_box(
        div()
            .flex()
            .flex_col()
            .gap(theme::s_8())
            .when(!index_on, |d| d.opacity(0.55))
            .child(
                div()
                    .text_size(theme::fs_12())
                    .font_weight(theme::FW_STRONG)
                    .text_color(theme::text_muted())
                    .child(t!("settings.index_policy_group").into_owned()),
            )
            .child(super::report_page::check_row(
                "welcome-index-monitor",
                t!("settings.index_monitor"),
                updates.realtime,
                |cx| change_index_updates(cx, |u| u.realtime = !u.realtime),
            ))
            .child(
                div()
                    .pl(theme::icon() + theme::s_8())
                    .text_size(theme::fs_12())
                    .text_color(theme::text_muted())
                    .child(t!("settings.index_monitor_desc").into_owned()),
            )
            .child(
                div()
                    .pt(theme::s_4())
                    .flex()
                    .flex_col()
                    .gap(theme::s_6())
                    .child(
                        div()
                            .text_size(theme::fs_12())
                            .text_color(theme::text_muted())
                            .child(t!("settings.index_policy").into_owned()),
                    )
                    .child(schedule_group),
            ),
    )
    .into_any_element()
}

/// Compact selectable radio item for the index schedule mode.
fn schedule_choice_item(
    ix: usize,
    label: String,
    selected: bool,
    (claim, ring): (bool, bool),
    on_pick: OnPick,
) -> AnyElement {
    let spoken = label.clone();
    let item = div()
        .id(("welcome-index-schedule", ix))
        .debug_selector(move || format!("welcome-index-schedule-{ix}"))
        .a11y_lazy(gpui::Role::RadioButton, move || spoken)
        .aria_toggled(crate::a11y::toggled(selected))
        .when(
            claim,
            gpui::StatefulInteractiveElement::aria_active_descendant,
        )
        .w_full()
        .px(theme::s_12())
        .py(theme::s_8())
        .rounded(theme::r_8())
        .border_2()
        .when(selected, |d| {
            d.bg(theme::signal_wash()).border_color(theme::signal())
        })
        .when(!selected, |d| {
            d.bg(theme::surface())
                .border_color(theme::line())
                .hover(|s| s.border_color(theme::line_strong()))
        })
        .cursor_pointer()
        .text_size(theme::fs_12())
        .when(selected, |d| d.font_weight(theme::FW_STRONG))
        .child(label)
        .on_click(move |_, _, cx| on_pick(cx));
    let room = px(4.);
    div()
        .flex_1()
        .min_w(theme::scaled_px(136.))
        .relative()
        .child(item)
        .when(ring, |d| {
            d.child(
                div()
                    .absolute()
                    .top(-room)
                    .left(-room)
                    .right(-room)
                    .bottom(-room)
                    .rounded(theme::r_8() + room)
                    .border_2()
                    .border_color(theme::text()),
            )
        })
        .into_any_element()
}

fn launcher_step(cx: &App) -> AnyElement {
    let Some(settings) = current(cx) else {
        return div().into_any_element();
    };
    let on = cx
        .try_global::<Guide>()
        .and_then(|g| g.launcher_enabled)
        .unwrap_or(settings.launcher_enabled);
    let results = launcher_results_now(cx);
    let shortcut = crate::commands::display(settings.launcher_key());
    div()
        .flex()
        .flex_col()
        .gap(theme::s_8())
        .child(launcher_preview_banner(on, &shortcut))
        .child(option_box(
            div()
                .flex()
                .flex_col()
                .gap(theme::s_4())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(theme::s_8())
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(super::report_page::check_row(
                                    "welcome-launcher-enabled",
                                    t!("launcher.enabled"),
                                    on,
                                    move |cx| {
                                        guide(cx).launcher_enabled = Some(!on);
                                        cx.refresh_windows();
                                    },
                                )),
                        )
                        .child(crate::components::Keycap::new(shortcut.clone())),
                )
                .child(
                    div()
                        .pl(theme::icon() + theme::s_8())
                        .text_size(theme::fs_12())
                        .text_color(theme::text_muted())
                        .child(t!("launcher.enabled_desc").into_owned()),
                )
                .child(super::report_page::check_row(
                    "welcome-launcher-english",
                    t!("launcher.english_input"),
                    results.english_input,
                    |cx| change_launcher_results(cx, |r| r.english_input = !r.english_input),
                ))
                .child(
                    div()
                        .pl(theme::icon() + theme::s_8())
                        .text_size(theme::fs_12())
                        .text_color(theme::text_muted())
                        .child(t!("launcher.english_input_hint").into_owned()),
                ),
        ))
        .child(launcher_sources_box(on, results))
        .into_any_element()
}

/// Spotlight-style mockup and shortcut guide inside the Launcher step.
fn launcher_preview_banner(enabled: bool, shortcut: &str) -> AnyElement {
    let c = colors();
    div()
        .p(theme::s_8())
        .rounded(theme::r_8())
        .border_1()
        .border_color(if enabled {
            theme::signal_line()
        } else {
            theme::line()
        })
        .bg(theme::surface())
        .flex()
        .items_center()
        .gap(theme::s_12())
        .when(!enabled, |d| d.opacity(0.6))
        .child(
            div()
                .w(px(196.))
                .h(px(74.))
                .flex_none()
                .p(px(6.))
                .rounded(theme::r_8())
                .border_1()
                .border_color(if enabled { c.accent } else { theme::line() })
                .bg(c.paper)
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .pb(px(4.))
                        .border_b_1()
                        .border_color(theme::line())
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            svg()
                                .path(Icon::Bolt.path())
                                .size(px(11.))
                                .text_color(c.accent),
                        )
                        .child(bar(68., c.ink))
                        .child(div().flex_1())
                        .child(crate::components::Keycap::new(shortcut.to_owned())),
                )
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .gap(px(3.))
                                .child(list_row(&[44.], true, c))
                                .child(list_row(&[36.], false, c))
                                .child(list_row(&[40.], false, c)),
                        )
                        .child(
                            div()
                                .w(px(52.))
                                .p(px(4.))
                                .rounded(px(4.))
                                .bg(c.frame)
                                .flex()
                                .flex_col()
                                .items_center()
                                .justify_center()
                                .gap(px(4.))
                                .child(div().size(px(18.)).rounded(px(4.)).bg(c.accent))
                                .child(bar(28., c.ink)),
                        ),
                ),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(theme::fs_12())
                .text_color(theme::text_muted())
                .child(t!("onboarding.launcher_use", shortcut = shortcut).into_owned()),
        )
        .into_any_element()
}

/// Interactive 2x2 grid letting first-time users choose which result types appear in the Launcher.
fn launcher_sources_box(enabled: bool, results: LauncherResults) -> AnyElement {
    let row = |a: AnyElement, b: AnyElement| div().flex().gap(theme::s_8()).child(a).child(b);
    option_box(
        div()
            .flex()
            .flex_col()
            .gap(theme::s_6())
            .when(!enabled, |d| d.opacity(0.55))
            .child(
                div()
                    .text_size(theme::fs_12())
                    .font_weight(theme::FW_STRONG)
                    .text_color(theme::text_muted())
                    .child(t!("launcher.sources").into_owned()),
            )
            .child(row(
                launcher_source_item(
                    "welcome-launcher-src-files",
                    Icon::FileExt,
                    t!("settings.files").into_owned(),
                    t!("launcher.file_hint").into_owned(),
                    results.files,
                    |cx| change_launcher_results(cx, |r| r.files = !r.files),
                ),
                launcher_source_item(
                    "welcome-launcher-src-apps",
                    Icon::WindowStart,
                    t!("launcher.app").into_owned(),
                    t!("launcher.shortcut").into_owned(),
                    results.apps,
                    |cx| change_launcher_results(cx, |r| r.apps = !r.apps),
                ),
            ))
            .child(row(
                launcher_source_item(
                    "welcome-launcher-src-settings",
                    Icon::Settings,
                    t!("launcher.settings").into_owned(),
                    t!("launcher.tools_hint").into_owned(),
                    results.settings,
                    |cx| change_launcher_results(cx, |r| r.settings = !r.settings),
                ),
                launcher_source_item(
                    "welcome-launcher-src-actions",
                    Icon::Power,
                    t!("launcher.actions").into_owned(),
                    t!("launcher.action_hint").into_owned(),
                    results.actions,
                    |cx| change_launcher_results(cx, |r| r.actions = !r.actions),
                ),
            )),
    )
    .into_any_element()
}

/// Selectable source box for the Launcher onboarding step.
fn launcher_source_item(
    id: &'static str,
    icon: Icon,
    title: String,
    desc: String,
    active: bool,
    on_toggle: impl Fn(&mut App) + 'static,
) -> AnyElement {
    let spoken = title.clone();
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .a11y_lazy(gpui::Role::CheckBox, move || spoken)
        .aria_toggled(crate::a11y::toggled(active))
        .flex_1()
        .min_w_0()
        .p(theme::s_6())
        .rounded(theme::r_8())
        .border_1()
        .when(active, |d| {
            d.bg(theme::signal_wash())
                .border_color(theme::signal_line())
        })
        .when(!active, |d| {
            d.bg(theme::surface())
                .border_color(theme::line())
                .hover(|s| s.border_color(theme::line_strong()))
        })
        .cursor_pointer()
        .flex()
        .items_start()
        .gap(theme::s_8())
        .child(
            svg()
                .path(icon.path())
                .flex_none()
                .mt(theme::s_2())
                .size(theme::icon())
                .text_color(if active {
                    theme::signal()
                } else {
                    theme::text_muted()
                }),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(theme::s_2())
                .child(
                    div()
                        .text_size(theme::fs_12())
                        .when(active, |d| d.font_weight(theme::FW_STRONG))
                        .truncate()
                        .child(title),
                )
                .child(
                    div()
                        .text_size(theme::fs_11())
                        .text_color(theme::text_muted())
                        .truncate()
                        .child(desc),
                ),
        )
        .on_click(move |_, _, cx| on_toggle(cx))
        .into_any_element()
}

fn source_step(window: &Window, cx: &App) -> AnyElement {
    let picked = cx.try_global::<Guide>().and_then(|g| g.source);
    let (focus, (focused, keys)) = held(Group::Source, window, cx);
    let options = Source::ALL;
    let on_pick = picks(&options, |source, cx| {
        guide(cx).source = Some(source);
        cx.refresh_windows();
    });
    let tiles = options
        .iter()
        .enumerate()
        .map(|(ix, &source)| {
            let selected = picked == Some(source);
            panel::tile_with(
                ("welcome-source", ix),
                source.label().into_owned(),
                selected,
                SOURCE_TILE,
                source_preview(source, SOURCE_TILE).into_any_element(),
                (focused && selected, keys && selected),
                Rc::clone(&on_pick[ix]),
            )
        })
        .collect();
    let at = picked.and_then(|p| options.iter().position(|s| *s == p));
    let group = panel::radio_group_with(
        "welcome-sources",
        t!("onboarding.source_title"),
        &focus,
        on_pick,
        at,
        tiles,
    );
    div()
        .flex()
        .flex_col()
        .gap(theme::s_12())
        .child(group)
        .children(current(cx).map(|settings| preset_preview(picked, settings)))
        .into_any_element()
}

/// Illustrates the current file view and the result of applying the previewed preset.
fn preset_preview(picked: Option<Source>, settings: &Settings) -> AnyElement {
    let source = picked.unwrap_or(Source::Explorer);
    let items = source.changes(settings);
    let mut preview = settings.clone();
    source.apply(&mut preview);
    div()
        .id("welcome-changes")
        .debug_selector(|| "welcome-changes".to_owned())
        .flex()
        .flex_col()
        .gap(theme::s_8())
        .text_size(theme::fs_12())
        .child(
            div()
                .flex()
                .gap(theme::s_8())
                .child(preset_sample(
                    "welcome-preset-before",
                    t!("onboarding.preview_current").into_owned(),
                    settings,
                ))
                .child(preset_sample(
                    "welcome-preset-after",
                    t!("onboarding.preview_preset", name = source.label()).into_owned(),
                    &preview,
                )),
        )
        .when(!items.is_empty(), |d| {
            d.child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(theme::s_4())
                    .children(items.into_iter().map(|item| {
                        div()
                            .flex()
                            .flex_wrap()
                            .min_w_0()
                            .gap(theme::s_4())
                            .px(theme::s_8())
                            .py(theme::s_2())
                            .rounded(theme::r_4())
                            .bg(theme::signal_wash())
                            .child(
                                div()
                                    .text_color(theme::text_muted())
                                    .child(item.name().into_owned()),
                            )
                            .child(
                                div()
                                    .font_weight(theme::FW_STRONG)
                                    .child(item.value().into_owned()),
                            )
                    })),
            )
        })
        .when(picked.is_none(), |d| {
            d.child(
                div()
                    .text_color(theme::text_muted())
                    .child(t!("onboarding.pick_hint").into_owned()),
            )
        })
        .into_any_element()
}

/// A short sample directory using the view, folder order and extension display of a preset.
#[expect(
    clippy::too_many_lines,
    reason = "draws sample headers and rows from the same column definitions"
)]
fn preset_sample(id: &'static str, title: String, settings: &Settings) -> gpui::Div {
    use crate::explorer::ViewMode;
    use crate::settings::FolderOrder;

    let layout = settings.default_view;
    let c = colors();
    let mut entries = [
        (
            Icon::Folder,
            t!("place.documents").into_owned(),
            "",
            "",
            "D",
            t!("filter.type_folder"),
        ),
        (
            Icon::FtDoc,
            "Budget".to_owned(),
            "txt",
            "4 KB",
            "A",
            t!("filter.type_document"),
        ),
        (
            Icon::FtImage,
            "Photo".to_owned(),
            "png",
            "2 MB",
            "A",
            t!("filter.type_image"),
        ),
    ];
    if settings.folders == FolderOrder::Mixed {
        entries.swap(0, 1);
    }
    if settings.sort_descending {
        let sorted = if settings.folders == FolderOrder::AlwaysFirst {
            &mut entries[1..]
        } else {
            &mut entries[..]
        };
        sorted.reverse();
    }
    let details = layout == ViewMode::Details;
    let columns = [
        (settings.show_extension, t!("col.extension")),
        (settings.show_attributes, t!("col.attributes")),
        (settings.show_type, t!("col.type")),
        (settings.show_size, t!("col.size")),
    ];
    let cell = |value: String| {
        div()
            .w(theme::scaled_px(49.))
            .flex_none()
            .truncate()
            .text_size(theme::fs_11())
            .text_color(theme::text_muted())
            .child(value)
    };
    let sample = paper(c)
        .h(theme::scaled_px(78.))
        .overflow_hidden()
        .when(details, |d| {
            d.child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::s_4())
                    .font_weight(theme::FW_STRONG)
                    .border_b_1()
                    .border_color(theme::line())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(t!("col.name").into_owned()),
                    )
                    .children(
                        columns
                            .iter()
                            .filter(|(show, _)| *show)
                            .map(|(_, label)| cell(label.to_string())),
                    ),
            )
        })
        .when(layout == ViewMode::Icons, |d| d.flex_row().items_start())
        .children(entries.into_iter().map(
            |(icon, mut name, extension, size, attributes, kind)| {
                if settings.show_extensions && !extension.is_empty() {
                    name.push('.');
                    name.push_str(extension);
                }
                div()
                    .flex()
                    .items_center()
                    .min_w_0()
                    .gap(theme::s_4())
                    .when(layout == ViewMode::Icons, |d| {
                        d.flex_col().flex_1().text_center()
                    })
                    .when(
                        icon == Icon::Folder && settings.folders == FolderOrder::AlwaysFirst,
                        |d| d.rounded(theme::r_4()).bg(theme::signal_wash()),
                    )
                    .child(
                        svg()
                            .path(icon.path())
                            .size(if layout == ViewMode::Icons {
                                theme::s_24()
                            } else {
                                theme::icon_sm()
                            })
                            .flex_none()
                            .text_color(if icon == Icon::Folder {
                                c.accent
                            } else {
                                c.ink
                            }),
                    )
                    .child(
                        div()
                            .when(details, gpui::Styled::flex_1)
                            .min_w_0()
                            .truncate()
                            .child(name),
                    )
                    .when(details, |d| {
                        d.children(
                            columns
                                .iter()
                                .zip([extension, attributes, kind.as_ref(), size])
                                .filter(|((show, _), _)| *show)
                                .map(|(_, value)| cell(value.to_owned())),
                        )
                    })
            },
        ));
    option_box(
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap(theme::s_4())
            .child(div().font_weight(theme::FW_STRONG).child(title))
            .child(
                div()
                    .p(theme::s_4())
                    .rounded(theme::r_4())
                    .bg(c.frame)
                    .child(sample),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(theme::s_4())
                    .text_color(theme::text_muted())
                    .child(Item::View(layout).value().into_owned())
                    .child(Item::Folders(settings.folders).value().into_owned()),
            ),
    )
    .debug_selector(move || id.to_owned())
    .flex_1()
    .min_w_0()
}

fn look_step(window: &Window, cx: &App) -> AnyElement {
    let Some(s) = current(cx) else {
        return div().into_any_element();
    };
    let (theme_focus, theme_held) = held(Group::Theme, window, cx);
    let (accent_focus, accent_held) = held(Group::Accent, window, cx);
    let mut body = div()
        .flex()
        .flex_col()
        .gap(theme::s_12())
        .child(section(
            t!("settings.theme"),
            panel::theme_tiles(s, &theme_focus, theme_held, THEME_TILE),
        ))
        .child(section(
            t!("settings.accent"),
            panel::accent_swatches(s, &accent_focus, accent_held),
        ));
    if theme::mica_available() {
        let options = [
            Material::Mica,
            Material::MicaAlt,
            Material::Acrylic,
            Material::Solid,
        ];
        let labels = [
            t!("material.mica"),
            t!("material.mica_alt"),
            t!("material.acrylic"),
            t!("material.solid"),
        ];
        body = body.child(section(
            t!("settings.material"),
            live_tiles_sized(
                ("welcome-material", Group::Material, t!("settings.material")),
                &options,
                &labels,
                s.material,
                MATERIAL_TILE,
                |m, s| s.material = m,
                material_preview,
                (window, cx),
            ),
        ));
    }
    let options = [Density::Compact, Density::Standard, Density::Comfortable];
    let labels = [
        t!("density.compact"),
        t!("density.standard"),
        t!("density.comfortable"),
    ];
    body.child(section(
        t!("settings.list_density"),
        live_tiles_sized(
            (
                "welcome-density",
                Group::Density,
                t!("settings.list_density"),
            ),
            &options,
            &labels,
            s.density,
            DENSITY_TILE,
            |d, s| s.density = d,
            density_preview,
            (window, cx),
        ),
    ))
    .into_any_element()
}

/// Tiles of a setting that applies as it is picked, sized with `tile_size`.
fn live_tiles_sized<T: Copy + PartialEq + 'static>(
    (id, group, label): (&'static str, Group, std::borrow::Cow<'static, str>),
    options: &[T],
    labels: &[std::borrow::Cow<'static, str>],
    current: T,
    tile_size: (f32, f32),
    write: fn(T, &mut Settings),
    preview: fn(T, (f32, f32)) -> gpui::Div,
    (window, cx): (&Window, &App),
) -> AnyElement {
    let (focus, (focused, keys)) = held(group, window, cx);
    let on_pick = picks(options, move |value, cx| set(cx, |s| write(value, s)));
    let tiles = options
        .iter()
        .zip(labels)
        .enumerate()
        .map(|(ix, (&value, label))| {
            let selected = value == current;
            panel::tile_with(
                (id, ix),
                label.to_string(),
                selected,
                tile_size,
                preview(value, tile_size).into_any_element(),
                (focused && selected, keys && selected),
                Rc::clone(&on_pick[ix]),
            )
        })
        .collect();
    let at = options.iter().position(|v| *v == current);
    panel::radio_group_with(id, label, &focus, on_pick, at, tiles).into_any_element()
}

fn connect_step(window: &Window, cx: &App) -> AnyElement {
    let connect = connect_now(cx);
    let (focus, (focused, keys)) = held(Group::Takeover, window, cx);
    let options = Takeover::ALL;
    let on_pick = picks(&options, |takeover, cx| {
        change_connect(cx, |c| c.takeover = takeover);
    });
    let rows = options
        .iter()
        .enumerate()
        .map(|(ix, &takeover)| {
            let selected = connect.takeover == takeover;
            option_row(
                ix,
                takeover,
                selected,
                (focused && selected, keys && selected),
                Rc::clone(&on_pick[ix]),
            )
        })
        .collect();
    let at = options.iter().position(|t| *t == connect.takeover);
    let group = panel::radio_group_with(
        "welcome-takeover",
        t!("onboarding.connect_title"),
        &focus,
        on_pick,
        at,
        rows,
    );
    let note = if connect.takeover.needs_background() {
        t!("onboarding.registry_note")
    } else {
        t!("onboarding.registry_none")
    };
    div()
        .flex()
        .flex_col()
        .gap(theme::s_8())
        .child(group)
        .child(
            div()
                .px(theme::s_12())
                .py(theme::s_8())
                .rounded(theme::r_8())
                .bg(theme::surface())
                .border_1()
                .border_color(theme::line())
                .flex()
                .items_start()
                .gap(theme::s_8())
                .text_size(theme::fs_12())
                .text_color(theme::text_muted())
                .child(
                    svg()
                        .path(Icon::Info.path())
                        .flex_none()
                        .mt(theme::s_2())
                        .size(theme::icon_sm())
                        .text_color(theme::signal()),
                )
                .child(div().flex_1().min_w_0().child(note.into_owned())),
        )
        .child(connect_checks(connect))
        .into_any_element()
}

/// Keep running, the Start menu shortcut and starting with Windows.
fn connect_checks(connect: Connect) -> AnyElement {
    let needed = connect.takeover.needs_background();
    let mut list = div()
        .flex()
        .flex_col()
        .gap(theme::s_4())
        .child(super::report_page::check_row(
            "welcome-keep-running",
            t!("settings.keep_running"),
            connect.background(),
            move |cx| {
                // Opening folders in Iris needs it running: the box stays ticked.
                if !needed {
                    change_connect(cx, |c| c.keep_running = !c.keep_running);
                }
            },
        ))
        .when(needed, |d| {
            d.child(
                div()
                    .pl(theme::icon() + theme::s_8())
                    .text_size(theme::fs_12())
                    .text_color(theme::text_subtle())
                    .child(t!("onboarding.background_needed").into_owned()),
            )
        });
    if let Some(start_menu) = connect.start_menu {
        list = list.child(super::report_page::check_row(
            "welcome-start-menu",
            t!("settings.start_menu"),
            start_menu,
            |cx| {
                change_connect(cx, |c| c.start_menu = c.start_menu.map(|on| !on));
            },
        ));
    }
    list = list
        .child(super::report_page::check_row(
            "welcome-autostart",
            t!("settings.autostart"),
            connect.autostart,
            |cx| change_connect(cx, |c| c.autostart = !c.autostart),
        ))
        .child(
            div()
                .text_size(theme::fs_12())
                .text_color(theme::text_subtle())
                .child(t!("welcome.later_hint").into_owned()),
        );
    option_box(list).into_any_element()
}

/// A folder handling choice: a small picture, its name and what it does, the whole row picked
/// like a tile (accent border).
fn option_row(
    ix: usize,
    takeover: Takeover,
    selected: bool,
    (claim, ring): (bool, bool),
    on_pick: OnPick,
) -> AnyElement {
    let (title, desc) = match takeover {
        Takeover::Off => (
            t!("onboarding.takeover_off"),
            t!("onboarding.takeover_off_desc"),
        ),
        Takeover::Folders => (
            t!("settings.takeover"),
            t!("onboarding.takeover_folders_desc"),
        ),
        Takeover::FoldersAndWinE => (
            t!("onboarding.takeover_all"),
            t!("onboarding.takeover_all_desc"),
        ),
    };
    let label = title.to_string();
    let row = div()
        .id(("welcome-takeover", ix))
        .debug_selector(move || format!("welcome-takeover-{ix}"))
        .a11y_lazy(gpui::Role::RadioButton, move || label)
        .aria_toggled(crate::a11y::toggled(selected))
        .when(
            claim,
            gpui::StatefulInteractiveElement::aria_active_descendant,
        )
        .w_full()
        .px(theme::s_8())
        .py(theme::s_6())
        .flex()
        .items_center()
        .gap(theme::s_12())
        .rounded(theme::r_8())
        .border_2()
        .cursor_pointer()
        .when(selected, |d| {
            d.bg(theme::signal_wash()).border_color(theme::signal())
        })
        .when(!selected, |d| {
            d.bg(theme::card())
                .border_color(theme::line())
                .hover(|s| s.border_color(theme::line_strong()))
        })
        .child(
            div()
                .w(px(88.))
                .h(px(44.))
                .flex_none()
                .rounded(theme::r_4())
                .overflow_hidden()
                .child(takeover_preview(takeover, (88., 44.))),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(theme::s_2())
                .child(
                    div()
                        .when(selected, |d| d.font_weight(theme::FW_STRONG))
                        .child(title.into_owned()),
                )
                .child(
                    div()
                        .text_size(theme::fs_12())
                        .text_color(theme::text_muted())
                        // At most two lines, whatever the language.
                        .line_clamp(2)
                        .child(desc.into_owned()),
                ),
        )
        .on_click(move |_, _, cx| on_pick(cx));
    // The keyboard ring, as on the tiles in Settings: outside the row, taking no room.
    let room = px(4.);
    div()
        .w_full()
        .relative()
        .child(row)
        .when(ring, |d| {
            d.child(
                div()
                    .absolute()
                    .top(-room)
                    .left(-room)
                    .right(-room)
                    .bottom(-room)
                    .rounded(theme::r_8() + room)
                    .border_2()
                    .border_color(theme::text()),
            )
        })
        .into_any_element()
}

fn pins_step(cx: &App) -> AnyElement {
    let pins = cx
        .try_global::<Guide>()
        .map_or(Pins::NotRead, |g| g.pins.clone());
    let note = |id: &'static str, text: std::borrow::Cow<'static, str>| {
        option_box(
            div()
                .id(id)
                .debug_selector(move || id.to_owned())
                .text_color(theme::text_muted())
                .child(text.into_owned()),
        )
        .into_any_element()
    };
    match pins {
        Pins::NotRead | Pins::Reading => {
            note("welcome-pins-reading", t!("onboarding.pins_reading"))
        }
        Pins::Failed => note("welcome-pins-failed", t!("onboarding.pins_failed")),
        Pins::Read(list) if list.is_empty() => {
            note("welcome-pins-none", t!("onboarding.pins_none"))
        }
        Pins::Read(list) => div()
            .flex()
            .flex_col()
            .gap(theme::s_8())
            .children(
                list.into_iter()
                    .enumerate()
                    .map(|(ix, (path, on))| pin_row(ix, &path, on)),
            )
            .into_any_element(),
    }
}

/// A pinned folder with its box: name, and the path below.
fn pin_row(ix: usize, path: &std::path::Path, on: bool) -> AnyElement {
    let name = path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    let label = name.clone();
    div()
        .id(("welcome-pin", ix))
        .debug_selector(move || format!("welcome-pin-{ix}"))
        .a11y_lazy(gpui::Role::CheckBox, move || label)
        .key_stop()
        .aria_toggled(crate::a11y::toggled(on))
        .flex()
        .items_center()
        .gap(theme::s_8())
        .px(theme::s_12())
        .py(theme::s_8())
        .rounded(theme::r_8())
        .border_1()
        .when(on, |d| {
            d.bg(theme::signal_wash())
                .border_color(theme::signal_line())
        })
        .when(!on, |d| {
            d.bg(theme::card())
                .border_color(theme::line())
                .hover(|s| s.border_color(theme::line_strong()))
        })
        .cursor_pointer()
        .child(
            div()
                .size(theme::icon())
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .rounded(theme::r_4())
                .border_1()
                .when(on, |d| {
                    d.bg(theme::signal()).border_color(theme::signal()).child(
                        svg()
                            .path(Icon::Check.path())
                            .size(theme::icon_sm())
                            .text_color(theme::on_signal()),
                    )
                })
                .when(!on, |d| d.border_color(theme::line_strong())),
        )
        .child(
            svg()
                .path(Icon::Folder.path())
                .flex_none()
                .size(theme::icon())
                .text_color(theme::text_muted()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(div().truncate().child(name))
                .child(
                    div()
                        .truncate()
                        .text_size(theme::fs_12())
                        .text_color(theme::text_muted())
                        .child(path.display().to_string()),
                ),
        )
        .on_click(move |_, _, cx| {
            if let Pins::Read(list) = &mut guide(cx).pins
                && let Some(row) = list.get_mut(ix)
            {
                row.1 = !row.1;
            }
            cx.refresh_windows();
        })
        .into_any_element()
}

/// Whether What's new after an update offers the guide: only the first time (it is recorded
/// here), and not to someone who has been through it.
pub(super) fn offer_once(cx: &mut App) -> bool {
    let offer = current(cx).is_some_and(|s| !s.onboarding_done && !s.onboarding_offered);
    if offer {
        set(cx, |s| s.onboarding_offered = true);
    }
    offer
}

/// The What's new entry for someone who updated and hasn't been through the guide, or `None`.
/// The focus goes back to `page` when the guide closes (the entry is gone by then).
pub(super) fn whats_new_entry(page: FocusHandle, cx: &App) -> Option<AnyElement> {
    if current(cx).is_none_or(|s| s.onboarding_done) {
        return None;
    }
    Some(
        div()
            .id("whats-new-guide")
            .debug_selector(|| "whats-new-guide".to_owned())
            .p(theme::s_16())
            .flex()
            .items_center()
            .gap(theme::s_12())
            .rounded(theme::r_8())
            .border_1()
            .border_color(theme::signal_line())
            .bg(theme::signal_wash())
            .child(
                svg()
                    .path(Icon::Bolt.path())
                    .flex_none()
                    .size(theme::icon())
                    .text_color(theme::signal()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(theme::s_2())
                    .child(
                        div()
                            .font_weight(theme::FW_STRONG)
                            .child(t!("onboarding.whats_new_title").into_owned()),
                    )
                    .child(
                        div()
                            .text_size(theme::fs_12())
                            .text_color(theme::text_muted())
                            .child(t!("onboarding.whats_new_body").into_owned()),
                    ),
            )
            .child(
                button(
                    "whats-new-guide-open",
                    t!("onboarding.whats_new_open"),
                    Look::Primary,
                )
                .on_click(move |_, window, cx| open_guide(Some(page.clone()), window, cx)),
            )
            .into_any_element(),
    )
}

// --- Mini previews, drawn in the current theme ---

/// The colors previews are drawn in.
fn colors() -> TileLook {
    TileLook::current((theme::frame_solid(), theme::surface()), theme::signal())
}

/// A rounded line standing for text.
fn bar(width: f32, color: gpui::Rgba) -> gpui::Div {
    div()
        .h(px(3.))
        .w(px(width))
        .flex_none()
        .rounded(theme::R_FULL)
        .bg(color)
}

/// A list row: a small icon and text lines of `widths` (the first is the name).
fn list_row(widths: &[f32], selected: bool, c: TileLook) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(4.))
        .px(px(2.))
        .py(px(1.))
        .rounded(px(2.))
        .when(selected, |d| d.bg(gpui::Rgba { a: 0.2, ..c.accent }))
        .child(div().size(px(4.)).flex_none().rounded(px(1.)).bg(c.faint))
        .children(
            widths
                .iter()
                .enumerate()
                .map(|(ix, &w)| bar(w, if ix == 0 && selected { c.ink } else { c.faint })),
        )
}

/// A tab strip: one active tab (paper colored) and another.
fn tab_strip(c: TileLook) -> gpui::Div {
    div()
        .h(px(9.))
        .flex_none()
        .flex()
        .items_end()
        .gap(px(3.))
        .child(
            div()
                .w(px(36.))
                .h(px(8.))
                .rounded(px(2.))
                .bg(c.paper)
                .flex()
                .items_center()
                .px(px(3.))
                .child(bar(18., c.ink)),
        )
        .child(
            div()
                .w(px(30.))
                .h(px(8.))
                .flex()
                .items_center()
                .px(px(3.))
                .child(bar(16., c.faint)),
        )
}

/// Rows in a paper area.
fn paper(c: TileLook) -> gpui::Div {
    div()
        .flex_1()
        .min_w_0()
        .p(px(4.))
        .flex()
        .flex_col()
        .gap(px(3.))
        .overflow_hidden()
        .rounded(px(3.))
        .bg(c.paper)
}

fn layout_preview(layout: TabLayout, (width, height): (f32, f32)) -> gpui::Div {
    let c = colors();
    let address_and_files = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(3.))
        .child(div().h(px(5.)).rounded(px(2.)).bg(c.paper))
        .child(paper(c).children((0..2).map(|row| list_row(&[24., 10.], row == 0, c))));
    let frame = div()
        .w(px(width))
        .h(px(height))
        .p(px(4.))
        .flex()
        .gap(px(4.))
        .bg(c.frame);
    match layout {
        TabLayout::Horizontal => frame
            .flex_col()
            .child(tab_strip(c))
            .child(address_and_files),
        TabLayout::Vertical => frame
            .child(
                div()
                    .w(px(34.))
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .children((0..3).map(|row| list_row(&[16.], row == 0, c))),
            )
            .child(address_and_files),
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "keeps the four preset diagrams beside one another"
)]
fn source_preview(source: Source, (width, height): (f32, f32)) -> gpui::Div {
    let c = colors();
    let frame = div()
        .w(px(width))
        .h(px(height))
        .flex_none()
        .p(px(6.))
        .flex()
        .flex_col()
        .gap(px(3.))
        .bg(c.frame)
        .overflow_hidden();
    let details = |widths: &[f32]| {
        paper(c)
            .child(
                div()
                    .flex()
                    .gap(px(4.))
                    .pb(px(1.))
                    .border_b_1()
                    .border_color(theme::line())
                    .children(widths.iter().map(|&w| bar(w * 0.7, c.faint))),
            )
            .children((0..4).map(|row| list_row(widths, row == 1, c)))
    };
    match source {
        // A breadcrumb field above the places and file list.
        Source::Explorer => frame
            .child(tab_strip(c))
            .child(
                div()
                    .h(px(11.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .px(px(4.))
                    .rounded(px(3.))
                    .bg(c.paper)
                    .child(
                        svg()
                            .path(Icon::KfHome.path())
                            .size(px(7.))
                            .text_color(c.accent),
                    )
                    .child(bar(24., c.ink))
                    .child(
                        svg()
                            .path(Icon::ChevronRight.path())
                            .size(px(6.))
                            .text_color(c.faint),
                    )
                    .child(bar(36., c.faint)),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .gap(px(5.))
                    .child(nav_pane(c))
                    .child(details(&[46., 22., 16.])),
            ),
        // Two panels, each with its tabs and columns, the function key bar below.
        Source::Commander => {
            let panel = || {
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(tab_strip(c))
                    .child(details(&[22., 8., 10., 12.]))
            };
            frame
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .gap(px(4.))
                        .child(panel())
                        .child(panel()),
                )
                .child(
                    div().h(px(5.)).flex_none().flex().gap(px(2.)).children(
                        (0..7).map(|_| div().flex_1().h_full().rounded(px(1.)).bg(c.paper)),
                    ),
                )
        }
        // Put the folder tree up front and distinguish folders from the rest of the list.
        Source::Opus => frame.child(
            div()
                .flex_1()
                .flex()
                .gap(px(5.))
                .child(
                    paper(c)
                        .w(px(57.))
                        .flex_none()
                        .child(list_row(&[24.], false, c))
                        .child(
                            div()
                                .ml(px(5.))
                                .pl(px(3.))
                                .border_l_1()
                                .border_color(theme::line())
                                .child(list_row(&[26.], true, c))
                                .child(list_row(&[14.], false, c))
                                .child(list_row(&[21.], false, c)),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .child(tab_strip(c))
                        .child(details(&[42., 20., 18.])),
                ),
        ),
        // Window buttons, the sidebar, and icons.
        Source::Finder => {
            frame
                .child(div().flex().gap(px(3.)).children(
                    (0..3).map(|_| div().size(px(5.)).rounded(theme::R_FULL).bg(c.faint)),
                ))
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .gap(px(5.))
                        .child(nav_pane(c))
                        .child(icon_grid(c)),
                )
        }
    }
}

/// A flat list of places.
fn nav_pane(c: TileLook) -> gpui::Div {
    div()
        .w(px(32.))
        .flex_none()
        .pt(px(2.))
        .flex()
        .flex_col()
        .gap(px(5.))
        .children([24., 18., 22., 16.].map(|w| bar(w, c.faint)))
}

/// Large icons: folders with a name under each, one selected.
fn icon_grid(c: TileLook) -> gpui::Div {
    paper(c).child(
        div()
            .flex()
            .flex_wrap()
            .gap(px(6.))
            .children((0..8).map(|ix| {
                let selected = ix == 1;
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(2.))
                    .p(px(1.))
                    .rounded(px(2.))
                    .when(selected, |d| d.bg(gpui::Rgba { a: 0.2, ..c.accent }))
                    .child(div().w(px(16.)).h(px(12.)).rounded(px(2.)).bg(c.faint))
                    .child(bar(12., if selected { c.ink } else { c.faint }))
            })),
    )
}

fn density_preview(density: Density, (width, height): (f32, f32)) -> gpui::Div {
    let c = colors();
    let (rows, gap) = match density {
        Density::Compact => (6, 2.),
        Density::Standard => (4, 5.),
        Density::Comfortable => (3, 8.),
    };
    div()
        .w(px(width))
        .h(px(height))
        .flex_none()
        .p(px(6.))
        .flex()
        .bg(c.frame)
        .child(
            paper(c)
                .gap(px(gap))
                .children((0..rows).map(|row| list_row(&[44., 18.], row == 1, c))),
        )
}

fn material_preview(material: Material, (width, height): (f32, f32)) -> gpui::Div {
    let c = colors();
    // The desktop behind the window, which Mica lets through blurred, Mica Alt with more of
    // the accent, Solid not at all.
    let desktop = gpui::linear_gradient(
        135.,
        gpui::linear_color_stop(c.accent, 0.),
        gpui::linear_color_stop(theme::text_disabled(), 1.),
    );
    let frame_alpha = match material {
        Material::Mica => 0.72,
        Material::MicaAlt => 0.84,
        // The window shows more of what is behind it than with Mica.
        Material::Acrylic => 0.6,
        Material::Solid => 1.,
    };
    let frame = match material {
        Material::MicaAlt => theme::blend(c.frame, c.accent, 0.12),
        _ => c.frame,
    };
    div()
        .w(px(width))
        .h(px(height))
        .flex_none()
        .relative()
        .bg(desktop)
        .child(
            div()
                .absolute()
                .inset_0()
                .p(px(6.))
                .flex()
                .gap(px(6.))
                .bg(gpui::Rgba {
                    a: frame_alpha,
                    ..frame
                })
                .child(nav_pane(c).w(px(28.)))
                .child(
                    paper(c)
                        .child(list_row(&[40.], true, c))
                        .child(list_row(&[32.], false, c)),
                ),
        )
}

/// File Explorer alone; a folder opening in Iris; Win+E opening Iris.
fn takeover_preview(takeover: Takeover, (width, height): (f32, f32)) -> gpui::Div {
    let c = colors();
    let glyph = |icon: Icon| {
        svg()
            .path(icon.path())
            .flex_none()
            .size(px(16.))
            .text_color(c.ink)
    };
    let arrow = svg()
        .path(Icon::ArrowRight.path())
        .flex_none()
        .size(px(10.))
        .text_color(c.accent);
    // A small Iris window: frame, paper and a selected row.
    let arke = div()
        .w(px(26.))
        .h(px(20.))
        .flex_none()
        .p(px(2.))
        .flex()
        .rounded(px(3.))
        .border_1()
        .border_color(c.accent)
        .bg(c.frame)
        .child(
            paper(c)
                .p(px(2.))
                .child(bar(12., c.accent))
                .child(bar(9., c.faint)),
        );
    let base = div()
        .w(px(width))
        .h(px(height))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(4.))
        .bg(c.frame);
    match takeover {
        Takeover::Off => base.child(glyph(Icon::Explorer)),
        Takeover::Folders => base.child(glyph(Icon::Folder)).child(arrow).child(arke),
        Takeover::FoldersAndWinE => base
            .child(
                div()
                    .px(px(3.))
                    .py(px(1.))
                    .rounded(px(3.))
                    .border_1()
                    .border_color(c.ink)
                    .text_size(theme::fs_11())
                    .text_color(c.ink)
                    // A key name, the same in every language.
                    .child("Win+E"),
            )
            .child(arrow)
            .child(arke),
    }
}

#[cfg(test)]
impl SettingsStore {
    /// Pretends this is a first run (tests).
    pub(crate) fn set_first_run_for_test(&mut self, first_run: bool) {
        self.first_run = first_run;
        self.loaded = true;
    }
}
