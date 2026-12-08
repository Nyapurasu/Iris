//! Tracks the private copy opened by an editor and asks before writing its changes back.
use iris_core::archive::wire::{EditReply, EditRequest, path_to_wire as path};
use std::os::windows::io::{AsRawHandle as _, OwnedHandle};
use std::time::{Duration, SystemTime};

use gpui::{ClickEvent, Context, FocusHandle, Window, prelude::*};
use rust_i18n::t;
use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::System::Threading::WaitForSingleObject;

use super::{
    ArchivePage,
    archive_tools::{self, EditCopy},
};
use crate::components::{Button, Dialog, DialogButtons};

pub(super) struct PendingEdit {
    copy: EditCopy,
    digest: [u8; 32],
    previous_focus: Option<FocusHandle>,
}

fn process_running(handle: &OwnedHandle) -> Option<bool> {
    // SAFETY: the process handle remains owned by the edit session during the query.
    match unsafe { WaitForSingleObject(HANDLE(handle.as_raw_handle()), 0) } {
        WAIT_TIMEOUT => Some(true),
        WAIT_OBJECT_0 => Some(false),
        _ => None,
    }
}

fn delete_copy(copy: &EditCopy, digest: [u8; 32]) -> bool {
    matches!(
        copy.engine.call(
            EditRequest::Discard(path(&copy.root), path(&copy.path), digest),
            &false.into(),
            &|_| String::new()
        ),
        Ok(EditReply::Removed)
    )
}

