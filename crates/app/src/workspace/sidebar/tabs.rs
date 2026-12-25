//! The tab list's rows (the strip on top draws them too): a tab, its halves and buttons,
//! the buttons of the Tabs heading, and a tab dropped past the last.

use gpui::{
    AnimationExt, AnyElement, ClickEvent, Context, Div, MouseButton, MouseDownEvent, Pixels,
    SharedString, Stateful, Window, div, prelude::*, px, svg,
};
use rust_i18n::t;

use super::{Sidebar, active_tab_layer, active_tab_look};
use crate::a11y::A11yExt as _;
use crate::assets::Icon;
use crate::components::{IconButton, IconButtonSize};
use crate::explorer::TakesDrops as _;
use crate::keynav::KeyStop as _;
use crate::theme;
use crate::workspace::{DraggedTab, TooltipBelowExt as _, Workspace};

impl Sidebar {
    pub(super) fn vertical_tab_height(tab: &super::TabRow) -> Pixels {
        let row = theme::h_row_side();
        if tab.pinned {
            theme::h_row_tight().min(row)
        } else {
            row
        }
    }

    /// The active tab is scrolled into view in the vertical tab list each time it changes (opened,
    /// switched to with keys), and again when the list changes height. Only as far as needed: a
    /// tab already in view stays where it is. Uses last frame's layout, like the tab strip on top.
    pub(super) fn reveal_tab(&self, active: usize) {
        let scroll = &self.tabs_scroll;
        let reveal = (active, scroll.bounds().size.height);
        if self.tabs_revealed.get() == Some(reveal) || reveal.1 <= px(0.) {
            return;
        }
        if scroll.bounds_for_item(active).is_some() {
            self.tabs_revealed.set(Some(reveal));
            scroll.scroll_to_item(active);
        } else {
            // Just opened, so not laid out yet: once more next frame (the list is drawn, so it
            // will be, and this doesn't repeat).
            self.frame_wanted.set(true);
        }
    }
}

impl Workspace {
    /// Height the vertical tab list keeps when the sidebar runs out of room: up to three tabs.
    pub(super) fn tab_list_min_height(tabs: usize) -> Pixels {
        let shown = tabs.min(3) as f32;
        (theme::h_row_side() + theme::s_2()) * shown
    }

    /// Drops a tab onto empty space in the tab strip or list: moves it to the end.
    pub(in crate::workspace) fn drop_tab_at_end(
        &mut self,
        dragged: &DraggedTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The tab may already have moved during the drag; use its current index.
        let from = self.tab_drag.tab.take().unwrap_or(dragged.ix);
        let last = self.tabs.len().saturating_sub(1);
        // The tabs after it slide over, and it glides from under the pointer to the end.
        self.tab_drag.tabs.moving();
        if let Some(tab) = self.tabs.get(from) {
            self.tab_drag
                .tabs
                .settle(tab.id, window.mouse_position(), 1.);
        }
        self.move_tab(from, last, cx);
    }
}

impl Sidebar {
    /// Full-width rounded Chrome-style New Tab button for the vertical tab list (icon-only, smooth ink).
    pub(super) fn vertical_new_tab_button(&self, cx: &gpui::App) -> Stateful<Div> {
        let (label, key, tip) = crate::workspace::palette_overlay::new_tab_hint(cx);
        let rest = theme::text_muted();
        let ink = crate::components::button_ink(
            theme::wash_strong(),
            theme::icon_button_pressed(),
            Some((rest, theme::text())),
        );
        div()
            .id("new-tab")
            .debug_selector(|| "vertical-new-tab".to_owned())
            .a11y_button(label)
            .aria_keyshortcuts(key)
            .key_stop()
            .w_full()
            .h(theme::h_row_side())
            .rounded(theme::r_8())
            .bg(theme::wash())
            .border_1()
            .border_color(theme::line())
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .text_color(rest)
            .focus_visible(|s| s.shadow(theme::focus_ring()))
            .interaction_ink(ink)
            .child(
                svg()
                    .path(Icon::Plus.path())
                    .size(theme::icon())
                    .flex_none()
                    .inherit_text_color(),
            )
            .on_click(self.on_window(|this, _: &ClickEvent, window, cx| {
                this.open_palette(&super::super::OpenPalette, window, cx);
            }))
            .tooltip_below(tip)
    }

