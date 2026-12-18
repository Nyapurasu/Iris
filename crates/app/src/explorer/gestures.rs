//! File-pane gestures: touchpad two-finger swipes, pinch-to-zoom, right-button mouse gestures
//! (with stroke trail & floating action badge), and the independently rendered gesture indicator.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Bounds, Context, DispatchPhase, Entity, MouseButton, MouseMoveEvent, MouseUpEvent,
    PathBuilder, PinchEvent, Pixels, Point, Render, ScrollDelta, ScrollEvent, ScrollSource,
    SharedString, TouchPhase, Window, canvas, div, prelude::*, px,
};
use rust_i18n::t;

use super::{Explorer, ExplorerEvent, GoBack, GoForward, GoUp, NewFolder, Refresh, ViewMode};
use crate::assets::Icon;
use crate::settings::{GestureAction, SettingsStore, format_gesture_stroke};
use crate::theme::{self, UiFont as _};

const RECOIL: Duration = Duration::from_millis(120);
const COLOR_TIME: Duration = Duration::from_millis(110);
const BOUNCE_TIME: Duration = Duration::from_millis(140);
const ENTRY_TIME: Duration = Duration::from_millis(120);
const BASE_DIAMETER: f32 = 38.;
const PINCH_STEP: f32 = 0.15;
const PINCH_REVERSAL: f32 = 0.035;

/// Minimum pointer movement (px) before a right-button hold becomes an active mouse gesture.
const MOUSE_GESTURE_START_PX: f32 = 18.;
/// Minimum distance (px) along a cardinal axis to register a new direction segment.
const MOUSE_GESTURE_STEP_PX: f32 = 28.;
/// Minimum distance (px) between consecutive trail samples.
const MOUSE_GESTURE_SAMPLE_PX: f32 = 4.;
/// Maximum direction turns recognized in one mouse gesture stroke.
const MAX_STROKE_TURNS: usize = 4;

pub(super) struct Gestures {
    indicator: Entity<Indicator>,
    swipe: Option<SwipeSession>,
    took_scroll: bool,
    pinch: Option<Pinch>,
    mouse: Option<MouseGestureSession>,
}

impl Gestures {
    pub(super) fn new(cx: &mut Context<Explorer>) -> Self {
        Self {
            indicator: cx.new(|_| Indicator::default()),
            swipe: None,
            took_scroll: false,
            pinch: None,
            mouse: None,
        }
    }
}

struct SwipeSession {
    horizontal: f32,
    reversed: bool,
    threshold: f32,
}

impl SwipeSession {
    fn advance(&mut self, horizontal: f32) {
        self.horizontal += horizontal;
    }

    fn visible(&self, available: impl FnOnce(bool) -> bool) -> Option<Swipe> {
        let right = (self.horizontal > 0.) != self.reversed;
        (self.horizontal != 0. && available(right)).then_some(Swipe {
            right,
            distance: self.horizontal.abs(),
            threshold: self.threshold,
        })
    }
}

#[derive(Clone, Copy)]
struct Swipe {
    /// `true` when triggering the swipe-right action (Back by default), `false` for swipe-left.
    right: bool,
    distance: f32,
    threshold: f32,
}

impl Swipe {
    fn armed(self) -> bool {
        self.distance >= self.threshold
    }
}

/// Active right-button hold tracking pointer movement and recognized cardinal turns.
struct MouseGestureSession {
    start: Point<Pixels>,
    last_dir_pt: Point<Pixels>,
    points: Vec<Point<Pixels>>,
    stroke: String,
    active: bool,
}

impl MouseGestureSession {
    fn new(start: Point<Pixels>) -> Self {
        Self {
            start,
            last_dir_pt: start,
            points: vec![start],
            stroke: String::new(),
            active: false,
        }
    }

