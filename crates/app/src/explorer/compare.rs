//! Dual pane tools on each pane: the synchronized browsing and compare toggles next to the split
//! button and the badges a folder comparison puts on items.
//!
//! The comparison itself is `iris_core::compare`, run by `Workspace` (it sees both panes); a pane
//! only shows the marks it was handed and drops them when it moves to another folder.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::{App, ClickEvent, Context, SharedString, Window, div, prelude::*};
use iris_core::compare::Mark;
use rust_i18n::t;

use super::toolbar::ToolbarStop as _;
use super::{Explorer, ExplorerEvent};
use crate::assets::Icon;
use crate::keynav::KeyStop as _;
use crate::theme::{self, UiFont as _};
use crate::workspace::TooltipBelowExt as _;

/// Marks for one pane, by item name.
pub(crate) type Marks = Arc<HashMap<Arc<str>, Mark>>;

impl Explorer {
    /// Shows (or clears) the marks of a folder comparison.
    pub(crate) fn set_compare(&mut self, marks: Option<Marks>, cx: &mut Context<Self>) {
        self.compare = marks;
        cx.notify();
    }

    /// Selects every item the comparison marked, cursor on the first one in list order.
    pub(crate) fn select_compared(&mut self, cx: &mut Context<Self>) {
        let (Some(marks), Some(view)) = (self.compare.clone(), self.view()) else {
            return;
        };
        let marked: Vec<(usize, Arc<str>)> = view
            .iter()
            .enumerate()
            .filter(|(_, e)| marks.contains_key(&e.name))
            .map(|(ix, e)| (ix, Arc::clone(&e.name)))
            .collect();
        let first = marked.first().cloned();
        self.selection
            .select_names(marked.into_iter().map(|(_, name)| name));
        if let Some((ix, name)) = first {
            self.selection.set_cursor_name(Some(name));
            self.cursor = Some(ix);
            self.scroll_to_index(ix, gpui::ScrollStrategy::Nearest);
        }
        cx.notify();
    }

    pub(super) fn compare_toggle(&self, address: bool, cx: &mut Context<Self>) -> impl IntoElement {
        toggle(
            "toggle-compare",
            Icon::Compare,
            self.pane.comparing,
            format!("{} (Ctrl+Shift+D)", t!("compare.compare_tip")),
            address,
            cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(ExplorerEvent::ToggleCompare)),
        )
    }

    pub(super) fn sync_toggle(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        toggle(
            "toggle-sync",
            Icon::Link,
            self.pane.synced,
            format!("{} (Ctrl+Shift+S)", t!("compare.sync_tip")),
            true,
            cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(ExplorerEvent::ToggleSync)),
        )
        .into_any_element()
    }

    /// The comparison mark of an item, if any.
    pub(super) fn compare_mark(&self, name: &str) -> Option<Mark> {
        self.compare.as_ref()?.get(name).copied()
    }
}

/// A view toggle like the preview and split buttons: a wash while on.
fn toggle(
    id: &'static str,
    icon: Icon,
    on: bool,
    tip: String,
    address: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    // A new id per state, so the tooltip from before the click doesn't linger.
    crate::components::Toggle::new(SharedString::from(format!("{id}-{on}")), icon, tip.clone(), on)
        .into_div()
        .debug_selector(move || id.to_owned())
        // The id without the state, so the keyboard stays on it.
        .map(|button| if address { button.toolbar_button(id, on_click) } else { button.key_stop().on_click(on_click) })
        .tooltip_below(tip)
}

/// The short label on a compared item: "Only here", "Newer", "Older" or "Differs", always text
/// (never color alone), tinted blue for one-sided items and amber for changed ones.
pub(super) fn compare_badge(mark: Option<Mark>) -> Option<impl IntoElement> {
    let mark = mark?;
    let (text, color) = match mark {
        Mark::Unique => (t!("compare.only_here"), theme::diff_unique()),
        Mark::Newer => (t!("compare.newer"), theme::diff_changed()),
        Mark::Older => (t!("compare.older"), theme::diff_changed()),
        Mark::Differs => (t!("compare.differs"), theme::diff_changed()),
    };
    Some(
        div()
            .flex_none()
            .px(theme::s_4())
            .rounded(theme::r_4())
            .bg(theme::diff_wash(color))
            .ui_font()
            .text_size(theme::fs_11())
            .font_weight(theme::FW_STRONG)
            .text_color(color)
            .child(text.into_owned()),
    )
}
