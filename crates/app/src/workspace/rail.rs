//! The collapsed sidebar (#91, #122): a narrow column of icons, toggled with Ctrl+B or the button at
//! its top. Home, the quick access folders, the pinned folders, the Recycle Bin and the Shelf, the
//! drives (as their letters), the vertical tabs and Settings stay one click away, with their names
//! on hover.
//!
//! Resting the pointer on the column opens the full sidebar over the content until the pointer
//! leaves it, like a browser's collapsed vertical tabs (right click the column to turn that off).
//! Clicking the Shelf opens it the same way, since its items need the full width.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, App, ClickEvent, Context, ElementId, MouseButton, MouseDownEvent, MouseMoveEvent,
    Window, deferred, div, prelude::*, px, svg,
};
use rust_i18n::t;

use super::sidebar::favorites::{favorite_entry, favorite_row_height, folding_favorite};
use super::sidebar::{PlaceHighlight, Sidebar, SidebarAction};
use super::{ToggleSidebar, TooltipBelowExt as _, Workspace};

/// The full sidebar opened over the collapsed one: whether it is open, the hover changes that
/// open and close it after a rest, and the copy fading out once it closed. Only this module reads
/// or changes it; the rest of the window asks [`Peek::is_open`].
#[derive(Default)]
pub(super) struct Peek {
    /// The collapsed sidebar is open over the content (pointer resting on it, or the Shelf
    /// clicked in it).
    open: bool,
    opening: Option<(std::time::Instant, gpui::Pixels)>,
    retreat: Option<(std::time::Instant, gpui::Pixels)>,
    width_drawn: std::cell::Cell<Option<gpui::Pixels>>,
    /// Bumped by every hover change, so a pending open or close that is no longer wanted drops.
    hover: u64,
    /// A close is pending (the pointer left the open sidebar).
    closing: bool,
    /// Pending open timer over the collapsed rail (dropping cancels the previous one).
    hover_task: Option<gpui::Task<()>>,
}

impl Peek {
    fn reset(&mut self) {
        self.bump();
        self.open = false;
        self.opening = None;
        self.retreat = None;
        self.width_drawn.set(None);
        self.closing = false;
        self.hover_task = None;
    }

    fn open_at(&mut self, now: std::time::Instant) {
        if !self.open {
            self.open = true;
            self.width_drawn.set(None);
            self.opening = crate::motion::enabled().then(|| {
                (
                    now,
                    self.retreating_width(now).unwrap_or_else(theme::rail_w),
                )
            });
            self.retreat = None;
        }
    }

    fn retreating_width(&self, now: std::time::Instant) -> Option<gpui::Pixels> {
        let (start, from) = self.retreat?;
        let progress =
            crate::motion::progress(now.saturating_duration_since(start), crate::motion::EXIT);
        let rail = theme::rail_w();
        (progress < 1. && from > rail)
            .then(|| rail + (from - rail) * (1. - crate::motion::ease_in(progress)))
    }
    /// The full sidebar is open over the collapsed one.
    pub(super) const fn is_open(&self) -> bool {
        self.open
    }

    pub(super) const fn is_closing(&self) -> bool {
        self.closing
    }

    pub(super) fn is_opening(&self, cx: &App) -> bool {
        if !self.open || !crate::motion::enabled() {
            return false;
        }
        let Some((start, _)) = self.opening else {
            return false;
        };
        let elapsed = cx
            .background_executor()
            .now()
            .saturating_duration_since(start);
        crate::motion::progress(elapsed, DOCK_DURATION) < 1.
    }

    /// A hover change: a pending open or close from before it drops. Returns the change's
    /// ticket, which a pending open or close checks with [`Self::is_current`].
    pub(in crate::workspace) const fn bump(&mut self) -> u64 {
        self.hover += 1;
        self.hover
    }

    /// No hover change came after the one that gave `ticket`.
    const fn is_current(&self, ticket: u64) -> bool {
        self.hover == ticket
    }
}

use crate::a11y::A11yExt as _;
use crate::assets::Icon;
use crate::explorer::drop_policy::{Role, Target as DropTarget};
use crate::explorer::{DropPlace, TakesDrops as _};
use crate::keynav::KeyStop as _;
use crate::settings::{SettingsStore, SidebarSection};
use crate::shell::PlaceKind;
use crate::theme;

/// Side of a rail button.
const BUTTON: f32 = 36.;

/// How long the pointer must rest, still, on the column before the full sidebar opens over the
/// content. Moving restarts it and a click cancels it: someone heading for a drive or a tab gets
/// there and clicks without the sidebar opening under the pointer.
const PEEK_OPEN: Duration = crate::motion::PEEK_OPEN_DELAY;
/// How long the pointer can be outside the open sidebar before it closes (a slip past its edge
/// doesn't close it).
pub(super) const DOCK_DURATION: Duration = crate::motion::PEEK_ENTER_DURATION;
const PEEK_CLOSE: Duration = crate::motion::PEEK_CLOSE_DELAY;

fn eased_sidebar_progress(elapsed: Duration) -> f32 {
    crate::motion::ease_out_soft(crate::motion::progress(elapsed, DOCK_DURATION))
}

/// Width and content offset share a clock when a peek becomes docked.
#[derive(Clone, Copy)]
pub(super) struct DockTransition {
    started: std::time::Instant,
    from: gpui::Pixels,
    visual_from: gpui::Pixels,
    floating_from: f32,
    pub(super) to: gpui::Pixels,
    content_from: gpui::Pixels,
    rail_from: f32,
    rail_to: f32,
}

impl DockTransition {
    pub(super) fn progress(self, cx: &App) -> f32 {
        eased_sidebar_progress(
            cx.background_executor()
                .now()
                .saturating_duration_since(self.started),
        )
    }

    pub(super) fn width(self, cx: &App) -> gpui::Pixels {
        self.from + (self.to - self.from) * self.progress(cx)
    }