    /// Updates the stroke with a new pointer position; returns `true` when gesture is active.
    fn advance(&mut self, pos: Point<Pixels>) -> bool {
        if !self.active {
            if dist_px(self.start, pos) < MOUSE_GESTURE_START_PX {
                return false;
            }
            self.active = true;
            self.last_dir_pt = self.start;
        }
        if self
            .points
            .last()
            .is_none_or(|&prev| dist_px(prev, pos) >= MOUSE_GESTURE_SAMPLE_PX)
        {
            self.points.push(pos);
        }
        let dx = f32::from(pos.x - self.last_dir_pt.x);
        let dy = f32::from(pos.y - self.last_dir_pt.y);
        let step = if self.stroke.is_empty() {
            MOUSE_GESTURE_START_PX
        } else {
            MOUSE_GESTURE_STEP_PX
        };
        if dx.hypot(dy) >= step {
            let dir = if dx.abs() >= dy.abs() {
                if dx > 0. { 'R' } else { 'L' }
            } else if dy > 0. {
                'D'
            } else {
                'U'
            };
            if !self.stroke.ends_with(dir) && self.stroke.len() < MAX_STROKE_TURNS {
                self.stroke.push(dir);
            }
            self.last_dir_pt = pos;
        }
        true
    }
}

fn dist_px(a: Point<Pixels>, b: Point<Pixels>) -> f32 {
    let dx = f32::from(b.x - a.x);
    let dy = f32::from(b.y - a.y);
    dx.hypot(dy)
}

#[derive(Default)]
struct Pinch {
    pending: f32,
    direction: f32,
}

impl Pinch {
    fn steps(&mut self, delta: f32) -> i32 {
        if !delta.is_finite() || delta <= -1. {
            return 0;
        }
        self.pending += delta.ln_1p();
        let sign = self.pending.signum();
        let reversing = self.direction * sign < 0.;
        let threshold = PINCH_STEP + if reversing { PINCH_REVERSAL } else { 0. };
        if self.pending.abs() < threshold {
            return 0;
        }
        if reversing {
            self.pending -= PINCH_REVERSAL * sign;
        }
        let steps = (self.pending / PINCH_STEP).trunc().clamp(-16., 16.);
        self.pending -= steps * PINCH_STEP;
        self.direction = sign;
        #[expect(
            clippy::cast_possible_truncation,
            reason = "integer steps clamped to 16"
        )]
        let steps = steps as i32;
        steps
    }
}

/// Visual state rendered for an active right-button mouse gesture (stroke trail + center badge).
#[derive(Clone)]
struct MouseOverlay {
    points: Vec<Point<Pixels>>,
    arrows: SharedString,
    action_label: SharedString,
    icon: Icon,
    matched: bool,
}

#[derive(Default)]
struct Indicator {
    gesture: Option<Swipe>,
    swipe_icon: Option<Icon>,
    swipe_label: Option<SharedString>,
    entered: Option<Instant>,
    release: Option<(Instant, bool)>,
    color_transition: Option<(Instant, f32)>,
    armed: bool,
    mouse: Option<MouseOverlay>,
}

fn phase(since: Instant, duration: Duration, now: Instant) -> f32 {
    crate::motion::progress(now.saturating_duration_since(since), duration)
}

impl Indicator {
    fn color_fraction(&self, now: Instant) -> f32 {
        let to = f32::from(u8::from(self.armed));
        self.color_transition.map_or(to, |(start, from)| {
            let t = phase(start, COLOR_TIME, now);
            from + (to - from) * t * t * (3. - 2. * t)
        })
    }

    fn track(&mut self, swipe: Swipe, icon: Icon, label: Option<SharedString>) {
        let now = Instant::now();
        if self
            .gesture
            .is_none_or(|previous| previous.right != swipe.right)
            || self.release.is_some()
        {
            self.entered = Some(now);
            self.release = None;
            self.armed = false;
            self.color_transition = None;
        }
        if self.armed != swipe.armed() {
            self.color_transition = Some((now, self.color_fraction(now)));
            self.armed = swipe.armed();
        }
        self.gesture = Some(swipe);
        self.swipe_icon = Some(icon);
        self.swipe_label = label;
    }

