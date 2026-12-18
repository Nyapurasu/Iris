//! The row of buttons at the bottom of a dialog.

use gpui::{AnyElement, App, StyleRefinement, Window, div, prelude::*};

use super::{Button, ButtonSize, ButtonVariant};
use crate::theme;

/// A dialog's buttons, at its bottom right: Cancel outlined, then OK filled with the accent (or
/// the danger color for a dialog that deletes or removes), both at the dialog size and both Tab
/// stops, with the ring while one has the keyboard.
///
/// Children given with `.child(...)` go at the start of the row, on the left (a link to another
/// way of signing in).
#[derive(IntoElement)]
#[must_use]
pub struct DialogButtons {
    cancel: Button,
    between: Option<Button>,
    ok: Button,
    danger: bool,
    default_cancel: bool,
    leading: Vec<AnyElement>,
    refine: StyleRefinement,
}

impl DialogButtons {
    /// The row with `cancel` and `ok`, made with [`Button::new`] and their handlers; their
    /// variant and size are set here.
    pub fn new(cancel: Button, ok: Button) -> Self {
        Self {
            cancel,
            between: None,
            ok,
            danger: false,
            default_cancel: false,
            leading: Vec::new(),
            refine: StyleRefinement::default(),
        }
    }

    /// A third answer, outlined, between Cancel and OK. Where a language's three don't fit side by
    /// side, the last ones go on a line of their own instead of being cut off.
    pub fn between(mut self, button: Button) -> Self {
        self.between = Some(button);
        self
    }

    /// OK deletes or removes: filled in the danger color.
    pub fn danger(mut self, danger: bool) -> Self {
        self.danger = danger;
        self
    }

    /// Cancel is the default button, which the pointer goes to with Windows' "move the pointer to
    /// the default button" on ([`super::dialog::SnapToDefault`]): for a dialog where OK does what
    /// nobody should do by reflex.
    pub fn default_cancel(mut self, default_cancel: bool) -> Self {
        self.default_cancel = default_cancel;
        self
    }
}

impl Styled for DialogButtons {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.refine
    }
}

impl ParentElement for DialogButtons {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.leading.extend(elements);
    }
}

impl RenderOnce for DialogButtons {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let Self {
            cancel,
            between,
            ok,
            danger,
            default_cancel: _,
            leading,
            refine,
        } = self;
        let outlined = |button: Button| {
            button
                .variant(ButtonVariant::Standard)
                .size(ButtonSize::Regular)
                .key_stop()
        };

        let ok_variant = if danger {
            ButtonVariant::Danger
        } else {
            ButtonVariant::Primary
        };
        // What leads stays on the left; the buttons go to the right either way.
        let spacer = (!leading.is_empty()).then(|| div().flex_1());
        let mut el = div()
            // Enter on a focused button presses that button, not the dialog's default one.
            .key_context(super::dialog::BUTTONS_CONTEXT)
            .pt(theme::s_8())
            .flex()
            .items_center()
            .justify_end()
            .gap(theme::s_8())
            .children(leading)
            .children(spacer)
            .child(outlined(cancel))
            .children(between.map(outlined))
            .child(ok.variant(ok_variant).size(ButtonSize::Regular).key_stop());
        el.style().refine(&refine);
        el
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;
    use crate::components::testing::{Count, click, open};

    #[gpui::test]
    fn each_button_runs_its_own_handler(cx: &mut TestAppContext) {
        let (cancels, oks) = (Count::default(), Count::default());
        let cx = open(cx, {
            let (cancels, oks) = (cancels.clone(), oks.clone());
            move || {
                let (cancels, oks) = (cancels.clone(), oks.clone());
                DialogButtons::new(
                    Button::new("ask-cancel", "Cancel").on_click(move |_, _, _| cancels.hit()),
                    Button::new("ask-ok", "Delete").on_click(move |_, _, _| oks.hit()),
                )
                .between(Button::new("ask-between", "Some"))
                .danger(true)
                .into_any_element()
            }
        });
        assert!(cx.debug_bounds("ask-between").is_some());
        click(cx, "ask-ok");
        assert_eq!((cancels.get(), oks.get()), (0, 1));
        click(cx, "ask-cancel");
        assert_eq!((cancels.get(), oks.get()), (1, 1));
    }
}
