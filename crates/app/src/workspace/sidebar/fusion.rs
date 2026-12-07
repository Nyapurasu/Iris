//! Favorites, open tabs and locations for the vertical tab layout.

use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, ClickEvent, Context, DragMoveEvent, ExternalPaths, MouseButton, MouseDownEvent,
    Pixels, ScrollHandle, Window, canvas, div, point, prelude::*, px,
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

fn watch_tab_scroll(
    scroll: ScrollHandle,
    drawn_offset: Pixels,
    drawn_height: Pixels,
    reveal: Option<(Pixels, Pixels)>,
) -> impl gpui::IntoElement {
    canvas(
        move |_, window, _| {
            let bounds = scroll.bounds();
            let offset = -scroll.offset().y;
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
                .clamp(px(0.), scroll.max_offset().y);
            if next != offset {
                scroll.set_offset(point(px(0.), -next));
            }
            if next != drawn_offset || height != drawn_height {
                window.refresh();
            }
        },
        |_, (), _, _| {},
    )
    .absolute()
    .size_0()
}

impl Sidebar {
    pub(in crate::workspace) fn render_fused_sidebar(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(row) = self.keys.start_frame()
            && self.more_locations
        {
            self.reveal_row(row);
        }
        let keys_here = self.keys.focused.get();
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
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .px(theme::s_8())
            .gap(theme::s_4())
            .child(self.fused_tabs(cx))
            .child(self.fused_locations(window, cx))
            .into_any_element()
    }

    fn fused_tabs(&self, cx: &mut Context<Self>) -> AnyElement {
        let tabs = &self.props.tabs;
        let active = tabs.rows.get(tabs.active).map(|tab| tab.id);
        self.tabs_glide.target(active.as_ref());
        let base = self.fusion_tabs.clone();
        let rows = self.fused_tab_viewport(base.clone(), cx);
        div()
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
            .flex_1()
            .on_mouse_down(
                MouseButton::Right,
                self.on_window(|this, e: &MouseDownEvent, _, cx| {
                    this.open_sidebar_menu(
                        e.position,
                        Workspace::tab_layout_choices(cx).into(),
                        cx,
                    );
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
            .into_any_element()
    }

    fn fused_tab_viewport(
        &self,
        base: ScrollHandle,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let tabs = &self.props.tabs;
        let row_height = theme::h_row_side() + theme::s_8();
        let viewport = base.bounds().size.height;
        let offset = -base.offset().y;
        let bars = tabs.slots.iter().map(|slot| match slot {
            TabSlot::Live { index, amount } => {
                (Self::vertical_tab_height(&tabs.rows[*index]) + theme::s_4()) * *amount
            }
            TabSlot::Leaving { tab, amount } => {
                let row = theme::h_row_side();
                let closed = if tab.split {
                    row + theme::s_8()
                } else if tab.pinned {
                    theme::h_row_tight().min(row)
                } else {
                    row
                };
                (closed + theme::s_4()) * *amount
            }
        });
        let mut top = px(0.);
        let mut visible = Vec::new();
        let mut reveal = None;
        let needs_reveal = self.tabs_revealed.replace(Some((tabs.active, viewport)))
            != Some((tabs.active, viewport));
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
                    .child(self.vertical_new_tab_button())
                    .into_any_element(),
            );
        }
        div()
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
            .child(watch_tab_scroll(base, offset, viewport, reveal))
    }

    fn fused_locations(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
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
                settings.is_hidden(SidebarSection::Favorites)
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
        div()
            .id("fused-locations")
            .a11y(gpui::Role::Group, t!("sidebar.disks_locations"))
            .relative()
            .flex_none()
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
            .child(self.more_locations_row(cx))
            .when(self.more_locations, |d| {
                d.child(
                    gpui::deferred(
                        div()
                            .id("more-locations-drawer")
                            .occlude()
                            .absolute()
                            .left_0()
                            .right_0()
                            .bottom(theme::h_ctl())
                            .h((window.viewport_size().height * 0.56).min(theme::scaled_px(460.)))
                            .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, _, cx| {
                                if !this.more_favorites.is_open() {
                                    this.more_locations = false;
                                    cx.notify();
                                }
                            }))
                            .child(crate::motion::appear(
                                div()
                                    .size_full()
                                    .flex()
                                    .flex_col()
                                    .map(|d| theme::flyout_surface(d, false))
                                    .children(self.render_home_button(cx))
                                    .child(self.render_places_and_tabs(true, &shown, cx)),
                                "more-locations-drawer-appear",
                                0.,
                                crate::motion::SLIDE,
                            )),
                    )
                    .with_priority(2),
                )
            })
            .into_any_element()
    }

    fn more_locations_row(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        div()
            .id("more-locations")
            .debug_selector(|| "more-locations".to_owned())
            .a11y_button(t!("sidebar.more_locations"))
            .key_stop()
            .aria_expanded(self.more_locations)
            .h(theme::h_ctl())
            .flex()
            .items_center()
            .gap(theme::s_8())
            .px(theme::s_8())
            .rounded(theme::r_8())
            .cursor_pointer()
            .text_color(if self.more_locations {
                theme::text()
            } else {
                theme::text_muted()
            })
            .when(self.more_locations, |d| d.bg(theme::wash()))
            .hover(|d| d.bg(theme::wash()).text_color(theme::text()))
            .child(
                gpui::svg()
                    .path(Icon::Compass.path())
                    .size(theme::icon())
                    .flex_none()
                    .text_color(if self.more_locations {
                        theme::text()
                    } else {
                        theme::text_subtle()
                    }),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(t!("sidebar.more_locations").into_owned()),
            )
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.more_hover = None;
                this.more_locations = !this.more_locations;
                cx.notify();
            }))
            .on_drag_move(
                cx.listener(|this, _: &DragMoveEvent<DraggedFiles>, window, cx| {
                    this.reveal_locations_on_drag(window, cx);
                }),
            )
            .on_drag_move(
                cx.listener(|this, _: &DragMoveEvent<ExternalPaths>, window, cx| {
                    this.reveal_locations_on_drag(window, cx);
                }),
            )
    }

    fn reveal_locations_on_drag(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.more_locations || self.more_hover.is_some() {
            return;
        }
        let at = window.mouse_position();
        self.more_hover = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.more_hover = None;
                let moved = window.mouse_position() - at;
                if cx.has_active_drag()
                    && moved.x.abs() < theme::s_20()
                    && moved.y.abs() < theme::h_ctl()
                {
                    this.more_locations = true;
                    cx.notify();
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
                (Icon::Drive, label, tip)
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
            .hover(|d| d.bg(theme::wash_strong()))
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
