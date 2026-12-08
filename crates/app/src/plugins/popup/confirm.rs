use super::*;
use crate::components::{Button, Dialog, DialogButtons, DialogSlot};
use gpui::{FocusHandle, KeyDownEvent};

pub(super) struct PowerConfirmation {
    pub(super) row: Arc<Row>,
    pub(super) confirm: FocusHandle,
    cancel: FocusHandle,
}

impl Popup {
    pub(super) fn confirm_action(
        &mut self,
        row: Arc<Row>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let confirm = cx.focus_handle();
        let cancel = cx.focus_handle();
        window.focus(&cancel, cx);
        self.menu = None;
        self.confirm.show(PowerConfirmation {
            row,
            confirm,
            cancel,
        });
        cx.notify();
    }

    pub(super) fn finish_confirmation(
        &mut self,
        approved: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if approved {
            if let Some(dialog) = self.confirm.take() {
                self.execute_target(&dialog.row, window, cx);
            }
        } else {
            let focus = self.input.read(cx).focus_handle(cx);
            DialogSlot::dismiss(self, |this| &mut this.confirm, Some((&focus, window)), cx);
        }
    }

    fn confirmation_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dialog) = self.confirm.as_ref() else {
            return;
        };
        let confirm = dialog.confirm.is_focused(window);
        let key = &event.keystroke;
        match key.key.as_str() {
            "escape" => self.finish_confirmation(false, window, cx),
            "enter" | "space" if !event.is_held && key.modifiers == gpui::Modifiers::default() => {
                self.finish_confirmation(confirm, window, cx);
            }
            "tab" | "left" | "right" if !event.is_held => {
                window.focus(
                    if confirm {
                        &dialog.cancel
                    } else {
                        &dialog.confirm
                    },
                    cx,
                );
                cx.notify();
            }
            _ => {}
        }
        window.prevent_default();
        cx.stop_propagation();
    }

    pub(super) fn confirm_overlay(&self, cx: &Context<Self>) -> Option<gpui::AnyElement> {
        self.confirm
            .render(|dialog, _| self.power_confirmation(dialog, cx))
            .map(IntoElement::into_any_element)
    }

    fn power_confirmation(&self, dialog: &PowerConfirmation, cx: &Context<Self>) -> Option<Dialog> {
        let Target::System(action) = &dialog.row.target else {
            return None;
        };
        let label = desktop::power_label(action)?;
        let title = t!("plugins.desktop.confirm", action = label.as_ref()).into_owned();
        let cancel = Button::new("plugin-power-cancel", t!("confirm.cancel").into_owned())
            .track_focus(&dialog.cancel)
            .on_click(cx.listener(|this, _, w, cx| this.finish_confirmation(false, w, cx)));
        let confirm = Button::new("plugin-power-confirm", label.into_owned())
            .track_focus(&dialog.confirm)
            .on_click(cx.listener(|this, _, w, cx| this.finish_confirmation(true, w, cx)));
        let danger = matches!(action.as_str(), "signout" | "restart" | "shutdown");
        Some(
            Dialog::new("plugin-power-dialog", title)
                .alert(true)
                .debug_selector(|| "plugin-power-dialog".into())
                .on_key_down(cx.listener(Self::confirmation_key))
                .on_dismiss(cx.listener(|this, _, w, cx| this.finish_confirmation(false, w, cx)))
                .buttons(DialogButtons::new(cancel, confirm).danger(danger)),
        )
    }
}
