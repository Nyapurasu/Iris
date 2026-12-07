use super::*;
use crate::theme::UiFont as _;
use gpui::{FocusHandle, KeyDownEvent, SharedString};

pub(super) struct PowerConfirmation {
    pub(super) row: Arc<Row>,
    pub(super) confirm: FocusHandle,
    cancel: FocusHandle,
}

impl Launcher {
    pub(super) fn confirm_action(
        &mut self,
        row: Arc<Row>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let confirm = cx.focus_handle();
        window.focus(&confirm, cx);
        self.menu = None;
        self.confirm = Some(PowerConfirmation {
            row,
            confirm,
            cancel: cx.focus_handle(),
        });
        cx.notify();
    }

    pub(super) fn finish_confirmation(
        &mut self,
        approved: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dialog) = self.confirm.take() else {
            return;
        };
        if approved {
            self.execute_row(&dialog.row, window, cx);
        } else {
            window.focus(&self.input.read(cx).focus_handle(cx), cx);
            cx.notify();
        }
    }

    fn confirmation_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dialog) = &self.confirm else {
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

    pub(super) fn confirm_overlay(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let dialog = self.confirm.as_ref()?;
        let label = &dialog.row.label;
        let title = t!("launcher.confirm_action", action = label.as_str()).into_owned();
        let cancel = dialog_button(
            "launcher-power-cancel",
            t!("confirm.cancel").into_owned().into(),
            false,
            false,
        )
        .track_focus(&dialog.cancel)
        .when(dialog.cancel.is_focused(window), |d| {
            d.border_color(theme::signal())
        })
        .on_click(cx.listener(|this, _, w, cx| this.finish_confirmation(false, w, cx)));
        let danger = matches!(
            dialog.row.target,
            Target::System("signout" | "restart" | "shutdown")
        );
        let confirm = dialog_button("launcher-power-confirm", label.clone().into(), true, danger)
            .track_focus(&dialog.confirm)
            .on_click(cx.listener(|this, _, w, cx| this.finish_confirmation(true, w, cx)));
        Some(
            div()
                .id("launcher-power-veil")
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .bg(theme::veil())
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|this, _, w, cx| this.finish_confirmation(false, w, cx)))
                .child(crate::motion::appear(
                    dialog_surface("launcher-power-dialog")
                        .debug_selector(|| "launcher-power-dialog".into())
                        .a11y(gpui::Role::AlertDialog, title.clone())
                        .on_key_down(cx.listener(Self::confirmation_key))
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .text_size(theme::fs_15())
                                .font_weight(theme::FW_STRONG)
                                .child(title),
                        )
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .pt(theme::s_8())
                                .gap(theme::s_8())
                                .child(cancel)
                                .child(confirm),
                        ),
                    "launcher-confirm-appear",
                    0.,
                    -crate::motion::NUDGE,
                ))
                .into_any_element(),
        )
    }
}

/// Surface for the launcher's system-action confirmation.
fn dialog_surface(id: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .w(crate::theme::scaled_px(420.))
        .p(theme::s_20())
        .flex()
        .flex_col()
        .gap(theme::s_12())
        .rounded(theme::r_12())
        .bg(theme::overlay())
        .shadow(theme::elev_3())
        .ui_font()
        .text_size(theme::fs_14())
        .text_color(theme::text())
}

/// Dialog button: primary uses the accent color (danger for delete), the other is outlined.
fn dialog_button(
    id: &'static str,
    label: SharedString,
    primary: bool,
    danger: bool,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .a11y_button(label.clone())
        .h(theme::h_ctl())
        .px(theme::s_16())
        .flex()
        .items_center()
        .rounded(theme::r_8())
        .cursor_pointer()
        .when(primary && danger, |d| {
            d.bg(theme::danger()).text_color(theme::on_signal())
        })
        .when(primary && !danger, |d| {
            d.bg(theme::signal()).text_color(theme::on_signal())
        })
        .when(!primary, |d| {
            d.border_1()
                .border_color(theme::line_strong())
                .hover(|s| s.bg(theme::wash()))
        })
        .child(label)
}