    /// The final row of the vertical list opens the same picker as Ctrl+T.
    pub(super) fn new_tab_button(&self, cx: &gpui::App) -> Stateful<Div> {
        let (label, key, tip) = crate::workspace::palette_overlay::new_tab_hint(cx);
        IconButton::new("new-tab", Icon::Plus, label)
            .size(IconButtonSize::Compact)
            .accent_ink()
            .into_div()
            .aria_keyshortcuts(key)
            .key_stop()
            .on_click(self.on_window(|this, _: &ClickEvent, window, cx| {
                this.open_palette(&super::super::OpenPalette, window, cx);
            }))
            .tooltip_below(tip)
    }

    fn side_position(tab: &super::TabRow, ix: usize, side: usize, active: bool) -> Option<Div> {
        let index = match &tab.split_exit {
            Some(exit) if exit.side == side => return None,
            Some(_) => 0,
            None => side,
        };
        let position = tab.positions[index].clone()?;
        let focused = active && index == tab.active_pane;
        Some(
            div()
                .debug_selector(move || format!("tab-position-{ix}-{side}"))
                .flex_none()
                .text_size(theme::fs_11())
                .text_color(if focused {
                    theme::signal()
                } else {
                    theme::text_subtle()
                })
                .child(position),
        )
    }

    fn pane_highlight(tab: &super::TabRow, left_share: f32) -> Div {
        let position =
            tab.split_exit.as_ref().map_or(
                tab.pane_position,
                |exit| {
                    if exit.side == 0 { 1. } else { 0. }
                },
            );
        div()
            .debug_selector(|| "split-tab-highlight".to_owned())
            .absolute()
            .top_0()
            .h(theme::h_ctl_sm())
            .left(gpui::relative(left_share * position))
            .w(gpui::relative(
                left_share + (1. - 2. * left_share) * position,
            ))
            .rounded(theme::r_4())
            .bg(theme::signal_wash())
            .opacity(tab.split_progress)
    }

    /// Dual-pane tab: two halves sharing the row as the closing/opening half eases its width.
    fn horizontal_tab_halves(
        &self,
        ix: usize,
        tab: &super::TabRow,
        active: bool,
        request_icon: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let first = tab.titles.first().cloned().unwrap_or_default();
        let (titles, closing) = match &tab.split_exit {
            Some(exit) if exit.side == 0 => ([exit.title.clone(), first], Some(0)),
            Some(exit) => ([first, exit.title.clone()], Some(1)),
            None => (
                [first, tab.titles.get(1).cloned().unwrap_or_default()],
                None,
            ),
        };
        let shrinking = usize::from(closing != Some(0));
        let narrow = tab.split_progress
            * if shrinking == 0 {
                tab.left_share
            } else {
                1. - tab.left_share
            };
        let split = tab.is_split();
        let left_share = if shrinking == 0 { narrow } else { 1. - narrow };
        div()
            .relative()
            .when(active && (split || closing.is_some()), |d| {
                d.child(Self::pane_highlight(tab, left_share))
            })
            .flex()
            .flex_1()
            .min_w_0()
            .children(titles.into_iter().enumerate().filter_map(|(side, title)| {
                if side == 1 && !split && closing.is_none() {
                    return None;
                }
                let narrow_side = side == shrinking;
                let share = if narrow_side { narrow } else { 1. - narrow };
                let icon = self.tab_glyph(tab.pane_glyph(side), request_icon, cx);
                let cell = div()
                    .id(("tab-half", ix * 2 + side))
                    .debug_selector(move || format!("horizontal-tab-{ix}-pane-{side}"))
                    .w(gpui::relative(share))
                    .min_w_0()
                    .flex_none()
                    .overflow_hidden()
                    .opacity(if narrow_side { tab.split_progress } else { 1. })
                    .child(
                        div()
                            .h(theme::h_ctl_sm())
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(theme::s_8())
                            .px(theme::s_4() * tab.split_progress)
                            .rounded(theme::r_4())
                            .child(icon)
                            .child(
                                div()
                                    .debug_selector(move || format!("tab-title-{ix}-{side}"))
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .child(title),
                            )
                            .children(Self::side_position(tab, ix, side, active)),
                    )
                    .when(split, |d| {
                        d.on_click(self.on_window(move |this, _: &ClickEvent, window, cx| {
                            cx.stop_propagation();
                            this.activate_pane(ix, side, window, cx);
                        }))
                    });
                Some(cell)
            }))
            .into_any_element()
    }

