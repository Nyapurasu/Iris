//! Favorites, open tabs and locations for the vertical tab layout.

use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, DragMoveEvent, ExternalPaths, MouseButton,
    MouseDownEvent, Pixels, Point, ScrollHandle, Window, canvas, div, point, prelude::*, px,
};
use rust_i18n::t;

use super::super::tab_lifecycle::TabSlot;
use super::Sidebar;
use crate::a11y::A11yExt as _;
use crate::assets::Icon;
use crate::explorer::drop_policy::Role;
use crate::explorer::{DraggedFiles, DropPlace, TakesDrops as _};
use crate::keynav::KeyStop as _;
use crate::settings::{SettingsStore, SidebarSection};
use crate::shell::{Place, PlaceKind};
use crate::theme;
use crate::workspace::{TooltipBelowExt as _, Workspace};

const HOVER_MORE_FOLD: u8 = 1;
const HOVER_MORE_AREA: u8 = 2;
const MORE_LOCATIONS_OPEN_DELAY: Duration = Duration::from_millis(120);
const MORE_LOCATIONS_CLOSE_DELAY: Duration = Duration::from_millis(80);
const MORE_LOCATIONS_GROW_DURATION: Duration = Duration::from_millis(280);
const MORE_LOCATIONS_SHRINK_DURATION: Duration = Duration::from_millis(160);

fn watch_tab_scroll(
    scroll: ScrollHandle,
    sidebar: gpui::WeakEntity<Sidebar>,
    drawn_offset: Pixels,
    drawn_height: Pixels,
    reveal: Option<(Pixels, Pixels)>,
) -> impl gpui::IntoElement {
    canvas(
        move |_, window, _| {
            let bounds = scroll.bounds();
            let max_y = scroll.max_offset().y.max(px(0.));
            let offset = (-scroll.offset().y).clamp(px(0.), max_y);
            let height = bounds.size.height;
            let next = reveal
                .map_or(offset, |(start, end)| {
                    if start < offset {
                        start
                    } else if end > offset + height {
                        (end - height).max(px(0.))
                    } else {
                        offset
                    }
                })
                .clamp(px(0.), max_y);
            if next != offset {
                scroll.set_offset(point(px(0.), -next));
            }
            if (next - drawn_offset).abs() > px(0.5) || (height - drawn_height).abs() > px(0.5) {
                window.on_next_frame(move |window, cx| {
                    let _ = sidebar.update(cx, |_, cx| cx.notify());
                    window.refresh();
                });
            }
        },
        |_, (), _, _| {},
    )
    .absolute()
    .size_0()
}

fn watch_places_bounds(
    scroll: ScrollHandle,
    sidebar: gpui::WeakEntity<Sidebar>,
    drawn_height: Pixels,
    drawn_max_y: Pixels,
) -> impl gpui::IntoElement {
    canvas(
        move |_, window, _| {
            let height = scroll.bounds().size.height;
            let max_y = scroll.max_offset().y.max(px(0.));
            if (height - drawn_height).abs() > px(0.5) || (max_y - drawn_max_y).abs() > px(0.5) {
                window.on_next_frame(move |window, cx| {
                    let _ = sidebar.update(cx, |_, cx| cx.notify());
                    window.refresh();
                });
            }
        },
        |_, (), _, _| {},
    )
    .absolute()
    .size_0()
}

impl Sidebar {
    /// Both the expanded list and the icon rail use the same animated row geometry.
    pub(in crate::workspace) fn vertical_slot_metrics(&self, slot: &TabSlot) -> (Pixels, f32) {
        match slot {
            TabSlot::Live { index, amount } => (
                Self::vertical_tab_height(&self.props.tabs.rows[*index]),
                *amount,
            ),
            TabSlot::Leaving { tab, amount } => {
                let row = theme::h_row_side();
                let height = if tab.split {
                    row + theme::s_8()
                } else if tab.pinned {
                    theme::h_row_tight().min(row)
                } else {
                    row
                };
                (height, *amount)
            }
        }
    }

