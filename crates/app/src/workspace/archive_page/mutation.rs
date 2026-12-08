//! Confirmation and failure dialogs for archive edits. The engine owns writes to the archive.
use super::*;
use crate::components::{Button, Dialog, DialogButtons};
use gpui::ClickEvent;

#[derive(Default)]
pub(super) enum Mutation {
    #[default]
    Idle,
    Delete(HashSet<String>, (u64, std::time::SystemTime)),
    Problem {
        reason: String,
        recovery: Option<PathBuf>,
    },
}

impl Mutation {
    pub(super) fn is_recovery_problem(&self) -> bool {
        matches!(
            self,
            Self::Problem {
                recovery: Some(_),
                ..
            }
        )
    }
    pub(super) fn is_open(&self) -> bool {
        !matches!(self, Self::Idle)
    }
}

impl ArchivePage {
    pub(super) fn modal_active(&self) -> bool {
        self.prompt.is_some()
            || self.destination.is_some()
            || self.pending_add.is_some()
            || self.mutation.is_open()
            || !self.edits.is_empty()
    }

    pub(super) fn read_only_reason(&self) -> Option<String> {
        let reason = if !matches!(self.kind, ArchiveKind::Zip | ArchiveKind::SevenZip) {
            "archive.read_only_format"
        } else if self.directory.encrypted || self.password.is_some() {
            "archive.read_only_encrypted"
        } else if self.directory.read_only {
            "archive.read_only_file"
        } else {
            return None;
        };
        Some(t!(reason).into_owned())
    }

    pub(super) fn problem(
        &mut self,
        reason: String,
        recovery: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.mutation.is_open() {
            self.mutation_return = window.focused(cx);
        }
        self.mutation = Mutation::Problem { reason, recovery };
        window.focus(&self.mutation_focus, cx);
        cx.notify();
    }

    pub(super) fn confirm_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let roots = self.selected_paths(cx).into_iter().collect::<HashSet<_>>();
        if roots.is_empty() || self.opening || self.sorting || self.reading || self.modal_active() {
            return;
        }
        if let Some(reason) = self.read_only_reason() {
            self.problem(reason, None, window, cx);
            return;
        }
        let Some(stamp) = self.directory.stamp else {
            self.problem(t!("archive.read_only_file").into_owned(), None, window, cx);
            return;
        };
        self.mutation_return = window.focused(cx);
        self.mutation = Mutation::Delete(roots, stamp);
        window.focus(&self.mutation_focus, cx);
        cx.notify();
    }

    pub(super) fn mutation_dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let weak = cx.weak_entity();
        let dismiss = move |window: &mut Window, cx: &mut App| {
            let _ = weak.update(cx, |page, cx| page.dismiss_mutation(window, cx));
        };
        let dialog = match &self.mutation {
            Mutation::Idle => return None,
            Mutation::Delete(roots, _) => Dialog::new(
                "archive-delete-confirm",
                t!("archive.confirm_delete", count = roots.len()).into_owned(),
            )
            .message(t!("archive.confirm_delete_body").into_owned())
            .buttons(
                DialogButtons::new(
                    Button::new("archive-delete-cancel", t!("confirm.cancel").into_owned())
                        .on_click(cx.listener(|page, _: &ClickEvent, window, cx| {
                            page.dismiss_mutation(window, cx);
                        })),
                    Button::new("archive-delete-ok", t!("menu.delete").into_owned()).on_click(
                        cx.listener(|page, _: &ClickEvent, window, cx| {
                            page.delete_members(window, cx);
                        }),
                    ),
                )
                .danger(true),
            ),
            Mutation::Problem { reason, recovery } => {
                let mut dialog = Dialog::new(
                    "archive-update-error",
                    t!("archive.cannot_update").into_owned(),
                )
                .message(reason.clone());
                if let Some(path) = recovery {
                    let text = path.display().to_string();
                    dialog = dialog
                        .child(t!("archive.copy_location", path = text.as_str()).into_owned())
                        .child(
                            Button::new(
                                "archive-copy-recovery-path",
                                t!("menu.copy_path").into_owned(),
                            )
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                    text.clone(),
                                ));
                            }),
                        );
                }
                dialog.buttons(
                    gpui::div().flex().justify_end().child(
                        Button::new("archive-problem-close", t!("toast.close").into_owned())
                            .variant(crate::components::ButtonVariant::Primary)
                            .key_stop()
                            .on_click(cx.listener(|page, _: &ClickEvent, window, cx| {
                                page.dismiss_mutation(window, cx);
                            })),
                    ),
                )
            }
        };
        Some(
            dialog
                .focus_scope(&self.mutation_focus)
                .on_cancel(dismiss)
                .into_any_element(),
        )
    }

    fn dismiss_mutation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.mutation = Mutation::Idle;
        window.focus(
            &self
                .mutation_return
                .take()
                .unwrap_or_else(|| self.focus.clone()),
            cx,
        );
        cx.notify();
    }

    fn delete_members(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Mutation::Delete(roots, stamp) = std::mem::take(&mut self.mutation) else {
            return;
        };
        window.focus(
            &self
                .mutation_return
                .take()
                .unwrap_or_else(|| self.focus.clone()),
            cx,
        );
        self.opening = true;
        self.notice = Some(t!("menu.delete").into_owned());
        let meter = self.begin_work(cx);
        let path = self.path.clone();
        let shell = std::sync::Arc::clone(&self.shell);
        let encoding = self.encoding;
        let (tx, rx) = flume::bounded(1);
        crate::platform::spawn_thread("archive-delete", move || {
            let result =
                archive_tools::delete_members(&path, roots, stamp, &meter.view.cancel, &|bytes| {
                    encoding.decode(&*shell, bytes)
                });
            let _ = tx.send(result);
        });
        cx.spawn_in(window, async move |page, cx| {
            let result = rx.recv_async().await;
            let _ = page.update_in(cx, |page, window, cx| {
                page.opening = false;
                page.notice = None;
                page.work_meter = None;
                match result {
                    Ok(Ok(())) => page.reload(None, window, cx),
                    Ok(Err(error)) => page.problem(error.to_string(), None, window, cx),
                    Err(_) => {
                        page.problem(t!("archive.component_error").into_owned(), None, window, cx);
                    }
                }
            });
        })
        .detach();
        cx.notify();
    }
}