    fn frame(&mut self, window: &Window, swipe: Swipe) -> Option<IndicatorFrame> {
        let now = Instant::now();
        let raw = swipe.distance / swipe.threshold;
        let motion = crate::motion::enabled();
        let mut progress = raw.clamp(0., 1.);
        let release = self.release.map_or(0., |(at, _)| phase(at, RECOIL, now));
        if release >= 1. || (!motion && self.release.is_some()) {
            self.gesture = None;
            return None;
        }
        let fired = self.release.is_some_and(|(_, fired)| fired);
        let entry = self.entered.map_or(1., |at| phase(at, ENTRY_TIME, now));
        let appear = 1. - (1. - entry).powi(3);
        let bounce = self
            .color_transition
            .map_or(1., |(at, _)| phase(at, BOUNCE_TIME, now));
        let mut travel = (BASE_DIAMETER + 46. * raw / (0.65 + raw)) * appear;
        let mut opacity = appear * (1. - release);
        let mut inner = 1.
            + if self.armed {
                0.08 * (std::f32::consts::PI * bounce).sin()
            } else {
                0.
            };
        if fired {
            inner *= 1. - 0.16 * release;
            travel += 6. * release;
        } else if self.release.is_some() {
            travel *= (1. - release).powi(2);
            progress *= (1. - release).powi(2);
        }
        if !motion {
            travel = 50.;
            opacity = 1.;
            inner = 1.;
            progress = 0.;
        } else if entry < 1. || bounce < 1. || self.release.is_some() {
            window.request_animation_frame();
        }
        let fill = if motion {
            self.color_fraction(now)
        } else {
            f32::from(u8::from(self.armed))
        };
        Some(IndicatorFrame {
            travel,
            opacity,
            inner,
            progress,
            fill,
        })
    }

    fn render_mouse_overlay(overlay: &MouseOverlay) -> AnyElement {
        let trail_points = overlay.points.clone();
        let trail_color = if overlay.matched {
            theme::signal()
        } else {
            theme::text_muted()
        };
        let trail = canvas(
            |bounds, _, _| bounds,
            move |_, _, window, _| {
                if trail_points.len() < 2 {
                    return;
                }
                let mut builder = PathBuilder::stroke(theme::scaled_px(3.));
                builder.move_to(trail_points[0]);
                for &pt in &trail_points[1..] {
                    builder.line_to(pt);
                }
                if let Ok(path) = builder.build() {
                    window.paint_path(path, trail_color);
                }
            },
        )
        .absolute()
        .inset_0();
        let badge_ink = if overlay.matched {
            theme::signal()
        } else {
            theme::text_muted()
        };
        let badge = div()
            .id("mouse-gesture-badge")
            .px(theme::s_20())
            .py(theme::s_12())
            .rounded(theme::r_12())
            .bg(theme::surface())
            .border_1()
            .border_color(if overlay.matched {
                theme::signal_line()
            } else {
                theme::line_strong()
            })
            .shadow(theme::elev_2())
            .flex()
            .flex_col()
            .items_center()
            .gap(theme::s_4())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::s_8())
                    .child(crate::assets::tinted(
                        overlay.icon,
                        theme::icon_lg(),
                        badge_ink,
                    ))
                    .child(
                        div()
                            .font_weight(theme::FW_STRONG)
                            .text_size(theme::fs_20())
                            .text_color(badge_ink)
                            .child(overlay.arrows.clone()),
                    ),
            )
            .child(
                div()
                    .ui_font()
                    .text_size(theme::fs_12())
                    .text_color(if overlay.matched {
                        theme::text()
                    } else {
                        theme::text_muted()
                    })
                    .child(overlay.action_label.clone()),
            );
        div()
            .absolute()
            .inset_0()
            .child(trail)
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(badge),
            )
            .into_any_element()
    }
}

struct IndicatorFrame {
    travel: f32,
    opacity: f32,
    inner: f32,
    progress: f32,
    fill: f32,
}