    pub(super) fn visual_width(self, cx: &App) -> gpui::Pixels {
        self.visual_from + (self.to - self.visual_from) * self.progress(cx)
    }

    pub(super) fn floating(self, cx: &App) -> f32 {
        self.floating_from * (1. - self.progress(cx))
    }

    pub(super) fn offset(self, cx: &App) -> gpui::Pixels {
        self.content_from * (1. - self.progress(cx))
    }

    pub(super) fn rail_mix(self, cx: &App) -> f32 {
        self.rail_from + (self.rail_to - self.rail_from) * self.progress(cx)
    }
}
/// One square button of the rail: an icon, its name on hover.
fn rail_button(
    id: impl Into<ElementId>,
    icon: AnyElement,
    label: &str,
    selected: bool,
) -> gpui::Stateful<gpui::Div> {
    rail_button_body(id, icon, label, selected).tooltip(crate::workspace::tooltip(label.to_owned()))
}

fn rail_button_body(
    id: impl Into<ElementId>,
    icon: AnyElement,
    label: &str,
    selected: bool,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector({
            let label = label.to_owned();
            move || format!("rail {label}")
        })
        .a11y_button(label.to_owned())
        .aria_selected(selected)
        .relative()
        .size(px(BUTTON))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(theme::R_FULL)
        .cursor_pointer()
        .when(selected, |d| d.bg(theme::selection()))
        .interaction_ink(crate::components::button_ink(
            theme::sidebar_hover(),
            theme::icon_button_pressed(),
            None,
        ))
        .child(icon)
}

fn icon(icon: Icon, selected: bool) -> AnyElement {
    svg()
        .path(icon.path())
        .size(theme::icon())
        .flex_none()
        .text_color(if selected {
            theme::text()
        } else {
            theme::text_muted()
        })
        .into_any_element()
}

/// A thin line between groups of buttons.
fn divider() -> AnyElement {
    div()
        .flex_none()
        .w(crate::theme::scaled_px(24.))
        .h(px(1.))
        .my(theme::s_4())
        .bg(theme::line())
        .into_any_element()
}

/// "C:" for `C:\`; the root's own text otherwise.
fn drive_letter(root: &Path) -> String {
    let text = root.to_string_lossy();
    let name = text.trim_end_matches(['\\', '/']);
    if name.len() == 2 && name.ends_with(':') {
        return name.to_owned();
    }
    name.rsplit(['\\', '/'])
        .next()
        .unwrap_or(name)
        .chars()
        .take(3)
        .collect()
}