    pub(in crate::workspace) fn render_fused_sidebar(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(row) = self.keys.start_frame()
            && self.more_locations.open
        {
            self.reveal_row(row);
        }
        let keys_here = self.keys.focused.get();
        let (tabs, tabs_height) = self.fused_tabs(cx);
        div()
            .id("fusion-sidebar")
            .debug_selector(|| "fusion-sidebar".to_owned())
            .a11y(gpui::Role::Navigation, t!("a11y.sidebar"))
            .key_context("Sidebar")
            .when(keys_here, |d| d.track_focus(&self.focus))
            .on_action(self.on_window(Workspace::sidebar_up))
            .on_action(self.on_window(Workspace::sidebar_down))
            .on_action(self.on_window(Workspace::sidebar_first))
            .on_action(self.on_window(Workspace::sidebar_last))
            .on_action(self.on_window(Workspace::sidebar_in))
            .on_action(self.on_window(Workspace::sidebar_out))
            .on_action(self.on_window(Workspace::sidebar_open))
            .on_action(self.on_window(Workspace::sidebar_leave))
            .on_action(self.on_window(Workspace::sidebar_menu))
            .on_action(self.on_window(Workspace::sidebar_rename))
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .px(theme::s_8())
            .gap(theme::s_4())
            .child(tabs)
            .child(self.fused_locations(window, tabs_height, cx))
            .into_any_element()
    }

    fn fused_tabs(&self, cx: &mut Context<Self>) -> (AnyElement, Pixels) {
        let tabs = &self.props.tabs;
        let active = tabs.rows.get(tabs.active).map(|tab| tab.id);
        self.tabs_glide.target(active.as_ref());
        let base = self.fusion_tabs.clone();
        let (rows, tabs_height) = self.fused_tab_viewport(base.clone(), cx);
        // Leave one ordinary tab below New Tab, including the parent column's gap.
        // Flex shrinks this viewport first when the locations block reaches the footer.
        let max_height = tabs_height + theme::h_row_side() * 2. - theme::s_4();
        let list = div()
            .id("tab-list")
            .debug_selector(|| "fusion-tab-list".to_owned())
            .a11y(
                gpui::Role::TabList,
                super::super::saved::tabs_label_of(self.props.workspace_name.clone()),
            )
            .relative()
            .flex()
            .flex_col()
            .min_h_0()
            .flex_initial()
            .h(max_height)
            .overflow_hidden()
            .on_mouse_down(
                MouseButton::Right,
                self.on_window(|this, e: &MouseDownEvent, _, cx| {
                    this.open_sidebar_menu(e.position, this.tab_layout_choices(cx).into(), cx);
                    cx.stop_propagation();
                }),
            )
            .child(super::super::tabmove::area_recorder(
                &tabs.layout,
                super::super::tabmove::AreaPart::ListEnd,
            ))
            .child(self.tabs_glide.layer(base.clone()))
            .child(rows)
            .children(crate::explorer::edge_scroller(
                base.clone(),
                crate::explorer::ScrollAxis::Vertical,
                cx,
            ))
            .child(crate::scrollbar::scrollbar(base, Rc::clone(&self.tabs_bar)))
            .into_any_element();
        (list, max_height)
    }

