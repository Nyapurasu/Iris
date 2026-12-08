//! Settings > About > "Remove Iris from this PC": a danger button and a confirmation dialog that
//! lists what goes (from `uninstall::plan`, so it matches what runs), with "Keep my settings".
//!
//! Confirming starts `arke --uninstall --wait-pid <this process>` and quits; that process removes
//! everything once this one is gone and shows the summary (`uninstall.rs`).

use gpui::{App, ClickEvent, Context, FocusHandle, KeyBinding, Window, actions, div, prelude::*};
use rust_i18n::t;

use super::settings_panel::{SettingsPanel, card};
use crate::assets::Icon;
use crate::components::{Button, ButtonVariant, Dialog, DialogButtons, DialogWidth, error_line};
use crate::theme;
use crate::uninstall::{self, Step};

actions!(workspace, [CancelUninstall]);

const CONTEXT: &str = "UninstallDialog";

pub(super) fn bind_keys(cx: &mut App) {
    // Tab staying in the dialog (#322) is the dialog's own (`components::dialog`).
    cx.bind_keys([KeyBinding::new("escape", CancelUninstall, Some(CONTEXT))]);
}

/// The open confirmation.
pub(super) struct UninstallAsk {
    checking: bool,
    keep_settings: bool,
    discard_edits: bool,
    /// Whether the search service is installed; `None` until Windows answered.
    machine: Option<uninstall::Machine>,
    edits: Vec<std::path::PathBuf>,
    /// Starting the removal failed.
    error: Option<String>,
    focus: FocusHandle,
}

/// Settings > About row.
pub(super) fn uninstall_card(cx: &mut Context<SettingsPanel>) -> gpui::AnyElement {
    card(
        Icon::Trash,
        t!("uninstall.title"),
        Some(t!("uninstall.desc")),
        // Outlined in the danger color: destructive, without shouting next to the other cards.
        Button::new("uninstall-open", t!("uninstall.button").into_owned())
            .variant(ButtonVariant::DangerOutline)
            .key_stop()
            .on_click(
                cx.listener(|this, _: &ClickEvent, window, cx| this.ask_uninstall(window, cx)),
            )
            .into_any_element(),
    )
}

impl SettingsPanel {
    /// Opens the confirmation and asks Windows in the background whether the search service is
    /// installed.
    pub(super) fn ask_uninstall(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        self.uninstall.show(UninstallAsk {
            checking: false,
            keep_settings: false,
            discard_edits: false,
            machine: None,
            edits: Vec::new(),
            error: None,
            focus,
        });
        let (tx, rx) = flume::bounded(1);
        crate::explorer::spawn_thread("uninstall-service-check", move || {
            let machine = uninstall::Machine::detect(iris_indexd::client::needs_uninstall());
            let edits = uninstall::pending_edits();
            let _ = tx.send((machine, edits));
        });
        cx.spawn(async move |this, cx| {
            if let Ok((machine, edits)) = rx.recv_async().await {
                let _ = this.update(cx, |this, cx| {
                    if let Some(ask) = this.uninstall.as_mut() {
                        match edits {
                            Ok(edits) => {
                                ask.machine = machine;
                                ask.edits = edits;
                            }
                            Err(error) => ask.error = Some(error.to_string()),
                        }
                        cx.notify();
                    }
                });
            }
        })
        .detach();
        cx.notify();
    }

    /// Esc, Cancel or a press outside: the confirmation fades out.
    fn cancel_uninstall(
        &mut self,
        _: &CancelUninstall,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.uninstall.as_ref().is_some_and(|a| a.checking) {
            return;
        }
        let focus = self.focus.clone();
        crate::components::DialogSlot::dismiss(
            self,
            |this| &mut this.uninstall,
            Some((&focus, window)),
            cx,
        );
    }

    fn toggle_keep_settings(&mut self, cx: &mut Context<Self>) {
        if let Some(ask) = self.uninstall.as_mut() {
            ask.keep_settings = !ask.keep_settings;
            cx.notify();
        }
    }