    fn vertical_tab_titles(
        &self,
        ix: usize,
        tab: &super::TabRow,
        active: bool,
        request_icon: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let first = tab.titles.first().cloned().unwrap_or_default();
        let (titles, closing) = match &tab.split_exit {
            Some(exit) if exit.side == 0 => ([exit.title.clone(), first], Some(0)),
            Some(exit) => ([first, exit.title.clone()], Some(1)),
            None => (
                [first, tab.titles.get(1).cloned().unwrap_or_default()],
                None,
            ),
        };
        let shrinking = usize::from(closing != Some(0));
        let narrow = tab.split_progress / 2.;
        let split = tab.is_split();
        let left_share = if shrinking == 0 { narrow } else { 1. - narrow };
        div()
            .relative()
            .when(active && (split || closing.is_some()), |d| {
                d.child(Self::pane_highlight(tab, left_share))
            })
            .flex()
            .flex_1()
            .min_w_0()
            .children(titles.into_iter().enumerate().filter_map(|(side, title)| {
                if side == 1 && !split && closing.is_none() {
                    return None;
                }
                let narrow_side = side == shrinking;
                let share = if narrow_side { narrow } else { 1. - narrow };
                let icon = self.tab_glyph(tab.pane_glyph(side), request_icon, cx);
                let cell = div()
                    .id(("vertical-tab-pane", side))
                    .debug_selector(move || format!("vertical-tab-{ix}-pane-{side}"))
                    .w(gpui::relative(share))
                    .min_w_0()
                    .flex_none()
                    .overflow_hidden()
                    .opacity(if narrow_side { tab.split_progress } else { 1. })
                    .child(
                        div()
                            .h(theme::h_ctl_sm())
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(theme::s_6())
                            .px(theme::s_4() * tab.split_progress)
                            .rounded(theme::r_4())
                            .child(icon)
                            .child(div().min_w_0().truncate().child(title))
                            .children(Self::side_position(tab, ix, side, active)),
                    )
                    .when(split, |d| {
                        d.on_click(self.on_window(move |this, _: &ClickEvent, window, cx| {
                            cx.stop_propagation();
                            this.activate_pane(ix, side, window, cx);
                        }))
                    });
                Some(cell)
            }))
    }

    fn tab_pin_button(&self, ix: usize) -> IconButton {
        IconButton::new(
            ("tab-pin", ix),
            Icon::Pin,
            t!("sidebar.unpin_tab").into_owned(),
        )
        .size(IconButtonSize::Small)
        .icon_color(theme::text_subtle())
        .tooltip(crate::workspace::tooltip(
            t!("sidebar.unpin_tab").to_string(),
        ))
        .on_click(self.on_window(move |this, _: &ClickEvent, _, cx| {
            cx.stop_propagation();
            this.toggle_pin(ix, cx);
        }))
    }

