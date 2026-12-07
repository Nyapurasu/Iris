use gpui::{AnyElement, SharedString, div, prelude::*};

use crate::theme;

/// The same preview column used by the launcher: shared spacing, metadata divider and layout.
pub(crate) fn popup_preview_column(
    id: &'static str,
    scale: f32,
    title: SharedString,
    content: AnyElement,
    metadata: AnyElement,
) -> AnyElement {
    let px = |value| theme::scaled_px(value * scale);
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .w(gpui::relative(0.43))
        .min_w_0()
        .h_full()
        .border_l_1()
        .border_color(theme::line())
        .overflow_y_scroll()
        .px(px(14.))
        .py(px(8.))
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .min_h_0()
                .gap(px(6.))
                .child(content)
                .child(
                    div()
                        .max_w_full()
                        .truncate()
                        .font_weight(theme::FW_STRONG)
                        .child(title),
                ),
        )
        .child(metadata)
        .into_any_element()
}