impl Workspace {
    /// Ctrl+B or the sidebar button: the setting is kept, so the next window starts the same way.
    pub(super) fn toggle_sidebar(
        &mut self,
        _: &ToggleSidebar,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.tabs_horizontal(cx) && self.narrow_fused_sidebar() {
            self.narrow_sidebar_open = !self.narrow_sidebar_open;
            if !self.narrow_sidebar_open {
                self.sidebar
                    .update(cx, |s, cx| s.close_more_locations(false, cx));
            }
            cx.notify();
            return;
        }
        let sidebar = self.sidebar.read(cx);
        let peek = sidebar.peek_handoff_width();
        let from = self.visible_sidebar_width(cx);
        let visual_from = peek
            .or_else(|| {
                self.sidebar_width_motion
                    .map(|motion| motion.visual_width(cx))
            })
            .unwrap_or(from);
        let floating_from = peek.map_or_else(
            || {
                self.sidebar_width_motion
                    .map_or(0., |motion| motion.floating(cx))
            },
            |_| 1.,
        );
        let content_from = peek.map_or_else(
            || {
                self.sidebar_width_motion
                    .map_or(px(0.), |motion| motion.offset(cx))
            },
            |width| width - sidebar.peek_width(cx),
        );
        self.sidebar.update(cx, |s, cx| {
            s.peek.reset();
            s.close_more_locations(false, cx);
        });
        let collapsing = !Self::sidebar_collapsed(cx);
        let rail_from = self.sidebar_width_motion.map_or_else(
            || if collapsing || peek.is_some() { 0. } else { 1. },
            |motion| motion.rail_mix(cx),
        );
        SettingsStore::global(cx).update(cx, |s, cx| {
            s.update(|st| st.set_sidebar_collapsed(collapsing), cx);
        });
        let to = self.resting_sidebar_width(cx);
        self.sidebar_width_motion = (crate::motion::enabled()
            && (from != to || visual_from != to || content_from != px(0.) || floating_from > 0.))
            .then(|| DockTransition {
                started: cx.background_executor().now(),
                from,
                visual_from,
                floating_from,
                to,
                content_from,
                rail_from,
                rail_to: if collapsing { 1. } else { 0. },
            });
        cx.notify();
    }
    /// The button that collapses or expands the sidebar of window `ws`.
    pub(super) fn sidebar_toggle(
        ws: gpui::WeakEntity<Self>,
        collapsed: bool,
        pin: bool,
    ) -> gpui::Stateful<gpui::Div> {
        let label = if pin {
            t!("sidebar.keep_expanded")
        } else if collapsed {
            t!("sidebar.expand")
        } else {
            t!("sidebar.collapse")
        }
        .into_owned();
        div()
            .id("sidebar-toggle")
            .window_control_area(gpui::WindowControlArea::Client)
            .debug_selector(|| "sidebar-toggle".to_owned())
            .a11y_button(label.clone())
            .aria_keyshortcuts("Ctrl+B")
            .key_stop()
            .size(px(BUTTON))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .rounded(theme::R_FULL)
            .cursor_pointer()
            .interaction_ink(crate::components::button_ink(
                theme::wash_strong(),
                theme::icon_button_pressed(),
                None,
            ))
            .child(icon(if collapsed { Icon::PanelLeftOpen } else { Icon::PanelLeftClose }, false))
            // Below the button like Back and Forward beside it, not at the mouse (#246).
            .tooltip_below(format!("{label} (Ctrl+B)"))
            .on_click(move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                let _ = ws.update(cx, |this, cx| {
                    this.toggle_sidebar(&ToggleSidebar, window, cx);
                });
            })
    }

    pub(super) fn dismiss_sidebar_peek(&mut self, cx: &mut Context<Self>) {
        self.narrow_sidebar_open = false;
        self.sidebar.update(cx, |sidebar, cx| {
            sidebar.peek.reset();
            sidebar.close_more_locations(false, cx);
        });
    }

    /// The pointer entered, moved over or left the column: open the full sidebar over the content
    /// once it has rested there, still, for a moment (when that is on). Moving again, clicking or
    /// leaving before then cancels it.
    fn rail_hovered(&mut self, hovered: bool, window: &mut Window, cx: &mut Context<Self>) {
        let ticket = self.sidebar.update(cx, |s, _| s.peek.bump());
        let sidebar = self.sidebar.read(cx);
        let more = &sidebar.more_favorites;
        // Moving onto the manual toggle must not replace it with the moving peek button.
        if !hovered
            || self.settings_overlay_visible()
            || window.mouse_position().y
                < if self.tabs_horizontal(cx) {
                    theme::h_tab_bar() + theme::h_ctx()
                } else {
                    theme::h_bar()
                }
            || sidebar.peek.open
            || (more.rail
                && (more.is_open() || more.anchor.get().contains(&window.mouse_position())))
            || !SettingsStore::global(cx).read(cx).settings.sidebar_peek
        {
            return;
        }
        let task = cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(PEEK_OPEN).await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.sidebar.read(cx).peek.is_current(ticket)
                    && Self::sidebar_collapsed(cx)
                    && !this.settings_overlay_visible()
                {
                    let mouse = window.mouse_position();
                    this.sidebar.update(cx, |s, cx| {
                        s.peek.open_at(cx.background_executor().now());
                        s.close_more_locations(false, cx);
                        s.more_locations.peek_open_pos = Some(mouse);
                    });
                    cx.notify();
                }
            });
        });
        self.sidebar.update(cx, |s, _| {
            s.peek.hover_task = Some(task);
        });
    }

    /// The pointer moved anywhere in the window: past the open sidebar's edge it closes after a
    /// moment; back over it, it stays.
    pub(super) fn peek_pointer_moved(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        if !self.sidebar.read(cx).peek.open || self.quick_visible(cx) {
            return;
        }
        // A favorite being dragged out of it to be removed: it stays until the drag ends.
        let sidebar = self.sidebar.read(cx);
        let right = sidebar.peek.width_drawn.get().unwrap_or_else(theme::rail_w);
        // Keep the toggle reachable for pinning while the rest of the header dismisses the peek.
        let over_header = if self.tabs_horizontal(cx) {
            e.position.y < theme::h_tab_bar()
                || (e.position.y < theme::h_tab_bar() + theme::h_ctx()
                    && e.position.x > theme::rail_w())
        } else {
            e.position.y < theme::h_bar() && e.position.x > theme::rail_w()
        };
        let outside = (e.position.x > right || over_header)
            && !sidebar.favorite_drag.pin_dragging
            && !(sidebar.more_favorites.is_open()
                && sidebar.more_favorites.pointer_inside(e.position));
        if !outside {
            // Cancels a pending close.
            self.sidebar.update(cx, |s, _| {
                s.peek.closing = false;
                s.peek.bump();
            });
            return;
        }
        if self.sidebar.read(cx).peek.closing {
            return;
        }
        self.sidebar.update(cx, |s, _| {
            s.peek.closing = true;
            s.cancel_more_locations_open();
        });
        let ticket = self.sidebar.update(cx, |s, _| s.peek.bump());
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PEEK_CLOSE).await;
            let _ = this.update(cx, |this, cx| {
                this.sidebar.update(cx, |s, _| s.peek.closing = false);
                if this.sidebar.read(cx).peek.is_current(ticket) {
                    this.sidebar.update(cx, |s, cx| {
                        s.peek.open = false;
                        s.close_more_locations(false, cx);
                    });
                    this.fade_out_peek(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Retract from the last visible width, even when leaving halfway through
    /// the reveal. The panel and the cutout beneath it share this clock.
    fn fade_out_peek(&mut self, cx: &mut Context<Self>) {
        if crate::motion::enabled() {
            let now = cx.background_executor().now();
            self.sidebar.update(cx, |s, _| {
                s.peek.retreat = s.peek.width_drawn.get().map(|width| (now, width));
            });
        }
    }

    /// Right click on the column: turn opening on hover on or off.
    pub(super) fn set_sidebar_peek(on: bool, cx: &mut App) {
        SettingsStore::global(cx).update(cx, |s, cx| s.update(|st| st.sidebar_peek = on, cx));
    }
}

/// The column of icons, the full sidebar opened over it, and the title row of the full sidebar:
/// drawn by the sidebar, what they do to the window going through [`Sidebar::on_window`].
impl Sidebar {
    /// The collapsed sidebar.
    #[expect(
        clippy::too_many_lines,
        reason = "rail layout and its alignment read top to bottom"
    )]
    pub(super) fn render_rail(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        // Match the expanded row's outer inset, inner padding and glyph center.
        let inset = if self.props.vertical {
            theme::s_8()
        } else {
            theme::s_12()
        };
        let icon_shift = inset + theme::s_8() + theme::icon() / 2. - theme::rail_w() / 2.;
        let home_open = self.props.home_open;
        let settings_open = self.props.settings_open;
        let peek = SettingsStore::global(cx).read(cx).settings.sidebar_peek;
        // Hidden sections (#323) leave the rail as they leave the full sidebar.
        let hidden = |section| super::sidebar::section_hidden(section, cx);
        let (home_hidden, this_pc_hidden) =
            (hidden(SidebarSection::Home), hidden(SidebarSection::ThisPc));
        let layer = (!self.props.vertical).then(|| {
            let destination = if home_open && !home_hidden {
                Some(PlaceHighlight::Home)
            } else {
                self.here(cx).map(PlaceHighlight::Folder)
            };
            self.rail_places_glide
                .target_with_fade(destination.as_ref());
            let scroll = self.rail_places_scroll.clone();
            self.rail_places_glide.layer_with_clip(move |frame| {
                let mut clip = scroll.bounds();
                if !home_hidden {
                    let bottom = clip.bottom();
                    clip.origin.y = frame.top();
                    clip.size.height = (bottom - frame.top()).max(px(0.));
                }
                clip
            })
        });
        let (mut places, favorite_counts) = if self.props.vertical {
            (self.rail_tabs(cx), (0, 0))
        } else {
            self.rail_favorites(cx)
        };
        if !self.props.vertical && !places.is_empty() {
            places.push(divider());
        }
        if !self.props.vertical {
            places.extend(self.rail_extra_places(cx));
        }
        let drives = if this_pc_hidden || self.props.vertical {
            Vec::new()
        } else {
            self.rail_drives(cx)
        };
        if !drives.is_empty() {
            places.push(divider());
            places.extend(drives);
        }
        let favorite_fit = self.rail_favorite_fit.measure(
            &self.rail_places_scroll,
            favorite_counts,
            places.len(),
            favorite_row_height() + theme::s_2(),
            cx,
        );
        let place_frame = div()
            .w_full()
            .when(self.props.vertical, |d| d.flex_initial().min_h_0())
            .when(!self.props.vertical, |d| d.flex_1().min_h_0());
        let menu = vec![(
            if peek {
                t!("sidebar.peek_off")
            } else {
                t!("sidebar.peek_on")
            }
            .into_owned()
            .into(),
            SidebarAction::SetSidebarPeek(!peek),
        )];
        div()
            .id("sidebar-rail")
            .debug_selector(|| "sidebar-rail".to_owned())
            .a11y(gpui::Role::Navigation, t!("a11y.sidebar"))
            .w(theme::rail_w())
            .h_full()
            .flex()
            .flex_col()
            .items_center()
            // The last button's bottom lines up with the paper's.
            .pb(theme::paper_gap())
            .on_hover(self.on_window(|this, hovered: &bool, window, cx| {
                this.rail_hovered(*hovered, window, cx);
            }))
            // The rest starts over with every move; a press is a pick, not a rest.
            .on_mouse_move(self.on_window(|this, _: &gpui::MouseMoveEvent, window, cx| {
                this.rail_hovered(true, window, cx);
            }))
            // Heard before the button under the pointer takes the press.
            .capture_any_mouse_down(cx.listener(|this, _: &MouseDownEvent, _, _| {
                this.peek.bump();
            }))
            .on_mouse_down(
                MouseButton::Right,
                self.on_window(move |this, e: &MouseDownEvent, _, cx| {
                    this.open_sidebar_menu(e.position, menu.clone(), cx);
                }),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .flex_col()
                    .items_center()
                    .relative()
                    .when(self.props.vertical, |d| d.left(icon_shift))
                    .when(!self.props.vertical && !home_hidden, |d| {
                        d.pt(((theme::h_ctx() - theme::h_row_side()) / 2.).max(px(0.)))
                    })
                    .children(layer)
                    .when(!home_hidden && !self.props.vertical, |d| {
                        d.child(self.rail_home(home_open, icon_shift, cx))
                    })
                    .child(super::sidebar::scrolling(
                        div()
                            .id("rail-places")
                            .flex()
                            .flex_col()
                            .items_center()
                            .when(!self.props.vertical, |d| d.gap(theme::s_2())),
                        places,
                        &self.rail_places_scroll,
                        place_frame,
                    )
                    .relative()
                    .children(favorite_fit)
                    .child(crate::scrollbar::scrollbar(
                        self.rail_places_scroll.clone(),
                        Rc::clone(&self.rail_places_bar),
                    )))
            .when(self.props.vertical, |d| d.child(
                crate::components::IconButton::new("rail-new-tab", Icon::Plus, t!("sidebar.new_tab"))
                    .accent_ink()
                    .into_div()
                    .w(px(BUTTON)).h(theme::h_row_side())
                    .tooltip(crate::workspace::tooltip(super::palette_overlay::new_tab_hint(cx).2))
                    .debug_selector(|| "rail-new-tab".to_owned())
                    .key_stop()
                    .aria_keyshortcuts("Ctrl+T")
                    .on_click(self.on_window(|this, _: &ClickEvent, window, cx| {
                        this.open_palette(&super::OpenPalette, window, cx);
                    })),
            ))
            .when(self.props.vertical, |d| d.child(self.sidebar_workspaces_button(true)
                .w(px(BUTTON)).h(theme::h_ctl_sm()).mt(theme::h_row_side())))
            .when(!self.props.vertical, |d| d.child(self.rail_settings(settings_open, cx))))
    }

    fn rail_pane_glyph(
        &self,
        ix: Option<usize>,
        side: usize,
        row: &super::sidebar::TabRow,
        active: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tab = row.pane_glyph(side);
        let title = match &row.split_exit {
            Some(exit) if exit.side == side => &exit.title,
            Some(_) => &row.titles[0],
            None => &row.titles[side],
        };
        let badge = match (tab.page, tab.location_icon) {
            (None, Icon::Drive) => tab.folder.as_deref().and_then(|path| {
                let name = path.to_string_lossy();
                (name.as_bytes().get(1) == Some(&b':'))
                    .then(|| name.chars().next())
                    .flatten()
            }),
            (None, Icon::Folder) => title.chars().find(|ch| !ch.is_whitespace()),
            _ => None,
        };
        let symbol = self.tab_glyph(tab, tab.location_icon == Icon::Drive, cx);
        let position = row
            .split_exit
            .is_none()
            .then(|| row.positions[side].as_ref())
            .flatten();
        if let Some(mark) = position
            .map(ToString::to_string)
            .or_else(|| badge.map(|letter| letter.to_uppercase().take(1).collect::<String>()))
        {
            div()
                .relative()
                .size(theme::scaled_px(28.))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .flex_none()
                        .size(theme::icon())
                        .when_some(ix, |d, ix| {
                            d.debug_selector(move || format!("rail-symbol-{ix}-{side}"))
                        })
                        .child(symbol),
                )
                .child(
                    div()
                        .absolute()
                        .bottom_0()
                        .right_0()
                        .when_some(ix, |d, ix| {
                            d.debug_selector(move || format!("rail-badge-{ix}-{side}"))
                        })
                        .h(theme::scaled_px(15.))
                        .min_w(theme::scaled_px(15.))
                        .max_w(theme::scaled_px(28.))
                        .overflow_hidden()
                        .when(position.is_some(), |d| d.px(theme::s_2()))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(theme::r_4())
                        .border_1()
                        .border_color(theme::line())
                        .bg(if active {
                            theme::signal()
                        } else {
                            theme::overlay()
                        })
                        .text_color(if active {
                            theme::on_signal()
                        } else {
                            theme::text()
                        })
                        .text_size(theme::scaled_px(10.))
                        .child(mark),
                )
                .into_any_element()
        } else {
            symbol
        }
    }

    // Keep both pane icons at their normal size, including their letter badges.
    fn rail_tab_glyph(
        &self,
        ix: Option<usize>,
        tab: &super::sidebar::TabRow,
        active: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !tab.is_split() && tab.split_exit.is_none() {
            return self.rail_pane_glyph(ix, 0, tab, active, cx);
        }
        let shrinking = tab.split_exit.as_ref().map_or(1, |exit| exit.side);
        let top = if shrinking == 0 {
            tab.split_progress / 2.
        } else {
            1. - tab.split_progress / 2.
        };
        let position = if tab.is_split() {
            tab.pane_position
        } else {
            (1 - shrinking) as f32
        };
        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .when(active, |d| {
                d.child(
                    div()
                        .absolute()
                        .when_some(ix, |d, ix| {
                            let side = if tab.is_split() {
                                tab.active_pane
                            } else {
                                1 - shrinking
                            };
                            d.debug_selector(move || format!("rail-tab-{ix}-selected-{side}"))
                        })
                        .top(gpui::relative(f32::midpoint(top, position)))
                        .mt(-theme::s_8())
                        .left_0()
                        .w(px(2.))
                        .h(theme::s_16())
                        .rounded(theme::R_FULL)
                        .bg(theme::signal()),
                )
            })
            .children((0..2).map(|side| {
                div()
                    .when_some(ix, |d, ix| {
                        d.debug_selector(move || format!("rail-tab-{ix}-pane-{side}"))
                    })
                    .relative()
                    .flex_none()
                    .h(gpui::relative(if side == 0 { top } else { 1. - top }))
                    .when(side == shrinking && tab.split_progress < 1., |d| {
                        d.overflow_hidden().opacity(tab.split_progress)
                    })
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(self.rail_pane_glyph(ix, side, tab, active, cx))
            }))
            .into_any_element()
    }

    #[expect(
        clippy::too_many_lines,
        reason = "each collapsed tab keeps a glyph, badge and its tab interactions"
    )]
    fn rail_tabs(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        use super::tab_lifecycle::TabSlot;
        let tabs = &self.props.tabs;
        tabs.slots
            .iter()
            .filter_map(|slot| {
                let (height, amount) = self.vertical_slot_metrics(slot);
                let progress = match slot {
                    TabSlot::Live { index, .. } => tabs.rows[*index].split_progress,
                    TabSlot::Leaving { tab, .. } => f32::from(tab.split),
                };
                // The shared slot already interpolates to the expanded split height.
                // Interpolate only the extra space the two full-size badges need.
                let split_height = theme::h_row_side().max(theme::scaled_px(28.)) * 2.;
                let height =
                    height + (split_height - theme::h_row_side() - theme::s_8()) * progress;
                let slot_height = (height + theme::s_4()) * amount;
                let width = px(BUTTON);
                let ix = match slot {
                    &TabSlot::Live { index, .. } => index,
                    TabSlot::Leaving { tab, amount } => {
                        return Some(
                            div()
                                .id(("rail-tab-exit", tab.id))
                                .debug_selector(|| "rail-tab-exit".to_owned())
                                .flex_none()
                                .w(width)
                                .h(slot_height)
                                .overflow_hidden()
                                .opacity(*amount)
                                .child(
                                    div()
                                        .w(width)
                                        .h(height)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .rounded(theme::R_FULL)
                                        .when(tab.active, |d| d.bg(theme::active_tab_fill()))
                                        .child(tab.rail_split.as_deref().map_or_else(
                                            || icon(tab.icon, tab.active),
                                            |row| self.rail_tab_glyph(None, row, tab.active, cx),
                                        )),
                                )
                                .into_any_element(),
                        );
                    }
                };
                let tab = tabs.rows.get(ix)?;
                let id = tab.id;
                let active = ix == tabs.active;
                let title = tab.titles.get(tab.active_pane).map_or("", |s| s.as_ref());
                let label = tab.tip.as_deref().map_or_else(
                    || title.to_owned(),
                    |path| {
                        if path == title {
                            title.to_owned()
                        } else {
                            format!("{title}\n{path}")
                        }
                    },
                );
                let pinned = tab.pinned;
                let glyph = self.rail_tab_glyph(Some(ix), tab, active, cx);
                let row = rail_button_body(("rail-tab", id), glyph, &label, active)
                    .on_click(self.on_window(move |this, _: &ClickEvent, window, cx| {
                        this.activate(ix, window, cx);
                    }))
                    .w(width)
                    .h(height)
                    .when(!active && progress > 0., |d| {
                        d.bg(theme::blend(theme::clear(), theme::wash(), progress))
                    })
                    .debug_selector(move || format!("rail-tab-{ix}"))
                    .child(super::tabmove::rail_recorder(&tabs.layout, id))
                    .on_hover(self.on_window(move |this, hovered: &bool, _, cx| {
                        this.hover_tab_preview(id, true, *hovered, cx);
                    }))
                    .when(active, |d| {
                        d.tooltip(crate::workspace::tooltip(label))
                            .bg(theme::active_tab_fill())
                            .when(!tab.is_split() && tab.split_exit.is_none(), |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .left_0()
                                        .h(theme::s_16())
                                        .w(px(2.))
                                        .rounded(theme::R_FULL)
                                        .bg(theme::signal()),
                                )
                            })
                    })
                    .on_mouse_down(
                        MouseButton::Middle,
                        self.on_window(move |this, _: &MouseDownEvent, window, cx| {
                            if !pinned {
                                this.close_tab_by_id(id, window, cx);
                            }
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        self.on_window(move |this, e: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.open_sidebar_menu(e.position, this.tab_menu(ix, cx), cx);
                        }),
                    );
                Some(
                    div()
                        .flex_none()
                        .w(width)
                        .h(slot_height)
                        .when(amount < 1., |d| d.overflow_hidden().opacity(amount))
                        .child(row)
                        .into_any_element(),
                )
            })
            .collect()
    }

    /// Home: open (Ctrl: in a new tab behind); while it is shown it stays, closing no tab (#581).
    fn rail_home(
        &self,
        home_open: bool,
        icon_shift: gpui::Pixels,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let art = self
            .window_home_icon(theme::icon(), cx)
            .or_else(|| crate::media::stock_place_icon(Icon::KfHome, theme::icon()))
            .map_or_else(
                || crate::media::icon_placeholder(theme::icon()),
                |image| crate::media::icon_element(image, theme::icon()),
            );
        rail_button("rail-home", art, &t!("home.title"), home_open)
            .h(theme::h_row_side())
            .mb(theme::s_4())
            .left(icon_shift)
            .when(home_open, |d| self.rail_selection(d))
            .on_click(self.on_window(move |this, e: &ClickEvent, window, cx| {
                if !this.ctrl_clicked_page(super::pages::PageKind::Home, e.modifiers(), window, cx)
                {
                    this.open_home(false, window, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Middle,
                self.on_window(|this, e: &MouseDownEvent, window, cx| {
                    this.open_page_in_background(
                        super::pages::PageKind::Home,
                        e.modifiers.control,
                        window,
                        cx,
                    );
                }),
            )
            .into_any_element()
    }

    /// Settings, with a dot for a new version where the full sidebar shows "Update available".
    fn rail_settings(&self, settings_open: bool, cx: &App) -> AnyElement {
        rail_button(
            "rail-settings",
            icon(Icon::Settings, settings_open),
            &t!("settings.title"),
            settings_open,
        )
        // Match the expanded sidebar's Settings row height so the icon's vertical center
        // stays identical when hovering to peek-expand.
        .h(theme::h_row_side())
        .children(update_dot(cx))
        .on_click(self.on_window(|this, _: &ClickEvent, window, cx| {
            this.open_settings(&super::settings_panel::OpenSettings, window, cx);
        }))
        .into_any_element()
    }

    /// Uses the same order as the expanded Favorites list.
    fn rail_favorites(&self, cx: &mut Context<Self>) -> (Vec<AnyElement>, (usize, usize)) {
        let current = self.here(cx);
        if super::sidebar::section_hidden(SidebarSection::Favorites, cx) {
            return (Vec::new(), (0, 0));
        }
        let settings = &SettingsStore::global(cx).read(cx).settings;
        let places = self.places(cx);
        let favorites = settings.favorite_rows(places);
        let total = favorites.len();
        let shown = self.rail_favorite_fit.shown(total);
        let layout = self.rail_favorite_fit.layout(shown, total, self, cx);
        let favorites = favorites
            .into_iter()
            .take(layout.len())
            .map(|path| favorite_entry(settings, places, path))
            .collect::<Vec<_>>();
        // A folder's own icon (#274) here too, as on its tile (#808).
        let custom = self.favorite_icons(&favorites, theme::icon(), cx);
        let mut rows: Vec<_> = favorites
            .into_iter()
            .zip(custom)
            .enumerate()
            .map(|(ix, ((path, label, kf_icon), custom))| {
                let here = current.as_deref() == Some(path.as_path());
                let glyph = match custom {
                    _ if crate::prefs::favorite_icon(&path).is_some() => crate::assets::tinted(
                        crate::prefs::favorite_icon(&path).unwrap_or(kf_icon),
                        theme::icon(),
                        theme::signal(),
                    ),
                    Some(image) => gpui::img(image)
                        .size(theme::icon())
                        .flex_none()
                        .object_fit(gpui::ObjectFit::Contain)
                        .into_any_element(),
                    None => crate::assets::tinted(
                        kf_icon,
                        theme::icon(),
                        if here {
                            theme::signal()
                        } else {
                            theme::text_muted()
                        },
                    )
                    .into_any_element(),
                };
                let row = if ix < layout.shown {
                    let row = self
                        .rail_folder(("rail-favorite", ix), glyph, &label, path, (here, true), cx)
                        .h(favorite_row_height());
                    row.when(here, |d| self.rail_selection(d))
                        .into_any_element()
                } else {
                    div()
                        .w(px(BUTTON))
                        .h(favorite_row_height())
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(glyph)
                        .into_any_element()
                };
                folding_favorite(row, favorite_row_height(), theme::s_2(), layout.amount(ix))
            })
            .collect();
        if let Some(last) = total.checked_sub(1) {
            let amount = 1. - layout.amount(last);
            if amount > 0. {
                let more = if shown < total {
                    self.render_favorites_groups(true, true, cx)
                } else {
                    div()
                        .w(theme::h_ctl())
                        .h(favorite_row_height())
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon(Icon::More, false))
                        .into_any_element()
                };
                rows.push(folding_favorite(
                    more,
                    favorite_row_height(),
                    theme::s_2(),
                    amount,
                ));
            }
        }
        (rows, (total, shown))
    }

    fn rail_selection(&self, row: gpui::Stateful<gpui::Div>) -> gpui::Stateful<gpui::Div> {
        let glide = &self.rail_places_glide;
        row.when(glide.moving(), |d| d.bg(theme::clear()))
            .child(glide.mark(crate::motion::Look {
                fill: theme::selection(),
                line: None,
                radius: theme::R_FULL,
            }))
    }

    /// A button that opens a folder here (middle click: in a new tab). Files dropped on it go
    /// into the folder, and a drag resting on it opens it, as the drop policy says.
    /// Right click on a favorite's button: its menu, the one the tile and the list row open, so a
    /// favorite can be taken off the list from the collapsed sidebar too.
    fn favorite_menu_on_click(
        &self,
        path: PathBuf,
    ) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static {
        self.on_window(move |this, e: &MouseDownEvent, _, cx| {
            let items = this.folder_menu(&path, super::sidebar::MenuFor::Favorite, cx);
            this.open_sidebar_menu(e.position, items, cx);
        })
    }

    fn rail_folder(
        &self,
        id: impl Into<ElementId>,
        icon_el: AnyElement,
        label: &str,
        path: PathBuf,
        (here, favorite): (bool, bool),
        cx: &App,
    ) -> gpui::Stateful<gpui::Div> {
        let place = DropPlace::folder(
            path.as_path(),
            Role::Rail,
            Workspace::tab_target(&self.workspace),
        )
        .key(format!("rail:{}", path.display()));
        let (open, background) = (path.clone(), path);
        rail_button(id, icon_el, label, here)
            .children(place.spring_bar(cx))
            .drop_target(place)
            .when(favorite, |d| {
                d.on_mouse_down(
                    MouseButton::Right,
                    self.favorite_menu_on_click(open.clone()),
                )
            })
            .on_click(self.on_window(move |this, e: &ClickEvent, window, cx| {
                this.open_clicked(open.clone(), e.modifiers(), window, cx);
            }))
            .on_mouse_down(
                MouseButton::Middle,
                self.on_window(move |this, e: &MouseDownEvent, window, cx| {
                    this.open_middle_clicked(background.clone(), e.modifiers, window, cx);
                }),
            )
    }

    /// The Recycle Bin (when pinned) and the Shelf, following the favorites.
    fn rail_extra_places(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let settings = &SettingsStore::global(cx).read(cx).settings;
        let hidden_shelf = settings.is_hidden(SidebarSection::Shelf);
        let recycle_pinned =
            settings.recycle_pinned && !settings.is_hidden(SidebarSection::Favorites);
        let mut out = Vec::new();
        if recycle_pinned {
            let open = self.props.recycle_open;
            let art = self
                .window_recycle_bin_icon(theme::icon(), cx)
                .or_else(|| crate::media::stock_recycle_bin_icon(theme::icon()))
                .map_or_else(
                    || crate::media::icon_placeholder(theme::icon()),
                    |image| {
                        #[cfg(test)]
                        self.rendered_recycle_win_icon.set(true);
                        crate::media::icon_element(image, theme::icon())
                    },
                );
            out.push(
                rail_button("rail-recycle", art, &t!("recycle.title"), open)
                // Files dropped on it are recycled (Shift: deleted permanently).
                .drop_target(DropPlace::new(
                    DropTarget::RecycleBin,
                    Workspace::tab_target(&self.workspace),
                ))
                .on_click(self.on_window(|this, e: &ClickEvent, window, cx| {
                    if !this.ctrl_clicked_page(super::pages::PageKind::Recycle, e.modifiers(), window, cx) {
                        this.open_recycle(false, window, cx);
                    }
                }))
                .on_mouse_down(
                    MouseButton::Middle,
                    self.on_window(|this, e: &MouseDownEvent, window, cx| {
                        this.open_page_in_background(super::pages::PageKind::Recycle, e.modifiers.control, window, cx);
                    }),
                )
                .on_mouse_down(MouseButton::Right,self.on_window(move |this,e:&MouseDownEvent,_,cx|{
                        this.open_sidebar_menu(e.position,Self::recycle_menu(),cx);
                    })).into_any_element(),
            );
        }
        if !hidden_shelf {
            out.push(self.rail_shelf(cx));
        }
        out
    }

    /// The Shelf: files dropped on it join the shelf; a click opens the full sidebar with the
    /// shelf's items, which need its width.
    fn rail_shelf(&self, cx: &mut App) -> AnyElement {
        let held = crate::shelf::ShelfStore::global(cx).read(cx).shelf().len();
        rail_button(
            "rail-shelf",
            icon(Icon::Shelf, false),
            &t!("shelf.title"),
            false,
        )
        .when(held > 0, |d| {
            d.child(
                div()
                    .absolute()
                    .top(px(2.))
                    .right(px(1.))
                    .min_w(crate::theme::scaled_px(14.))
                    .h(crate::theme::scaled_px(14.))
                    .px(crate::theme::scaled_px(3.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(theme::R_FULL)
                    .bg(theme::wash_strong())
                    .text_size(theme::fs_11())
                    .text_color(theme::text_muted())
                    .child(iris_core::format::format_count(held)),
            )
        })
        // Files dropped on it join the shelf.
        .drop_target(Workspace::shelf_drop_place(
            "rail-shelf",
            self.workspace.clone(),
        ))
        .on_click(self.on_window(|this, _: &ClickEvent, _, cx| {
            if !this.sidebar.read(cx).shelf_open {
                this.toggle_shelf(cx);
            }
            this.sidebar.update(cx, |s, _| s.peek.bump());
            this.sidebar.update(cx, |s, cx| s.peek.open_at(cx.background_executor().now()));
            cx.notify();
        }))
        .into_any_element()
    }

    /// The drives, local and network, as their letters.
    fn rail_drives(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let current = self.here(cx);
        let Some(view) = self.props.view.clone() else {
            return Vec::new();
        };
        // Named first, with the places and the names borrowed rather than copied on every frame:
        // drawing the buttons needs `cx` to itself.
        let drives: Vec<(PathBuf, String, Icon)> = {
            let settings = &SettingsStore::global(cx).read(cx).settings;
            let names = &settings.place_names;
            settings
                .sidebar_places(&view.read(cx).places)
                .iter()
                .filter(|p| matches!(p.kind, PlaceKind::Drive { .. }))
                .map(|place| {
                    let label = crate::place_names::place_label(names, place);
                    (
                        place.path.clone(),
                        label,
                        super::sidebar::place_icon(place.kind),
                    )
                })
                .collect()
        };
        drives
            .into_iter()
            .enumerate()
            .map(|(ix, (path, label, glyph))| {
                let here = current.as_deref() == Some(path.as_path());
                let art = self
                    .window_place_icon(&path, glyph, theme::icon(), cx)
                    .map_or_else(
                        || {
                            div()
                                .text_size(theme::fs_12())
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(if here {
                                    theme::text()
                                } else {
                                    theme::text_muted()
                                })
                                .child(drive_letter(&path))
                                .into_any_element()
                        },
                        |image| crate::media::icon_element(image, theme::icon()),
                    );
                let hint = if crate::place_names::drive_letter(&path).is_some()
                    || label == path.to_string_lossy()
                {
                    label
                } else {
                    format!("{label}\n{}", path.display())
                };
                self.rail_folder(("rail-drive", ix), art, &hint, path, (here, false), cx)
                    .into_any_element()
            })
            .collect()
    }

    /// Reveal the header and the list in the same full-height clip. Only
    /// Acrylic paints beyond the edge to feather its backdrop into the pane.
    pub(super) fn render_peek(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.props.collapsed || self.props.use_drawer {
            return None;
        }
        let frame = || div().absolute().top_0().left_0().h_full();
        let full = self.peek_width(cx);
        let width = self.props.peek_width?;
        let reveal = theme::scaled_px(20.);
        let opacity = ((width - theme::rail_w()) / reveal).clamp(0., 1.);
        let material = theme::acrylic().then(|| {
            let material_width = width + theme::scaled_px(60.);
            // Finish the fade just above the first row. Only the material
            // extends into the toolbar, never the panel's hit area.
            let feather = gpui::size(theme::scaled_px(138.), theme::s_12());
            let overhang = feather.height + theme::s_4();
            let tint = theme::sidebar_acrylic_tint();
            let radius = theme::acrylic_blur();
            gpui::canvas(
                |_, _, _| (),
                move |bounds, (), window, _| {
                    window.paint_frosted_backdrop_top_right(bounds, radius, tint, feather, opacity);
                },
            )
            .absolute()
            .top(-overhang)
            .left_0()
            .bottom_0()
            .w(material_width)
        });
        let panel = frame()
            .w(width)
            .overflow_hidden()
            .when(!theme::acrylic(), |d| {
                d.bg(theme::frame()).shadow(theme::elev_float())
            })
            .child(
                self.full_sidebar_body(window, cx)
                    .w(full)
                    .h_full()
                    .when(!self.peek.is_open(), |body| body.opacity(opacity)),
            );
        let panel = if self.peek.is_open() {
            self.peek.width_drawn.set(Some(width));
            panel
                .id("sidebar-peek")
                .debug_selector(|| "sidebar-peek".to_owned())
                .occlude()
                .on_mouse_move(self.on_window(|this, e: &MouseMoveEvent, window, cx| {
                    this.peek_pointer_moved(e, cx);
                    this.sidebar.update(cx, |s, cx| {
                        s.more_locations_pointer_moved(e.position, window, cx);
                    });
                }))
                .into_any_element()
        } else {
            panel
                .debug_selector(|| "sidebar-leaving".to_owned())
                .child(
                    frame()
                        .id("sidebar-peek-cover")
                        .w_full()
                        .occlude()
                        .on_mouse_move(self.on_window(|this, e: &MouseMoveEvent, window, cx| {
                            this.rail_hovered(e.position.x <= theme::rail_w(), window, cx);
                        })),
                )
                .into_any_element()
        };
        Some(
            deferred(frame().w(width).children(material).child(panel))
                .with_priority(1)
                .into_any_element(),
        )
    }

    fn peek_handoff_width(&self) -> Option<gpui::Pixels> {
        self.peek
            .open
            .then(|| self.peek.width_drawn.get().unwrap_or_else(theme::rail_w))
    }

    pub(super) fn peek_visible_width(&self, full: gpui::Pixels, cx: &App) -> Option<gpui::Pixels> {
        if !crate::motion::enabled() {
            return self.peek.open.then_some(full);
        }
        let now = cx.background_executor().now();
        if self.peek.open {
            return Some(self.peek.opening.map_or(full, |(start, from)| {
                let progress = eased_sidebar_progress(now.saturating_duration_since(start));
                let from = from.min(full);
                from + (full - from) * progress
            }));
        }
        self.peek.retreating_width(now).map(|width| width.min(full))
    }
    pub(super) fn peek_width(&self, _cx: &App) -> gpui::Pixels {
        if self.props.vertical {
            self.props.fusion_width
        } else {
            theme::sidebar_full_width()
        }
    }
}

/// The new-version dot on the Settings button.
fn update_dot(cx: &App) -> Option<AnyElement> {
    crate::update::UpdateState::has_news(cx).then(|| {
        div()
            .absolute()
            .top(crate::theme::scaled_px(6.))
            .right(crate::theme::scaled_px(6.))
            .size(crate::theme::scaled_px(7.))
            .rounded(theme::R_FULL)
            .bg(theme::signal())
            .into_any_element()
    })
}