    fn tab_close_button(&self, ix: usize) -> IconButton {
        let id = self.props.tabs.rows[ix].id;
        IconButton::new(("tab-close", id), Icon::Close, t!("sidebar.close_tab").into_owned())
            .selector(format!("tab-close-{ix}"))
            .size(IconButtonSize::Small)
            .icon_color(theme::text_subtle())
            // Every icon-only button says what it does, as the pin beside it does.
            .tooltip(crate::workspace::tooltip(
                t!("sidebar.close_tab").to_string(),
            ))
            .on_click(self.on_window(move |this, _: &ClickEvent, window, cx| {
                cx.stop_propagation();
                this.close_tab_by_id(id, window, cx);
            }))
    }

    pub(in crate::workspace) fn tab_glyph(
        &self,
        tab: &super::TabGlyph,
        request_icon: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let glyph = tab.page.unwrap_or(tab.location_icon);
        if tab.page == Some(Icon::KfHome) {
            return self
                .window_home_icon(theme::icon(), cx)
                .or_else(|| crate::media::stock_place_icon(Icon::KfHome, theme::icon()))
                .map_or_else(
                    || crate::media::icon_placeholder(theme::icon()),
                    |image| crate::media::icon_element(image, theme::icon()),
                );
        }
        if tab.page == Some(Icon::Trash) {
            return self
                .window_recycle_bin_icon(theme::icon(), cx)
                .or_else(|| crate::media::stock_recycle_bin_icon(theme::icon()))
                .map_or_else(
                    || crate::media::icon_placeholder(theme::icon()),
                    |image| crate::media::icon_element(image, theme::icon()),
                );
        }
        if tab.page.is_none() {
            if request_icon
                && let Some(path) = tab.folder.as_deref()
                && let Some(image) = self.window_place_icon(path, glyph, theme::icon(), cx)
            {
                return crate::media::icon_element(image, theme::icon());
            }
            if glyph != Icon::Lock {
                return crate::media::stock_place_icon(glyph, theme::icon()).map_or_else(
                    || crate::media::icon_placeholder(theme::icon()),
                    |image| crate::media::icon_element(image, theme::icon()),
                );
            }
        }
        svg()
            .path(glyph.path())
            .size(theme::icon())
            .flex_none()
            .text_color(theme::text_muted())
            .into_any_element()
    }

    /// What a press on tab `ix` does, wherever on it: go to it, close it (middle button) or open
    /// its menu.
    fn tab_presses(&self, ix: usize, id: u64, el: Stateful<Div>) -> Stateful<Div> {
        el.on_click(self.on_window(move |this, _: &ClickEvent, window, cx| {
            this.activate(ix, window, cx);
        }))
        .on_mouse_down(
            MouseButton::Middle,
            self.on_window(move |this, _: &MouseDownEvent, window, cx| {
                // Pinned tabs don't close by accident; unpin first.
                if this
                    .tabs
                    .iter()
                    .find(|t| t.id == id)
                    .is_some_and(|t| !t.pinned)
                {
                    this.close_tab_by_id(id, window, cx);
                }
            }),
        )
        .on_mouse_down(
            MouseButton::Right,
            self.on_window(move |this, e: &MouseDownEvent, _, cx| {
                let items = this.tab_menu(ix, cx);
                this.open_sidebar_menu(e.position, items, cx);
                cx.stop_propagation();
            }),
        )
    }

    /// A sidebar tab with the space under it, which takes presses as the tab does and lights it,
    /// so nothing between two tabs is dead (#2414). The space is laid over the list's own gap:
    /// the tabs stay where they are. The `last` one has none under it, or the list would scroll by
    /// that much.
    fn with_gap(&self, ix: usize, id: u64, last: bool, tab: AnyElement) -> AnyElement {
        let group = SharedString::from(format!("tab-{ix}"));
        if last {
            return div().group(group).child(tab).into_any_element();
        }
        let gap = theme::s_2();
        let space = div()
            .id(("tab-gap", id))
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .h(gap)
            .cursor_pointer();
        div()
            .relative()
            .group(group)
            .pb(gap)
            .mb(-gap)
            .child(tab)
            .child(self.tab_presses(ix, id, space))
            .into_any_element()
    }