    #[expect(
        clippy::too_many_lines,
        reason = "renders virtualized vertical tab slots, end drop target, and scroll watcher"
    )]
    fn fused_tab_viewport(
        &self,
        base: ScrollHandle,
        cx: &mut Context<Self>,
    ) -> (gpui::Stateful<gpui::Div>, Pixels) {
        let tabs = &self.props.tabs;
        let row_height = theme::h_row_side() + theme::s_8();
        let viewport = base.bounds().size.height;
        let bars: Vec<Pixels> = tabs
            .slots
            .iter()
            .map(|slot| {
                let (height, amount) = self.vertical_slot_metrics(slot);
                (height + theme::s_4()) * amount
            })
            .collect();
        let total_h: Pixels = bars.iter().copied().fold(px(0.), |acc, h| acc + h);
        let max_scroll = if viewport > px(0.) {
            (total_h + row_height - viewport).max(px(0.))
        } else {
            base.max_offset().y.max(px(0.))
        };
        let offset = (-base.offset().y).clamp(px(0.), max_scroll);
        let mut top = px(0.);
        let mut visible = Vec::new();
        let mut reveal = None;
        let suppress_viewport_reveal =
            self.more_locations.open || self.more_locations.is_animating(cx);
        let prev = self.tabs_revealed.get();
        let active_changed = prev.is_none_or(|(prev_active, _)| prev_active != tabs.active);
        let viewport_changed = prev.is_none_or(|(_, prev_h)| prev_h != viewport);
        let needs_reveal = active_changed || (!suppress_viewport_reveal && viewport_changed);
        if active_changed || !suppress_viewport_reveal {
            self.tabs_revealed.set(Some((tabs.active, viewport)));
        }
        for (slot, height) in tabs.slots.iter().zip(bars) {
            if let TabSlot::Live { index, amount } = slot
                && *index == tabs.active
                && (needs_reveal || *amount < 1.)
            {
                reveal = Some((top, top + height));
            }
            if top + height >= offset - row_height && top <= offset + viewport + row_height * 2. {
                let row = match slot {
                    TabSlot::Live { index, amount } => {
                        let index = *index;
                        div()
                            .debug_selector(move || format!("vertical-tab-slot-{index}"))
                            .when(*amount < 1., |d| d.opacity(*amount))
                            .child(self.render_tab(index, false, true, cx))
                    }
                    TabSlot::Leaving { tab, amount } => div()
                        .debug_selector(|| "vertical-tab-exit".to_owned())
                        .opacity(*amount)
                        .child(tab.render(false)),
                };
                visible.push(
                    row.absolute()
                        .top(top)
                        .left_0()
                        .w_full()
                        .h(height)
                        .overflow_hidden()
                        .into_any_element(),
                );
            }
            top += height;
        }
        // A real drop target only after the tabs. The viewport itself must not consume
        // a release over an existing tab or its floating drag slot.
        let end_height = row_height.max(offset + viewport - top);
        if top + end_height >= offset && top <= offset + viewport + row_height * 2. {
            visible.push(
                div()
                    .id("tab-list-end")
                    .absolute()
                    .top(top)
                    .left_0()
                    .w_full()
                    .h(end_height)
                    .on_drop(self.on_window(Workspace::drop_tab_at_end))
                    .debug_selector(|| "tab-list-end".to_owned())
                    .child(self.vertical_new_tab_button(cx))
                    .into_any_element(),
            );
        }
        let rows = div()
            .id("fusion-tab-rows")
            .absolute()
            .inset_0()
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&base)
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(top + row_height)
                    .children(visible),
            )
            .child(watch_tab_scroll(
                base,
                cx.entity().downgrade(),
                offset,
                viewport,
                reveal,
            ));
        (rows, total_h)
    }

    fn fused_locations(
        &self,
        window: &Window,
        tabs_height: Pixels,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let settings = &SettingsStore::global(cx).read(cx).settings;
        let pins = self.favorites(cx);
        let places: Vec<_> = self
            .places(cx)
            .iter()
            .filter(|place| {
                matches!(
                    place.kind,
                    PlaceKind::Drive { remote: false, .. } | PlaceKind::Cloud
                )
            })
            .filter(|place| {
                self.section_hidden_live(SidebarSection::Favorites, cx)
                    || !pins
                        .iter()
                        .any(|(path, ..)| iris_core::path::same(path, &place.path))
                        && !settings
                            .pinned
                            .iter()
                            .any(|path| iris_core::path::same(path, &place.path))
            })
            .take(6)
            .cloned()
            .collect();
        let shown: Vec<_> = places.iter().map(|place| place.path.clone()).collect();
        let capsules = places
            .into_iter()
            .enumerate()
            .map(|(ix, place)| self.location_capsule(ix, place, cx))
            .collect::<Vec<_>>();
        let (peek_h, expanded_h) = self.more_locations_heights(window, cx);
        // The tabs and tree share a fixed budget. Restore the height left by the
        // natural tab list, otherwise flex clamps the animation before it finishes.
        let resting_h = if !self.more_locations.open && self.more_locations.is_animating(cx) {
            let budget = self.fusion_tabs.bounds().size.height + self.more_locations.drawn_h.get();
            (budget - tabs_height).clamp(peek_h, expanded_h)
        } else {
            peek_h
        };
        div()
            .id("fused-locations")
            .a11y(gpui::Role::Group, t!("sidebar.disks_locations"))
            .relative()
            // Give surplus height to the locations tree before folding it for more tabs.
            .flex_none()
            .flex_grow_1()
            .flex()
            .flex_col()
            .gap(theme::s_4())
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_start()
                    .child(self.sidebar_workspaces_button(false)),
            )
            .child(
                div()
                    .debug_selector(|| "fused-capsules".to_owned())
                    .grid()
                    .grid_cols(3)
                    .gap(theme::s_4())
                    .children(capsules),
            )
            .child(super::sections::section_rule("more-locations"))
            .child(self.render_more_locations(&shown, resting_h, expanded_h, cx))
            .into_any_element()
    }

    fn more_locations_heights(&self, window: &Window, cx: &App) -> (Pixels, Pixels) {
        let viewport_h = window.viewport_size().height;
        let peek_h = theme::scaled_px(124.).min((viewport_h * 0.22).max(theme::scaled_px(84.)));
        let max_expanded = (viewport_h - theme::scaled_px(180.)).max(peek_h);
        let lead = ((theme::h_ctx() - theme::h_row_side()) / 2.).max(px(0.));
        let home_h = if self.section_hidden_live(SidebarSection::Home, cx) {
            px(0.)
        } else {
            theme::h_row_side() + lead + theme::s_4()
        };
        let places_view_h = self.places_scroll.bounds().size.height;
        let natural_h = if places_view_h > px(0.) {
            let places_content_h = places_view_h + self.places_scroll.max_offset().y;
            home_h + places_content_h + theme::s_8() + theme::s_4()
        } else {
            (viewport_h * 0.56).max(peek_h)
        };
        let expanded_h = natural_h.clamp(peek_h, max_expanded);
        (peek_h, expanded_h)
    }

    fn more_locations_interactive(&self, cx: &App) -> bool {
        if !self.props.vertical || self.props.dock_offset.is_some() {
            return false;
        }
        if self.props.collapsed && !self.props.use_drawer {
            return self.peek.is_open() && !self.peek.is_closing() && !self.peek.is_opening(cx);
        }
        true
    }

    pub(in crate::workspace) fn cancel_more_locations_open(&mut self) {
        self.more_locations.open_task = None;
        self.more_locations.drag_task = None;
        self.more_locations.hover_mask &= !HOVER_MORE_FOLD;
    }

    pub(super) fn reset_more_locations_state(&mut self) {
        self.more_locations.open_task = None;
        self.more_locations.close_task = None;
        self.more_locations.drag_task = None;
        self.more_locations.open = false;
        self.more_locations.hover_mask = 0;
        self.more_locations.from_h = px(0.);
        self.more_locations.closing_scroll.set(None);
        self.more_locations.anim_started = None;
        self.more_locations.anim_until = None;
        self.more_locations.peek_open_pos = None;
        self.more_locations.drawn_h.set(px(0.));
        self.more_locations.area_bounds.set(Bounds::default());
        self.more_locations.fold_bounds.set(Bounds::default());
        self.places_scroll.set_offset(point(px(0.), px(0.)));
    }

    fn render_more_locations(
        &self,
        shown: &[std::path::PathBuf],
        peek_h: Pixels,
        expanded_h: Pixels,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let interactive = self.more_locations_interactive(cx);
        let open = interactive && self.more_locations.open;
        let height = self.locations_base_height(open, interactive, peek_h, expanded_h, cx);
        let area_bounds = Rc::clone(&self.more_locations.area_bounds);
        let drawn_h = Rc::clone(&self.more_locations.drawn_h);
        let folded = !open
            && drawn_h.get() + px(0.5) < expanded_h
            && (drawn_h.get() <= peek_h + px(0.5) || self.places_scroll.max_offset().y > px(0.5));
        if !folded {
            self.more_locations.fold_bounds.set(Bounds::default());
        }
        let container = div()
            .id("more-locations")
            .debug_selector(|| "more-locations".to_owned())
            .a11y(gpui::Role::Region, t!("sidebar.more_locations"))
            .aria_expanded(!folded)
            .relative()
            .flex_none()
            .flex_grow_1()
            .w_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .when(interactive, |d| {
                d.on_hover(cx.listener(|this, &hovered, window, cx| {
                    this.set_more_locations_area_hover(hovered, window, cx);
                }))
                .when(folded || open, |d| {
                    // The child scrolls before this event bubbles up. Use the displayed
                    // offset so reaching the top and folding take separate wheel ticks.
                    let at_top =
                        crate::media::clamped_scroll_offset(&self.places_scroll).y >= px(-0.5);
                    d.on_scroll(cx.listener(move |this, e: &gpui::ScrollEvent, _, cx| {
                        let dy = e.delta.pixel_delta(theme::h_row_side()).y;
                        if folded && dy < px(0.) {
                            // Consume the opening tick without scrolling Favorites away.
                            this.places_scroll.set_offset(point(px(0.), px(0.)));
                            this.open_more_locations(cx);
                            cx.stop_propagation();
                        } else if open && at_top && dy > px(0.) && !this.more_locations_busy(cx) {
                            this.close_more_locations(true, cx);
                            // The fold zone may return under the stationary pointer.
                            this.more_locations.peek_open_pos = Some(e.position);
                            cx.stop_propagation();
                        }
                    }))
                })
                .when(open, |d| {
                    d.on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, _, cx| {
                        if !this.more_favorites.is_open() {
                            this.close_more_locations(true, cx);
                        }
                    }))
                })
            })
            .child(
                canvas(
                    move |bounds, _, _| {
                        drawn_h.set(bounds.size.height);
                        area_bounds.set(bounds);
                    },
                    |_, (), _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .ml(-theme::s_12())
                    .mr(-theme::s_8())
                    .flex()
                    .flex_col()
                    .child(self.render_home_and_places(shown, cx)),
            )
            .child(watch_places_bounds(
                self.places_scroll.clone(),
                cx.entity().downgrade(),
                self.places_scroll.bounds().size.height,
                self.places_scroll.max_offset().y.max(px(0.)),
            ))
            .when(folded, |d| {
                d.child(self.more_locations_fold_zone(interactive, cx))
            });

        container.h(height).into_any_element()
    }

    // Flex adds any space left below the tabs to this animated minimum.
    fn locations_base_height(
        &self,
        open: bool,
        interactive: bool,
        peek_h: Pixels,
        expanded_h: Pixels,
        cx: &App,
    ) -> Pixels {
        let state = &self.more_locations;
        let target = if open { expanded_h } else { peek_h };
        let duration = if open {
            MORE_LOCATIONS_GROW_DURATION
        } else {
            MORE_LOCATIONS_SHRINK_DURATION
        };
        let p = state
            .anim_started
            .filter(|_| interactive)
            .map_or(1., |start| {
                crate::motion::progress(
                    cx.background_executor()
                        .now()
                        .saturating_duration_since(start),
                    duration,
                )
            });
        // Respond immediately after the hover grace period, then decelerate.
        let eased = crate::motion::ease_out_soft(p);
        if let Some(y) = state.closing_scroll.get() {
            self.places_scroll
                .set_offset(point(px(0.), y * (1. - eased)));
            if p >= 1. {
                state.closing_scroll.set(None);
            }
        }
        if p >= 1. || state.from_h <= px(0.) {
            return target;
        }
        self.frame_wanted.set(true);
        state.from_h + (target - state.from_h) * eased
    }

    fn more_locations_fold_zone(&self, interactive: bool, cx: &mut Context<Self>) -> AnyElement {
        let fold_bounds = Rc::clone(&self.more_locations.fold_bounds);
        div()
            .id("more-locations-fold")
            .debug_selector(|| "more-locations-fold".to_owned())
            .when(interactive, gpui::InteractiveElement::occlude)
            .group("more-locations-fold")
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .h(theme::h_ctl())
            .flex()
            .items_end()
            .justify_center()
            .pb(theme::s_4())
            .when(interactive, |d| {
                d.child(
                    canvas(
                        move |bounds, _, _| {
                            fold_bounds.set(bounds);
                        },
                        |_, (), _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                )
            })
            .child(
                gpui::svg()
                    .path(Icon::ChevronRight.path())
                    .size(theme::icon_sm())
                    .text_color(theme::text_subtle())
                    .when(interactive, |d| {
                        d.group_hover("more-locations-fold", |s| s.text_color(theme::text()))
                    })
                    .with_transformation(gpui::Transformation::rotate(gpui::radians(
                        -std::f32::consts::FRAC_PI_2,
                    ))),
            )
            .when(interactive, |d| {
                d.on_hover(cx.listener(|this, &hovered, window, cx| {
                    this.set_more_locations_fold_hover(hovered, window, cx);
                }))
                .on_drag_move(
                    cx.listener(|this, _: &DragMoveEvent<DraggedFiles>, window, cx| {
                        this.reveal_locations_on_drag(window, cx);
                    }),
                )
                .on_drag_move(cx.listener(
                    |this, _: &DragMoveEvent<ExternalPaths>, window, cx| {
                        this.reveal_locations_on_drag(window, cx);
                    },
                ))
            })
            .into_any_element()
    }

    fn open_more_locations(&mut self, cx: &mut Context<Self>) {
        if !self.more_locations_interactive(cx) {
            self.cancel_more_locations_open();
            return;
        }
        self.more_locations.open_task = None;
        self.more_locations.close_task = None;
        self.more_locations.drag_task = None;
        self.more_locations.hover_mask &= !HOVER_MORE_FOLD;
        self.more_locations.peek_open_pos = None;
        if !self.more_locations.open {
            self.more_locations.closing_scroll.set(None);
            self.more_locations.open = true;
            self.more_locations.from_h = self.more_locations.drawn_h.get();
            if crate::motion::enabled() {
                let now = cx.background_executor().now();
                self.more_locations.anim_started = Some(now);
                self.more_locations.anim_until = Some(now + MORE_LOCATIONS_GROW_DURATION);
            } else {
                self.more_locations.anim_started = None;
                self.more_locations.anim_until = None;
            }
            cx.notify();
        }
    }

    pub(in crate::workspace) fn close_more_locations(
        &mut self,
        animate: bool,
        cx: &mut Context<Self>,
    ) {
        if animate && crate::motion::enabled() {
            self.more_locations.open_task = None;
            self.more_locations.close_task = None;
            self.more_locations.drag_task = None;
            self.more_locations.hover_mask = 0;
            if std::mem::replace(&mut self.more_locations.open, false) {
                let scroll = crate::media::clamped_scroll_offset(&self.places_scroll).y;
                self.more_locations
                    .closing_scroll
                    .set((scroll != px(0.)).then_some(scroll));
                let now = cx.background_executor().now();
                self.more_locations.from_h = self.more_locations.drawn_h.get();
                self.more_locations.anim_started = Some(now);
                self.more_locations.anim_until = Some(now + MORE_LOCATIONS_SHRINK_DURATION);
            }
        } else {
            self.reset_more_locations_state();
        }
        cx.notify();
    }

    fn more_locations_busy(&self, cx: &App) -> bool {
        self.more_favorites.is_open()
            || self.favorite_rename.is_some()
            || self.place_rename.is_some()
            || self.favorite_drag.pin_dragging
            || cx.has_active_drag()
            || self.places_bar.is_dragging()
            || self.props.menu_open
    }

    fn schedule_more_locations_close(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !self.more_locations.open
            || self.more_locations.hover_mask != 0
            || self.more_locations_busy(cx)
        {
            return;
        }
        self.more_locations.close_task = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(MORE_LOCATIONS_CLOSE_DELAY)
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.more_locations.close_task = None;
                if this.more_locations.open
                    && this.more_locations.hover_mask == 0
                    && !this.more_locations_busy(cx)
                    && !this.more_locations.pointer_inside(window.mouse_position())
                {
                    this.close_more_locations(true, cx);
                }
            });
        }));
    }

    fn set_more_locations_fold_hover(
        &mut self,
        hovered: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if hovered {
            if !self.more_locations_interactive(cx) || self.more_locations.peek_open_pos.is_some() {
                self.more_locations.hover_mask &= !HOVER_MORE_FOLD;
                self.more_locations.open_task = None;
                return;
            }
            self.more_locations.hover_mask |= HOVER_MORE_FOLD;
            if !self.more_locations.open && self.more_locations.open_task.is_none() {
                self.more_locations.open_task = Some(cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor()
                        .timer(MORE_LOCATIONS_OPEN_DELAY)
                        .await;
                    let _ = this.update_in(cx, |this, window, cx| {
                        this.more_locations.open_task = None;
                        if !this.more_locations.open
                            && this.more_locations_interactive(cx)
                            && this.more_locations.peek_open_pos.is_none()
                            && ((this.more_locations.hover_mask & HOVER_MORE_FOLD) != 0
                                || this
                                    .more_locations
                                    .fold_bounds
                                    .get()
                                    .contains(&window.mouse_position()))
                        {
                            this.open_more_locations(cx);
                        }
                    });
                }));
            }
        } else {
            self.more_locations.hover_mask &= !HOVER_MORE_FOLD;
            self.more_locations.open_task = None;
        }
    }

    fn set_more_locations_area_hover(
        &mut self,
        hovered: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if !self.more_locations_interactive(cx) {
            self.more_locations.hover_mask = 0;
            self.more_locations.open_task = None;
            return;
        }
        if hovered {
            self.more_locations.hover_mask |= HOVER_MORE_AREA;
            self.more_locations.close_task = None;
        } else {
            self.more_locations.hover_mask &= !HOVER_MORE_AREA;
            self.schedule_more_locations_close(window, cx);
        }
    }

    pub(in crate::workspace) fn more_locations_pointer_moved(
        &mut self,
        pos: Point<Pixels>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if !self.more_locations_interactive(cx) {
            self.more_locations.open_task = None;
            self.more_locations.drag_task = None;
            self.more_locations.hover_mask = 0;
            return;
        }
        if let Some(origin) = self.more_locations.peek_open_pos
            && ((pos.x - origin.x).abs() > theme::s_6() || (pos.y - origin.y).abs() > theme::s_6())
        {
            self.more_locations.peek_open_pos = None;
        }
        if !self.more_locations.open {
            if self.more_locations.open_task.is_some()
                && !self.more_locations.fold_bounds.get().contains(&pos)
            {
                self.more_locations.hover_mask &= !HOVER_MORE_FOLD;
                self.more_locations.open_task = None;
            }
            return;
        }
        if self.more_locations.pointer_inside(pos) {
            self.more_locations.close_task = None;
        } else {
            self.more_locations.hover_mask = 0;
            if self.more_locations.close_task.is_none() {
                self.schedule_more_locations_close(window, cx);
            }
        }
    }

    pub(in crate::workspace) fn more_locations_pointer_exited(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.more_locations.open_task = None;
        if !self.more_locations.open {
            self.more_locations.hover_mask = 0;
            return;
        }
        self.more_locations.hover_mask = 0;
        self.schedule_more_locations_close(window, cx);
    }

    fn reveal_locations_on_drag(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !self.more_locations_interactive(cx)
            || self.more_locations.open
            || self.more_locations.drag_task.is_some()
        {
            return;
        }
        let at = window.mouse_position();
        self.more_locations.drag_task = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.more_locations.drag_task = None;
                let moved = window.mouse_position() - at;
                if this.more_locations_interactive(cx)
                    && cx.has_active_drag()
                    && moved.x.abs() < theme::s_20()
                    && moved.y.abs() < theme::h_ctl()
                {
                    this.open_more_locations(cx);
                }
            });
        }));
    }

    fn location_capsule(&self, ix: usize, place: Place, cx: &mut Context<Self>) -> AnyElement {
        let path = place.path;
        let (icon, label, tip) = match place.kind {
            PlaceKind::Drive { space, .. } => {
                let label = path.to_string_lossy().trim_end_matches('\\').to_string();
                let tip = space.map_or_else(
                    || place.label.clone(),
                    |(free, total)| {
                        t!(
                            "sidebar.disk_capacity",
                            volume = &place.label,
                            free = iris_core::format::format_size(free),
                            used = iris_core::format::format_size(total.saturating_sub(free))
                        )
                        .into_owned()
                    },
                );
                (super::place_icon(place.kind), label, tip)
            }
            _ => (Icon::Cloud, place.label.clone(), place.label),
        };
        let drop = DropPlace::folder(
            path.as_path(),
            Role::Rail,
            Workspace::tab_target(&self.workspace),
        )
        .key(format!("fusion-location:{ix}"));
        let drop_hint = drop.spring_bar(cx);
        let open = path.clone();
        let menu = path.clone();
        let visual = self
            .window_place_icon(&path, icon, theme::icon_sm(), cx)
            .map_or_else(
                || crate::assets::tinted(icon, theme::icon_sm(), theme::text_muted()),
                |image| crate::media::icon_element(image, theme::icon_sm()),
            );
        div()
            .id(("location-capsule", ix))
            .a11y_button(tip.clone())
            .key_stop()
            .tooltip_below(tip)
            .relative()
            .min_w_0()
            .flex()
            .items_center()
            .gap(theme::s_2())
            .px(theme::s_4())
            .h(theme::h_ctl_sm())
            .bg(theme::wash())
            .rounded(theme::R_FULL)
            .hover(|d| {
                d.bg(if theme::is_dark() {
                    theme::wash_strong()
                } else {
                    theme::sidebar_hover()
                })
            })
            .cursor_pointer()
            .child(visual)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(theme::fs_12())
                    .child(label),
            )
            .children(drop_hint)
            .drop_target(drop)
            .on_click(self.on_window(move |this, e: &ClickEvent, window, cx| {
                this.open_clicked(open.clone(), e.modifiers(), window, cx);
            }))
            .on_mouse_down(
                MouseButton::Right,
                self.on_window(move |this, e: &MouseDownEvent, _, cx| {
                    let items =
                        this.folder_menu(&menu, super::menu::MenuFor::Tree { depth: 0 }, cx);
                    this.open_sidebar_menu(e.position, items, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Middle,
                self.on_window(move |this, e: &MouseDownEvent, window, cx| {
                    this.open_middle_clicked(path.clone(), e.modifiers, window, cx);
                }),
            )
            .into_any_element()
    }
}