impl Render for Indicator {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let mut root = div().absolute().inset_0().overflow_hidden();
        if let Some(mouse) = &self.mouse {
            root = root.child(Self::render_mouse_overlay(mouse));
        }
        let Some(swipe) = self.gesture else {
            return root;
        };
        let Some(frame) = self.frame(window, swipe) else {
            return root;
        };
        let diameter = theme::scaled_px(BASE_DIAMETER);
        let inner = diameter * frame.inner;
        let outer = diameter * (1. + 0.68 * (1. - (1. - frame.progress).powi(2)));
        let white = theme::history_swipe_light();
        let signal = theme::signal();
        let halo = gpui::Rgba {
            a: 0.28 - 0.10 * frame.progress,
            ..signal
        };
        let fill = theme::blend(white, signal, frame.fill);
        let ink = theme::blend(signal, white, frame.fill);
        let arrow = self.swipe_icon.unwrap_or(if swipe.right {
            Icon::ArrowLeft
        } else {
            Icon::ArrowRight
        });
        let center = |size| {
            div()
                .absolute()
                .left((diameter - size) / 2.)
                .top((diameter - size) / 2.)
                .size(size)
                .rounded(theme::R_FULL)
        };
        let arrow_shift = theme::scaled_px(frame.progress * if swipe.right { -1.5 } else { 1.5 });
        let marker = div()
            .id("swipe-indicator")
            .debug_selector(move || {
                if swipe.armed() {
                    "swipe-armed"
                } else {
                    "swipe-preview"
                }
                .to_owned()
            })
            .absolute()
            .size(diameter)
            .top_1_2()
            .mt(-diameter / 2.)
            .opacity(frame.opacity)
            .when(swipe.right, |d| {
                d.left(theme::scaled_px(frame.travel) - diameter)
            })
            .when(!swipe.right, |d| {
                d.right(theme::scaled_px(frame.travel) - diameter)
            })
            .child(center(outer).id("swipe-halo").bg(halo))
            .child(
                center(inner)
                    .bg(fill)
                    .border_1()
                    .border_color(theme::line())
                    .shadow(theme::elev_1())
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .relative()
                            .left(arrow_shift)
                            .child(crate::assets::tinted(arrow, theme::icon(), ink)),
                    ),
            );
        if let Some(label) = self.swipe_label.clone() {
            let pill = div()
                .absolute()
                .top_1_2()
                .mt(diameter / 2. + theme::s_6())
                .when(swipe.right, |d| d.left(theme::s_12()))
                .when(!swipe.right, |d| d.right(theme::s_12()))
                .opacity(frame.opacity)
                .px(theme::s_8())
                .py(px(2.))
                .rounded(theme::r_4())
                .bg(theme::surface())
                .border_1()
                .border_color(theme::line())
                .shadow(theme::elev_1())
                .text_size(theme::fs_11())
                .text_color(theme::text())
                .child(label);
            return root.child(marker).child(pill);
        }
        root.child(marker)
    }
}

impl Explorer {
    pub(crate) fn gesture_input_blocked(&self, window: &Window, cx: &gpui::App) -> bool {
        self.quick_look.open
            || self.confirm_dialog.is_open()
            || self.context_menu.open.is_some()
            || self.path_bar.editing
            || self.panel_held(window)
            || self.renaming.is_some()
            || cx.has_active_drag()
    }

    fn gesture_blocked(&self, window: &Window, cx: &gpui::App) -> bool {
        self.pane.gestures_blocked || self.gesture_input_blocked(window, cx)
    }

    /// Starts tracking a potential right-button mouse gesture at `position`.
    pub(super) fn begin_mouse_gesture(&mut self, position: Point<Pixels>) {
        self.marquee = None;
        self.gestures.mouse = Some(MouseGestureSession::new(position));
    }