    /// One tab, in the sidebar's list or on the strip on top (tabs on top: the strip's style,
    /// wider, joined to the paper at the bottom). `strip_close` says the strip shows its close
    /// button (it is the active tab, or under the pointer).
    #[expect(
        clippy::too_many_lines,
        reason = "one tab's look, drag and menu together"
    )]
    pub(in crate::workspace) fn render_tab(
        &self,
        ix: usize,
        strip_close: bool,
        request_icon: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tabs = &self.props.tabs;
        let Some(tab) = tabs.rows.get(ix) else {
            return div().into_any_element();
        };
        let id = tab.id;
        let active = ix == tabs.active;
        let split = tab.is_split();
        let group = SharedString::from(format!("tab-{ix}"));
        let titles = tab.titles.clone();
        let close_button = self.tab_close_button(ix);
        let horizontal = !self.props.vertical;
        // Tabs on top: the close button sits over the end of the tab and takes its room from the
        // title only where it shows (the active tab, the one under the pointer), so the other
        // titles keep it (#533). The title doesn't move, its end is cut sooner.
        let floating_close = horizontal && !tab.pinned;
        let close_shown = floating_close && strip_close;
        // Sidebar tabs follow the density like the other sidebar rows (#438); the top strip's
        // tabs fill its bar and keep their height.
        let row_h = if horizontal {
            theme::h_row()
        } else {
            theme::h_row_side()
        };
        // Keyed by the tab's identity rather than its place: GPUI keeps the hover and tooltip
        // state per id, so a place-based id left a moved tab with the tooltip of the tab that
        // used to sit there.
        let row = div()
            .id(gpui::ElementId::from(("tab", tab.id)))
            .debug_selector(|| format!("tab-{ix}"))
            .when(horizontal, |d| {
                d.w_full()
                    .overflow_hidden()
                    .window_control_area(gpui::WindowControlArea::Client)
            })
            .group(group.clone())
            .h(if horizontal {
                row_h
            } else {
                Self::vertical_tab_height(tab)
            })
            .when(tab.pinned, |d| d.text_size(theme::fs_13()))
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::s_4())
            .pl(theme::s_8() - (theme::s_8() - theme::s_4()) * tab.split_progress)
            .pr(if close_shown {
                theme::s_6() + super::super::tabstrip::close_room()
            } else {
                theme::s_6()
            })
            .rounded(theme::r_8())
            .cursor_pointer()
            // Slides from the old position after a reorder (the offset is relative).
            .relative()
            // Keep the fill consistent while the active highlight travels.
            .when(active, |d| {
                // Drawn by the tab once its highlight has travelled here (#605).
                let glide = &self.tabs_glide;
                d.when(!glide.moving(), |d| d.child(active_tab_layer()))
                    .child(glide.mark(active_tab_look()))
                    .when(!horizontal, |d| d.font_weight(theme::FW_STRONG))
                    .text_color(theme::text())
            })
            // Asked for again in the background (middle click): fades out from the accent color.
            .when_some(tab.flash, |d, serial| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(theme::r_8())
                        .with_animation(
                            ("tab-flash", serial as usize),
                            crate::motion::transition(crate::motion::FLASH).with_easing(crate::motion::ease_out_soft),
                            |el, t| el.bg(theme::blend(theme::signal_wash(), theme::clear(), t)),
                        ),
                )
            })
            .when(!active, |d| {
                let hover = if horizontal { theme::wash() } else { theme::sidebar_hover() };
                // Hover only changes the surface. The old tab must lose its
                // active ink even while the pointer is still over its title.
                d.text_color(theme::text_muted())
                    .hover(move |s| s.bg(hover))
            })
            // Dragging another tab over this one reorders live (workspace/tabdrag.rs); dropping on the right half
            // of the content area opens it side by side. Files dropped on a tab go into its current folder (#32).
            .map(|d| {
                let place = self.tab_drop_place(ix);
                d.children(place.spring_bar(cx)).drop_target(place)
            })
            // A tab let go over the tabs: its slot takes it (`Self::tab_drag_shell`).
            .map(|el| self.tab_presses(ix,id,el));
        // Title on the drag preview; both sides for dual pane.
        let drag_title: SharedString = titles
            .iter()
            .map(SharedString::as_ref)
            .collect::<Vec<_>>()
            .join(" | ")
            .into();
        let workspace = self.workspace.clone();
        let row = row
            .a11y(gpui::Role::Tab, drag_title.clone())
            .aria_selected(active)
            // Keep the full path on the active tab and in the accessible description.
            .when_some(tab.tip.clone(), |d, tip| {
                d.aria_description(tip.clone())
                    .when(active, |d| d.tooltip(crate::workspace::tooltip(tip)))
            })
            .on_hover(self.on_window(move |this, hovered: &bool, _, cx| {
                this.hover_tab_preview(id, false, *hovered, cx);
            }));
        let row = row.on_drag(
            DraggedTab {
                ix,
                title: drag_title,
            },
            move |dragged, grab, _, cx| {
                let _ = workspace.update(cx, |ws, cx| {
                    ws.note_tabs_origin();
                    ws.tab_drag.tab = Some(dragged.ix);
                    if let Some(tab) = ws.tabs.get(dragged.ix) {
                        ws.tab_drag.tabs.lift(tab.id, grab);
                    }
                    cx.notify();
                });
                cx.new(|_| dragged.clone())
            },
        );
        let row = if !horizontal {
            row.child(self.vertical_tab_titles(ix, tab, active, request_icon, cx))
        } else if split || tab.split_exit.is_some() {
            row.child(self.horizontal_tab_halves(ix, tab, active, request_icon, cx))
        } else {
            let title = titles.into_iter().next().unwrap_or_default();
            let icon = self.tab_glyph(&tab.glyph, request_icon, cx);
            row.gap(theme::s_8())
                .child(icon)
                .child(
                    div()
                        .debug_selector(move || format!("tab-title-{ix}"))
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(title),
                )
                .children(Self::side_position(tab, ix, 0, active))
        };
        let row = if tab.pinned {
            // Pinned: a pin instead of the close button, always shown; clicking it unpins.
            row.child(self.tab_pin_button(ix))
        } else if floating_close {
            row.child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right(theme::s_6())
                    .flex()
                    .items_center()
                    // Shown at once where hover styles see the pointer; the title gives way from
                    // the next frame, once the strip saw the pointer there too (`strip_watch`).
                    .when(!close_shown, |d| {
                        d.invisible().group_hover(group, gpui::Styled::visible)
                    })
                    .child(close_button),
            )
        } else {
            row.child(
                // Close button only on the active tab or on hover.
                div()
                    .flex_none()
                    .when(!active, |d| {
                        d.invisible().group_hover(group, gpui::Styled::visible)
                    })
                    .child(close_button),
            )
        };
        let last = ix + 1 >= tabs.rows.len();
        let last_pinned = tab.pinned && tabs.rows.get(ix + 1).is_none_or(|t| !t.pinned);
        let shell = self.tab_drag_shell(ix, row);
        let shell = if horizontal {
            shell
        } else {
            self.with_gap(ix, tab.id, last, shell)
        };
        if last_pinned && !horizontal && !last {
            // A hairline under the pinned group sets it apart from the other tabs.
            div()
                .flex()
                .flex_col()
                .gap(theme::s_2())
                .child(shell)
                .child(
                    div()
                        .h(px(1.))
                        .mx(theme::s_8())
                        .my(theme::s_2())
                        .bg(theme::line()),
                )
                .into_any_element()
        } else {
            shell
        }
    }
}
