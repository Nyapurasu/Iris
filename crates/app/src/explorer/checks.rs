//! Selection checkboxes (Files and folders > Show checkboxes).
//!
//! An item shows its checkbox on hover and while selected. Details has a select-all box next
//! to Name. Icons puts item boxes over the thumbnails and select-all above the grid.

use gpui::{
    AnyElement, ClickEvent, Context, MouseButton, MouseDownEvent, MouseMoveEvent, SharedString,
    Window, div, prelude::*, px, svg,
};

use super::Explorer;
use crate::a11y::A11yExt as _;
use crate::assets::Icon;
use crate::theme;

/// Checkbox state.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Check {
    Off,
    /// Header select-all: partially selected
    Some,
    On,
}

/// Draw one checkbox. With `visible` false it keeps its space but stays hidden until hover.
pub(crate) fn check_box(state: Check, visible: bool) -> gpui::Div {
    let on = state != Check::Off;
    div()
        .size(theme::icon())
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(theme::r_4())
        .border_1()
        .when(on, |d| d.bg(theme::signal()).border_color(theme::signal()))
        // The check box's edge; the paper's fill keeps it readable over a selected row.
        .when(!on, |d| {
            d.bg(theme::surface()).border_color(theme::line_strong())
        })
        .when(!visible && !on, gpui::Styled::invisible)
        .children(match state {
            Check::On => Some(
                svg()
                    .path(Icon::Check.path())
                    .size(theme::icon_sm())
                    .text_color(gpui::white())
                    .into_any_element(),
            ),
            Check::Some => Some(
                div()
                    .w(crate::theme::scaled_px(8.))
                    .h(px(2.))
                    .rounded(px(1.))
                    .bg(gpui::white())
                    .into_any_element(),
            ),
            Check::Off => None,
        })
}

impl Explorer {
    /// Group name for the row (or cell) so the box shows on hover.
    pub(super) fn check_group(ix: usize) -> SharedString {
        SharedString::from(format!("item-{ix}"))
    }

    /// An unselected item reserves the checkbox space and reveals its box on hover.
    pub(super) fn item_checkbox(
        ix: usize,
        selected: bool,
        show_all: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = if selected { Check::On } else { Check::Off };
        div()
            .id(("item-check", ix))
            .a11y(gpui::Role::CheckBox, rust_i18n::t!("a11y.select_item"))
            .aria_toggled(crate::a11y::toggled(selected))
            .flex_none()
            .p(theme::s_4())
            .m(-theme::s_4())
            .cursor_pointer()
            .child(
                check_box(state, selected || show_all)
                    .debug_selector(move || format!("item-check-{ix}"))
                    .group_hover(Self::check_group(ix), gpui::Styled::visible),
            )
            .on_mouse_move(cx.listener(|this, _: &MouseMoveEvent, _, cx| {
                this.press.hover_pick = None;
                cx.stop_propagation();
            }))
            // Stop the row's selection and drag handlers, including single-click open.
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                this.press.hover_pick = None;
                this.press.rename_wait = None;
                this.press.rename = None;
                window.focus(&this.list_focus, cx);
            }))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.toggle_checked(ix, cx);
            }))
            .into_any_element()
    }

    fn toggle_checked(&mut self, ix: usize, cx: &mut Context<Self>) {
        if self.search.mode {
            self.search_check(ix);
            cx.notify();
        } else if let Some(view) = self.view() {
            self.selection.toggle(&view, ix);
            self.cursor = Some(ix);
            self.press.narrow_to = None;
            cx.notify();
        }
    }

    /// Header select-all: clears when everything is selected, otherwise selects all.
    pub(super) fn header_checkbox(&self, show_label: bool, cx: &mut Context<Self>) -> AnyElement {
        let total = self.view().map_or(0, |v| v.len());
        let hidden = self
            .hidden_items()
            .iter()
            .map(std::ops::Range::len)
            .sum::<usize>();
        let total = total.saturating_sub(hidden);
        let label = rust_i18n::t!("checks.select_all");
        let (total, chosen) = if self.search.mode {
            (
                self.search.results.as_ref().map_or(0, |r| r.hits.len()),
                self.search_selected_count(),
            )
        } else {
            (total, self.selection.len())
        };
        let state = match chosen {
            0 => Check::Off,
            n if n >= total && total > 0 => Check::On,
            _ => Check::Some,
        };
        div()
            .id("header-check")
            .debug_selector(|| "header-check".to_owned())
            .debug_selector(|| "selection-header-checkbox".into())
            .a11y(gpui::Role::CheckBox, label.clone())
            .a11y_disabled(total == 0)
            .aria_toggled(match state {
                Check::Off => gpui::Toggled::False,
                Check::On => gpui::Toggled::True,
                Check::Some => gpui::Toggled::Mixed,
            })
            .flex_none()
            .flex()
            .items_center()
            .gap(theme::s_6())
            .when(total > 0, gpui::Styled::cursor_pointer)
            .child(check_box(state, true))
            .when(show_label, |d| d.child(label.clone().into_owned()))
            .tooltip(crate::workspace::tooltip(label))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(
                cx.listener(move |this, _: &ClickEvent, window: &mut Window, cx| {
                    cx.stop_propagation();
                    if total == 0 {
                        return;
                    }
                    window.focus(&this.list_focus, cx);
                    if this.search.mode {
                        this.search_check_all(state != Check::On);
                        cx.notify();
                    } else if state == Check::On {
                        this.selection.clear();
                        this.cursor = None;
                        cx.notify();
                    } else {
                        this.select_all(&super::SelectAll, window, cx);
                    }
                }),
            )
            .into_any_element()
    }
}
