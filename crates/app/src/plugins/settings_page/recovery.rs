//! Local review of interrupted writes, independent of a plugin's installation or grants.

use crate::assets::Icon;
use crate::plugins::{Host, file_operations::journal};
use crate::workspace::settings_panel::{card, group, text_button};
use gpui::{AnyElement, App, div, prelude::*};
use rust_i18n::t;
use std::borrow::Cow;

#[derive(Default)]
pub(in crate::plugins) struct Recovery {
    generation: Option<u64>,
    busy: bool,
    pending: Vec<journal::PendingReview>,
}

pub(super) fn section(cx: &mut App) -> Option<AnyElement> {
    let host = cx.global::<Host>();
    let root = host.file_operations.journal_root()?;
    let state = &host.recovery;
    if !state.busy && state.generation != Some(journal::generation()) {
        cx.defer(refresh);
    }
    let state = &cx.global::<Host>().recovery;
    if state.pending.is_empty() {
        return None;
    }
    let rows = state
        .pending
        .iter()
        .map(|entry| {
            let id = entry.id.clone();
            let record = root.join(format!("{id}.json"));
            let first = entry
                .first
                .as_ref()
                .map_or_else(String::new, |(source, dest)| {
                    format!("{} → {}", source.display(), dest.display())
                });
            let mut actions = div().flex().items_center().gap(crate::theme::s_4());
            actions = actions.child(text_button(
                "plugin-review-receipt",
                t!("plugins.show_receipt"),
                move |_, _, cx| {
                    use crate::shell::Shell as _;
                    let record = record.clone();
                    cx.background_executor()
                        .spawn(async move {
                            if let Err(error) =
                                crate::platform::SystemShell.reveal_in_explorer(&record, true)
                            {
                                log::warn!("Cannot reveal plugin receipt: {error}");
                            }
                        })
                        .detach();
                },
            ));
            if !state.busy {
                actions = actions.child(text_button(
                    "plugin-review-done",
                    t!("plugins.mark_reviewed"),
                    move |_, _, cx| {
                        load(Some(id.clone()), cx);
                    },
                ));
            }
            div()
                .id(gpui::SharedString::from(entry.id.clone()))
                .child(card(
                    Icon::Info,
                    gpui::SharedString::from(format!(
                        "{} · {}",
                        entry.plugin,
                        t!("plugins.receipt_items", count = entry.count)
                    )),
                    Some(Cow::Owned(first)),
                    actions.into_any_element(),
                ))
                .into_any_element()
        })
        .collect();
    Some(group(Some(t!("plugins.unresolved_writes")), rows))
}

fn refresh(cx: &mut App) {
    if cx.global::<Host>().recovery.generation != Some(journal::generation()) {
        load(None, cx);
    }
}

fn load(acknowledge: Option<String>, cx: &mut App) {
    let host = cx.global_mut::<Host>();
    let Some(root) = host.file_operations.journal_root() else {
        return;
    };
    if host.recovery.busy {
        return;
    }
    host.recovery.busy = true;
    let generation = journal::generation();
    cx.spawn(async move |cx| {
        let result = cx
            .background_executor()
            .spawn(async move {
                if let Some(id) = acknowledge {
                    journal::acknowledge(&root, &id)?;
                }
                journal::pending(&root)
            })
            .await;
        cx.update(|cx| {
            let host = cx.global_mut::<Host>();
            host.recovery.busy = false;
            host.recovery.generation = Some(generation);
            match result {
                Ok(pending) => host.recovery.pending = pending,
                Err(error) => host.error = Some(error.to_string()),
            }
            cx.refresh_windows();
        });
    })
    .detach();
}