fn write_back(
    edit: &EditCopy,
    digest: [u8; 32],
    archive: &std::path::Path,
    archive_stamp: (u64, SystemTime),
    encoding: archive_tools::NameEncoding,
    shell: &dyn crate::shell::Shell,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<(), archive_tools::ArchiveError> {
    match edit.engine.call(
        EditRequest::Commit {
            root: path(&edit.root),
            member: path(&edit.path),
            archive: path(archive),
            name: edit.member.clone(),
            stamp: archive_stamp,
            digest,
        },
        cancel,
        &|bytes| encoding.decode(shell, bytes),
    )? {
        EditReply::Done => Ok(()),
        _ => Err(archive_tools::ArchiveError::Component {
            message: t!("archive.edit_copy_changed").into_owned(),
            unsupported: false,
        }),
    }
}

fn delete_after_release(edit: &EditCopy, digest: [u8; 32]) -> bool {
    for delay in [0, 100, 400, 1000] {
        if delay != 0 {
            std::thread::sleep(Duration::from_millis(delay));
        }
        if delete_copy(edit, digest) || !edit.path.try_exists().unwrap_or(true) {
            return true;
        }
    }
    false
}

async fn finish_after_tab_closed(
    copy: EditCopy,
    digest: [u8; 32],
    archive: &std::path::Path,
    encoding: archive_tools::NameEncoding,
    shell: std::sync::Arc<dyn crate::shell::Shell>,
    cx: &mut gpui::AsyncWindowContext,
) {
    use gpui::{PromptButton, PromptLevel};
    let location = t!("archive.copy_location", path = copy.path.display()).into_owned();
    let reason = if let Some(stamp) = copy.archive_stamp {
        let question = t!(
            "archive.update_member",
            name = copy.member.as_str(),
            archive = archive.display()
        )
        .into_owned();
        let answer = cx
            .prompt(
                PromptLevel::Info,
                &question,
                Some(&location),
                &[
                    PromptButton::ok(t!("archive.update").into_owned()),
                    PromptButton::new(t!("archive.discard_copy").into_owned()),
                ],
            )
            .await;
        let archive = archive.to_owned();
        let result = cx
            .background_executor()
            .spawn(async move {
                match answer {
                    Ok(0) => write_back(
                        &copy,
                        digest,
                        &archive,
                        stamp,
                        encoding,
                        shell.as_ref(),
                        &false.into(),
                    )
                    .err()
                    .map(|e| e.to_string()),
                    Ok(1) if !delete_after_release(&copy, digest) => {
                        Some(t!("archive.edit_copy_changed").into_owned())
                    }
                    _ => None,
                }
            })
            .await;
        let Some(reason) = result else { return };
        reason
    } else {
        t!("archive.cannot_update").into_owned()
    };
    let _ = cx
        .prompt(
            PromptLevel::Warning,
            &reason,
            Some(&location),
            &[PromptButton::ok(t!("toast.close").into_owned())],
        )
        .await;
}

impl ArchivePage {
    #[expect(
        clippy::too_many_lines,
        reason = "describes the operation and its completion in one place"
    )]
    pub(super) fn watch_edit(
        copy: EditCopy,
        archive: std::path::PathBuf,
        encoding: archive_tools::NameEncoding,
        shell: std::sync::Arc<dyn crate::shell::Shell>,
        page: gpui::WeakEntity<Self>,
        cx: &gpui::AsyncWindowContext,
    ) {
        cx.spawn(async move |cx| {
            use std::sync::atomic::Ordering;
            let started = cx.background_executor().now();
            let mut saw_running_process = false;
            let mut reused_editor = None;
            let events = copy.watch.events.clone();
            let mut interval = 2;
            let mut last = None;
            let mut known = copy.original_stamp;
            let mut check_after_release = false;
            let mut copy = copy;
            let mut saw_office_owner = false;
            let mut unavailable_since = None;
            loop {
                // With no identifiable editor, a stable copy needs no periodic disk reads.
                // The watcher wakes on saves. A later logon can reclaim an unobservable close.
                let changed = if interval >= 60
                    && copy.watch.armed()
                    && !saw_running_process
                    && !saw_office_owner
                    && unavailable_since.is_none()
                {
                    events.recv_async().await.is_ok()
                } else {
                    let timer = cx
                        .background_executor()
                        .timer(Duration::from_secs(interval));
                    futures_lite::future::race(
                        async {
                            timer.await;
                            false
                        },
                        async { events.recv_async().await.is_ok() },
                    )
                    .await
                };
                if changed {
                    cx.background_executor()
                        .timer(Duration::from_millis(250))
                        .await;
                    while events.try_recv().is_ok() {}
                    interval = 2;
                }

                if reused_editor.is_none()
                    && (changed
                        || cx.background_executor().now().duration_since(started)
                            <= Duration::from_secs(12))
                {
                    let path = copy.path.clone();
                    reused_editor = cx
                        .background_executor()
                        .spawn(
                            async move { iris_platform::windows::foreground_file_process(&path) },
                        )
                        .await;
                    saw_running_process |= reused_editor.is_some();
                }
                let process = reused_editor
                    .as_ref()
                    .or(copy.editor.as_ref())
                    .and_then(process_running);
                saw_running_process |= process == Some(true)
                    && cx.background_executor().now().duration_since(started)
                        >= Duration::from_secs(2);
                let process_finished = saw_running_process && process == Some(false);
                saw_office_owner |= copy.watch.owner_seen.load(Ordering::Acquire);
                let may_finish = process_finished || saw_office_owner;
                let req = EditRequest::Probe {
                    root: path(&copy.root),
                    member: path(&copy.path),
                    original: copy.original_digest,
                    previous: last,
                    known,
                    released: check_after_release,
                    finish: may_finish,
                };
                let (returned, result) = cx
                    .background_executor()
                    .spawn(async move {
                        let result = copy.engine.call(req, &false.into(), &|_| String::new());
                        (copy, result)
                    })
                    .await;
                copy = returned;
                if matches!(result, Ok(EditReply::Removed)) {
                    return;
                }
                let office_owner = matches!(result, Ok(EditReply::Owner));
                saw_office_owner |= office_owner;
                let Ok(EditReply::Sample(observed, digest)) = result else {
                    interval = (interval * 2).min(if office_owner { 8 } else { 60 });
                    let since = *unavailable_since.get_or_insert_with(std::time::Instant::now);
                    if since.elapsed() >= Duration::from_secs(30)
                        && matches!(result, Ok(EditReply::Missing))
                    {
                        let path = copy.path.clone();
                        let root = copy.root.clone();
                        let gone = cx
                            .background_executor()
                            .spawn(async move {
                                if matches!(path.try_exists(), Ok(false)) {
                                    let _ = std::fs::remove_file(root.with_extension("baseline"));
                                    for dir in path
                                        .ancestors()
                                        .skip(1)
                                        .take_while(|p| p.starts_with(&root))
                                    {
                                        if std::fs::remove_dir(dir).is_err() {
                                            break;
                                        }
                                    }
                                    return true;
                                }
                                false
                            })
                            .await;
                        if gone {
                            return;
                        }
                    }
                    if office_owner || matches!(result, Ok(EditReply::Missing)) {
                        last = None;
                    }
                    check_after_release = !may_finish;
                    continue;
                };
                unavailable_since = None;
                let stable = last == Some(observed);
                last = Some(observed);
                interval = if stable && !changed && !check_after_release && !may_finish {
                    (interval * 2).min(if process == Some(true) { 8 } else { 60 })
                } else {
                    2
                };
                let Some(digest) = digest else {
                    continue;
                };
                known = observed;
                check_after_release = false;
                if digest == copy.original_digest {
                    continue;
                }
                if !may_finish && process == Some(true) {
                    // A long-lived editor can save several times before it closes.
                    continue;
                }
                let mut completed = Some(copy);
                let _ = page.update(cx, |page, cx| {
                    let Some(copy) = completed.take() else { return };
                    if copy.archive_stamp.is_some() && page.read_only_reason().is_none() {
                        page.edits.push_back(PendingEdit {
                            copy,
                            digest,
                            previous_focus: None,
                        });
                    } else {
                        let reason = page
                            .read_only_reason()
                            .unwrap_or_else(|| t!("archive.read_only_file").into_owned());
                        page.read_only_edits.push_back((reason, copy.path));
                    }
                    cx.notify();
                });
                if let Some(copy) = completed {
                    finish_after_tab_closed(copy, digest, &archive, encoding, shell, cx).await;
                }
                return;
            }
        })
        .detach();
    }

    pub(super) fn show_pending_edit_problem(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        if self.mutation.is_open() {
            return None;
        }
        let (reason, path) = self.read_only_edits.pop_front()?;
        self.problem(reason, Some(path), window, cx);
        self.mutation_dialog(cx)
    }

    pub(super) fn edit_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let edit = self.edits.front_mut()?;
        if !self.edit_focus.contains_focused(window, cx) {
            edit.previous_focus = window.focused(cx);
            window.focus(&self.edit_focus, cx);
        }
        let archive = self
            .path
            .file_name()
            .unwrap_or(self.path.as_os_str())
            .to_string_lossy();
        let file = edit
            .copy
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        Some(
            Dialog::new(
                "archive-update-member",
                t!(
                    "archive.update_member",
                    name = file.as_ref(),
                    archive = archive.as_ref()
                )
                .into_owned(),
            )
            .focus_scope(&self.edit_focus)
            .child(t!("archive.update_member_body").into_owned())
            .buttons(DialogButtons::new(
                Button::new(
                    "archive-discard-copy",
                    t!("archive.discard_copy").into_owned(),
                )
                .on_click(
                    cx.listener(|page, _: &ClickEvent, window, cx| page.discard_edit(window, cx)),
                ),
                Button::new("archive-confirm-update", t!("archive.update").into_owned())
                    .disabled(self.reading || self.opening || self.sorting)
                    .on_click(cx.listener(|page, _: &ClickEvent, window, cx| {
                        page.update_archive(window, cx);
                    })),
            ))
            .into_any_element(),
        )
    }

    fn discard_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pending) = self.edits.pop_front() else {
            return;
        };
        if let Some(previous) = pending.previous_focus.as_ref() {
            window.focus(previous, cx);
        }
        cx.spawn_in(window, async move |page, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    if delete_after_release(&pending.copy, pending.digest) {
                        None
                    } else {
                        Some(pending.copy.path)
                    }
                })
                .await;
            if let Some(path) = result {
                let _ = page.update(cx, |page, cx| {
                    page.notice =
                        Some(t!("archive.copy_location", path = path.display()).into_owned());
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn update_archive(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pending) = self.edits.pop_front() else {
            return;
        };
        if let Some(previous) = pending.previous_focus.as_ref() {
            window.focus(previous, cx);
        }
        let Some(archive_stamp) = pending.copy.archive_stamp else {
            return;
        };
        let path = self.path.clone();
        let encoding = self.encoding;
        let shell = std::sync::Arc::clone(&self.shell);
        let (tx, rx) = flume::bounded(1);
        let meter = self.begin_work(cx);
        self.opening = true;
        self.notice = Some(t!("archive.update").into_owned());
        crate::platform::spawn_thread("archive-replace", move || {
            let edit = pending.copy;
            let result = write_back(
                &edit,
                pending.digest,
                &path,
                archive_stamp,
                encoding,
                shell.as_ref(),
                &meter.view.cancel,
            );
            let _ = tx.send((result, edit.path));
        });
        cx.spawn_in(window, async move |page, cx| {
            if let Ok((result, edited)) = rx.recv_async().await {
                let _ = page.update_in(cx, |page, window, cx| {
                    page.opening = false;
                    let cancelled = page
                        .work_meter
                        .take()
                        .is_some_and(|meter| meter.cancelled());
                    page.notice = None;
                    if let Err(error) = result {
                        page.read_only_edits.push_back((error.to_string(), edited));
                    } else if cancelled {
                        page.notice =
                            Some(t!("archive.copy_location", path = edited.display()).into_owned());
                    } else {
                        page.reload(None, window, cx);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }
}