    fn capture_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.gestures.mouse.is_none() {
            return false;
        }
        if event.pressed_button != Some(MouseButton::Right) || self.gesture_blocked(window, cx) {
            self.cancel_mouse_gesture(cx);
            return false;
        }
        let (was_active, points, stroke) = {
            let Some(session) = self.gestures.mouse.as_mut() else {
                return false;
            };
            let was_active = session.active;
            if !session.advance(event.position) {
                return false;
            }
            (was_active, session.points.clone(), session.stroke.clone())
        };
        if !was_active {
            self.cancel_early_menu();
        }
        self.update_mouse_indicator(points, &stroke, cx);
        true
    }

    fn capture_mouse_up(
        &mut self,
        event: &MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if event.button != MouseButton::Right {
            return false;
        }
        let Some(session) = self.gestures.mouse.take() else {
            return false;
        };
        self.clear_mouse_indicator(cx);
        if session.active {
            let action = SettingsStore::global(cx)
                .read(cx)
                .settings
                .mouse_gesture_action(&session.stroke)
                .cloned();
            if let Some(action) = action {
                self.execute_gesture_action(&action, window, cx);
            }
            return true;
        }
        // Released without sliding past the gesture threshold: open the normal context menu.
        self.open_context_menu(event.position, window, cx);
        true
    }

    fn cancel_mouse_gesture(&mut self, cx: &mut Context<Self>) {
        if self.gestures.mouse.take().is_some() {
            self.clear_mouse_indicator(cx);
        }
    }

    fn clear_mouse_indicator(&mut self, cx: &mut Context<Self>) {
        self.gestures.indicator.update(cx, |indicator, cx| {
            if indicator.mouse.take().is_some() {
                cx.notify();
            }
        });
    }

    fn update_mouse_indicator(
        &mut self,
        points: Vec<Point<Pixels>>,
        stroke: &str,
        cx: &mut Context<Self>,
    ) {
        let action = SettingsStore::global(cx)
            .read(cx)
            .settings
            .mouse_gesture_action(stroke)
            .cloned();
        let arrows = if stroke.is_empty() {
            SharedString::from("•")
        } else {
            SharedString::from(format_gesture_stroke(stroke))
        };
        let (icon, action_label, matched) = match action {
            Some(act) => (act.icon(), SharedString::from(act.badge_label()), true),
            None => (
                Icon::Swipe,
                SharedString::from(t!("gestures.unbound").into_owned()),
                false,
            ),
        };
        self.gestures.indicator.update(cx, |indicator, cx| {
            indicator.mouse = Some(MouseOverlay {
                points,
                arrows,
                action_label,
                icon,
                matched,
            });
            cx.notify();
        });
    }

    /// Executes a configured mouse gesture or touchpad two-finger swipe action.
    fn execute_gesture_action(
        &mut self,
        action: &GestureAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            GestureAction::None => {}
            GestureAction::GoBack => {
                if self.global_nav.is_some() && !self.pane.split {
                    cx.emit(ExplorerEvent::ToolbarBack);
                } else {
                    self.go_back(&GoBack, window, cx);
                }
            }
            GestureAction::GoForward => {
                if self.global_nav.is_some() && !self.pane.split {
                    cx.emit(ExplorerEvent::ToolbarForward);
                } else {
                    self.go_forward(&GoForward, window, cx);
                }
            }
            GestureAction::GoUp => self.go_up(&GoUp, window, cx),
            GestureAction::Refresh => self.refresh(&Refresh, window, cx),
            GestureAction::ScrollTop => self.scroll_to_index(0, gpui::ScrollStrategy::Top),
            GestureAction::ScrollBottom => {
                if let Some(len) = self.view().map(|v| v.len())
                    && len > 0
                {
                    self.scroll_to_index(len - 1, gpui::ScrollStrategy::Bottom);
                }
            }
            GestureAction::TogglePreview => {
                SettingsStore::global(cx).update(cx, |store, cx| {
                    store.update(|st| st.preview_pane = !st.preview_pane, cx);
                });
            }
            GestureAction::NewFolder => self.new_folder(&NewFolder, window, cx),
            GestureAction::OpenFolder { path } => {
                let expanded = self.services.shell.expand_env(path.trim());
                if !expanded.is_empty() {
                    self.navigate(PathBuf::from(expanded), iris_core::NavKind::New, cx);
                }
            }
            GestureAction::NewTab
            | GestureAction::CloseTab
            | GestureAction::ReopenTab
            | GestureAction::PrevTab
            | GestureAction::NextTab
            | GestureAction::ToggleSplit
            | GestureAction::GoHome => cx.emit(ExplorerEvent::GestureAction(action.clone())),
        }
    }

    pub(super) fn render_gestures(&self, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity().downgrade();
        div()
            .absolute()
            .inset_0()
            .child(
                canvas(
                    |bounds, window, _| window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal),
                    move |bounds, hitbox, window, _| {
                        let scroll_box = hitbox.clone();
                        let scroll_view = this.clone();
                        window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                            if phase == DispatchPhase::Capture
                                && scroll_box.should_handle_scroll(window)
                                && scroll_view
                                    .update(cx, |view, cx| {
                                        view.capture_scroll(event, bounds, window, cx)
                                    })
                                    .unwrap_or(false)
                            {
                                cx.stop_propagation();
                            }
                        });
                        let pinch_view = this.clone();
                        window.on_mouse_event(move |event: &PinchEvent, phase, window, cx| {
                            if phase == DispatchPhase::Capture
                                && hitbox.should_handle_scroll(window)
                                && pinch_view
                                    .update(cx, |view, cx| {
                                        view.capture_pinch(event, bounds, window, cx)
                                    })
                                    .unwrap_or(false)
                            {
                                cx.stop_propagation();
                            }
                        });
                        let move_view = this.clone();
                        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                            if phase == DispatchPhase::Capture
                                && move_view
                                    .update(cx, |view, cx| {
                                        view.capture_mouse_move(event, window, cx)
                                    })
                                    .unwrap_or(false)
                            {
                                cx.stop_propagation();
                            }
                        });
                        let up_view = this;
                        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                            if phase == DispatchPhase::Capture
                                && up_view
                                    .update(cx, |view, cx| view.capture_mouse_up(event, window, cx))
                                    .unwrap_or(false)
                            {
                                cx.stop_propagation();
                            }
                        });
                    },
                )
                .absolute()
                .size_full(),
            )
            .child(self.gestures.indicator.clone())
            .into_any_element()
    }

    fn capture_scroll(
        &mut self,
        event: &ScrollEvent,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match event.source {
            ScrollSource::PrecisionTouchpad => self.trackpad_swipe(event, bounds, window, cx),
            ScrollSource::PrecisionTouchpadMomentum => {
                self.gestures.took_scroll && bounds.contains(&event.position)
            }
            _ if event.modifiers.control
                && !event.modifiers.shift
                && !event.modifiers.alt
                && bounds.contains(&event.position)
                && !self.gesture_blocked(window, cx) =>
            {
                self.on_zoom_wheel(event, cx)
            }
            _ => false,
        }
    }

    fn capture_pinch(
        &mut self,
        event: &PinchEvent,
        bounds: Bounds<Pixels>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match event.phase {
            TouchPhase::Started => {
                if !bounds.contains(&event.position)
                    || self.gesture_blocked(window, cx)
                    || !SettingsStore::global(cx).read(cx).settings.pinch_zoom
                    || self.search.mode
                    || self.view_mode == ViewMode::Columns
                {
                    return false;
                }
                self.gestures.pinch = Some(Pinch::default());
                true
            }
            TouchPhase::Moved => {
                if self.gesture_blocked(window, cx) {
                    self.gestures.pinch = None;
                }
                let Some(pinch) = self.gestures.pinch.as_mut() else {
                    return false;
                };
                let steps = pinch.steps(event.delta);
                if steps != 0 {
                    self.zoom_steps(steps, cx);
                }
                true
            }
            TouchPhase::Ended | TouchPhase::Cancelled => self.gestures.pinch.take().is_some(),
        }
    }

    fn trackpad_swipe(
        &mut self,
        event: &ScrollEvent,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let ScrollDelta::Pixels(delta) = event.delta else {
            return false;
        };
        let x = f32::from(delta.x);
        let modifiers = event.modifiers.control || event.modifiers.shift || event.modifiers.alt;
        match event.touch_phase {
            TouchPhase::Started => {
                self.gestures.took_scroll = false;
                self.gestures.swipe = None;
                if !bounds.contains(&event.position)
                    || modifiers
                    || x.abs() <= f32::from(delta.y).abs() * 1.35
                    || self.gesture_blocked(window, cx)
                    || self.can_scroll_sideways(x > 0.)
                {
                    return false;
                }
                self.begin_swipe(x, cx)
            }
            TouchPhase::Moved => {
                if modifiers || self.gesture_blocked(window, cx) {
                    self.finish_swipe(false, window, cx);
                }
                if let Some(swipe) = self.gestures.swipe.as_mut() {
                    swipe.advance(x);
                    self.update_swipe_indicator(cx);
                }
                self.gestures.took_scroll
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                let commit = event.touch_phase == TouchPhase::Ended
                    && !modifiers
                    && !self.gesture_blocked(window, cx);
                self.finish_swipe(commit, window, cx);
                self.gestures.took_scroll
            }
        }
    }

    fn begin_swipe(&mut self, x: f32, cx: &mut Context<Self>) -> bool {
        let store = SettingsStore::global(cx);
        let settings = &store.read(cx).settings;
        if !settings.swipe_nav {
            return false;
        }
        self.gestures.swipe = Some(SwipeSession {
            horizontal: x,
            reversed: settings.swipe_reversed,
            threshold: settings.swipe_sensitivity.distance(),
        });
        self.gestures.took_scroll = true;
        self.update_swipe_indicator(cx);
        true
    }

    fn swipe_action_for(right: bool, cx: &gpui::App) -> GestureAction {
        let Some(store) = SettingsStore::try_global(cx) else {
            return if right {
                GestureAction::GoBack
            } else {
                GestureAction::GoForward
            };
        };
        let settings = &store.read(cx).settings;
        if right {
            settings.swipe_right_action.clone()
        } else {
            settings.swipe_left_action.clone()
        }
    }

    fn swipe_can_run(&self, action: &GestureAction) -> bool {
        match action {
            GestureAction::None => false,
            GestureAction::GoBack => self.swipe_can_navigate(true),
            GestureAction::GoForward => self.swipe_can_navigate(false),
            _ => true,
        }
    }

    fn swipe_can_navigate(&self, back: bool) -> bool {
        if let Some(archive) = &self.archive_location {
            return back || archive.forward;
        }
        self.global_nav.filter(|_| !self.pane.split).map_or_else(
            || self.can_go(back),
            |(prev, next)| if back { prev } else { next },
        )
    }

    fn update_swipe_indicator(&mut self, cx: &mut Context<Self>) {
        let visible = self.gestures.swipe.as_ref().and_then(|swipe| {
            let right_action = Self::swipe_action_for(true, cx);
            let left_action = Self::swipe_action_for(false, cx);
            swipe
                .visible(|right| {
                    let act = if right { &right_action } else { &left_action };
                    self.swipe_can_run(act)
                })
                .map(|s| {
                    let act = if s.right { right_action } else { left_action };
                    (s, act)
                })
        });
        self.gestures.indicator.update(cx, |indicator, cx| {
            if let Some((swipe, action)) = visible {
                let label = (!matches!(action, GestureAction::GoBack | GestureAction::GoForward))
                    .then(|| SharedString::from(action.badge_label()));
                indicator.track(swipe, action.icon(), label);
                cx.notify();
            } else if indicator.gesture.is_some() {
                indicator.gesture = None;
                indicator.swipe_icon = None;
                indicator.swipe_label = None;
                indicator.release = None;
                cx.notify();
            }
        });
    }

    fn finish_swipe(&mut self, commit: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(swipe) = self.gestures.swipe.take() else {
            return;
        };
        let right_action = Self::swipe_action_for(true, cx);
        let left_action = Self::swipe_action_for(false, cx);
        let Some(swipe) = swipe.visible(|right| {
            let act = if right { &right_action } else { &left_action };
            self.swipe_can_run(act)
        }) else {
            self.update_swipe_indicator(cx);
            return;
        };
        let action = if swipe.right {
            right_action
        } else {
            left_action
        };
        let activated = commit && swipe.armed();
        self.gestures.indicator.update(cx, |indicator, cx| {
            if crate::motion::enabled() {
                indicator.release = Some((Instant::now(), activated));
            } else {
                indicator.gesture = None;
            }
            cx.notify();
        });
        if activated {
            self.execute_gesture_action(&action, window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::point;

    #[test]
    fn reversing_across_zero_respects_history_availability() {
        let mut swipe = SwipeSession {
            horizontal: -110.,
            reversed: false,
            threshold: 96.,
        };
        assert!(swipe.visible(|back| back).is_none());
        swipe.advance(110.);
        assert!(swipe.visible(|_| true).is_none());
        swipe.advance(97.);
        assert!(swipe.visible(|back| back).is_some_and(Swipe::armed));
        swipe.advance(-5.);
        assert!(swipe.visible(|back| back).is_some_and(|s| !s.armed()));
        swipe.advance(-180.);
        assert!(swipe.visible(|back| back).is_none());
        swipe.reversed = true;
        assert!(swipe.visible(|back| back).is_some());
        assert!(swipe.visible(|_| false).is_none());
    }

    #[test]
    fn pinch_accumulates_and_requires_extra_movement_to_reverse() {
        let mut pinch = Pinch::default();
        assert_eq!(pinch.steps(0.08), 0);
        assert_eq!(pinch.steps(0.08), 1);
        assert_eq!(pinch.steps(-0.15), 0);
        assert_eq!(pinch.steps(-0.04), -1);
    }

    #[test]
    fn mouse_gesture_recognizes_single_and_multi_turn_strokes() {
        let mut s = MouseGestureSession::new(point(px(100.), px(100.)));
        // Tiny jitter stays inactive.
        assert!(!s.advance(point(px(105.), px(102.))));
        assert!(s.stroke.is_empty());
        // Slide down then right -> "DR".
        assert!(s.advance(point(px(100.), px(140.))));
        assert_eq!(s.stroke, "D");
        assert!(s.advance(point(px(145.), px(140.))));
        assert_eq!(s.stroke, "DR");
    }
}