    /// "Remove Iris": hands over to `arke --uninstall` and quits.
    fn confirm_uninstall(&mut self, cx: &mut Context<Self>) {
        let Some(ask) = self.uninstall.as_mut() else {
            return;
        };
        if ask.checking {
            return;
        }
        ask.checking = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            loop {
                let choice = cx
                    .background_executor()
                    .spawn(async {
                        uninstall::busy::decide(true, !cfg!(test), || {
                            uninstall::busy::Busy::read(true)
                        })
                    })
                    .await;
                let again = this
                    .update(cx, |this, cx| {
                        let Some(ask) = this.uninstall.as_mut().filter(|a| a.checking) else {
                            return false;
                        };
                        let force = choice == uninstall::busy::Choice::Force;
                        if choice == uninstall::busy::Choice::Ready
                            && (crate::update_quiet::ops_running(cx)
                                || uninstall::busy::work_active())
                        {
                            return true;
                        }
                        ask.checking = false;
                        if choice != uninstall::busy::Choice::Cancel {
                            match uninstall::start_from_app(
                                ask.keep_settings,
                                ask.discard_edits,
                                force,
                            ) {
                                Ok(()) => crate::update_quiet::quit(
                                    crate::update_quiet::QuitReason::Other,
                                    cx,
                                ),
                                Err(err) => {
                                    ask.error = Some(
                                        t!("uninstall.start_failed", error = err.to_string())
                                            .into_owned(),
                                    );
                                }
                            }
                        }
                        cx.notify();
                        false
                    })
                    .unwrap_or(false);
                if !again {
                    break;
                }
            }
        })
        .detach();
    }

    /// The confirmation over the settings page (or one cancelled, fading out), or `None` when
    /// closed.
    pub(super) fn render_uninstall_dialog(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        self.uninstall
            .render(|ask, _| Some(Self::uninstall_dialog(ask, cx)))
            .map(IntoElement::into_any_element)
    }

    #[expect(
        clippy::too_many_lines,
        reason = "the confirmation lays out its controls and recovery choices together"
    )]
    fn uninstall_dialog(ask: &UninstallAsk, cx: &mut Context<Self>) -> Dialog {
        let steps = ask
            .machine
            .as_ref()
            .map_or_default(|machine| uninstall::plan(machine, ask.keep_settings));
        let items = steps
            .iter()
            .filter(|s| !matches!(s, Step::QuitArke))
            .map(|step| {
                let kept = matches!(
                    step,
                    Step::KeepSettings(_) | Step::KeepExe(_) | Step::LeaveToSetup
                );
                div()
                    .flex()
                    .gap(theme::s_8())
                    .child(
                        div()
                            .flex_none()
                            .w(crate::theme::scaled_px(12.))
                            .text_color(theme::text_subtle())
                            .child(if kept { "–" } else { "•" }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .when(kept, |d| d.text_color(theme::text_muted()))
                            .child(uninstall::label(step)),
                    )
            })
            .collect::<Vec<_>>();
        let has_service = steps.contains(&Step::RemoveService);
        let keep = ask.keep_settings;
        Dialog::new(
            "uninstall-dialog",
            t!("uninstall.confirm_title").into_owned(),
        )
        .alert(true)
        .width(DialogWidth::Form)
        .message(t!("uninstall.intro").into_owned())
        .key_context(CONTEXT)
        .focus_scope(&ask.focus)
        .on_action(cx.listener(Self::cancel_uninstall))
        .on_dismiss(cx.listener(|this, _: &gpui::MouseDownEvent, window, cx| {
            this.cancel_uninstall(&CancelUninstall, window, cx);
        }))
        .child(div().flex().flex_col().gap(theme::s_6()).children(items))
        .child(
            div()
                .pt(theme::s_4())
                .flex()
                .flex_col()
                .gap(theme::s_4())
                .child(super::report_page::check_row(
                    "uninstall-keep",
                    t!("uninstall.keep"),
                    keep,
                    {
                        let panel = cx.entity().downgrade();
                        move |cx| {
                            let _ = panel.update(cx, Self::toggle_keep_settings);
                        }
                    },
                ))
                .child(
                    theme::type_caption(div().pl(theme::icon() + theme::s_8()))
                        .child(t!("uninstall.keep_desc").into_owned()),
                ),
        )
        .children(
            ask.edits
                .iter()
                .take(5)
                .map(|p| theme::type_caption(div()).child(p.display().to_string())),
        )
        .when(!ask.edits.is_empty(), |d| {
            d.child(super::report_page::check_row(
                "uninstall-discard-edits",
                t!("uninstall.discard_edits"),
                ask.discard_edits,
                {
                    let panel = cx.weak_entity();
                    move |cx| {
                        let _ = panel.update(cx, |panel, cx| {
                            if let Some(ask) = panel.uninstall.as_mut() {
                                ask.discard_edits = !ask.discard_edits;
                                cx.notify();
                            }
                        });
                    }
                },
            ))
        })
        .child(
            theme::type_detail(div())
                .when(has_service, |d| {
                    d.child(div().child(t!("uninstall.uac_note").into_owned()))
                })
                .child(div().child(t!("uninstall.closes_note").into_owned())),
        )
        .children(ask.error.clone().map(error_line))
        .buttons(
            DialogButtons::new(
                Button::new("uninstall-cancel", t!("confirm.cancel").into_owned()).on_click(
                    cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.cancel_uninstall(&CancelUninstall, window, cx);
                    }),
                ),
                Button::new("uninstall-confirm", t!("uninstall.ok").into_owned())
                    .disabled(ask.machine.is_none() || ask.checking)
                    .on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| this.confirm_uninstall(cx)),
                    ),
            )
            .danger(true),
        )
    }
}
