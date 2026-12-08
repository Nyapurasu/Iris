//! Tracks the private copy opened by an editor and asks before writing its changes back.
use std::fs::{self, File, OpenOptions};
use std::os::windows::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::os::windows::io::{AsRawHandle as _, OwnedHandle};
use std::time::{Duration, SystemTime};

use gpui::{ClickEvent, Context, FocusHandle, Window, prelude::*};
use rust_i18n::t;
use windows::Win32::Foundation::{GENERIC_READ, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Storage::FileSystem::{
    DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FileDispositionInfo, SetFileInformationByHandle,
};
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

fn stamp(file: &File) -> Option<(u64, SystemTime)> {
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return None;
    }
    Some((metadata.len(), metadata.modified().ok()?))
}

fn office_lock(path: &std::path::Path) -> bool {
    // Office and LibreOffice keep an owner file for the document, even during a safe-save
    // rename when the original file can be opened without sharing.
    path.parent().is_some_and(|parent| {
        fs::read_dir(parent)
            .into_iter()
            .flatten()
            .flatten()
            .any(|entry| {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                name.starts_with("~$") || name.starts_with(".~lock.")
            })
    })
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
    if !copy.path.starts_with(&copy.root) || office_lock(&copy.path) {
        return false;
    }
    // Keep writes and renames out between verification and marking this exact file for deletion.
    // Open the final component itself, so an editor-created link is never followed for deletion.
    let Ok(file) = OpenOptions::new()
        .access_mode(GENERIC_READ.0 | DELETE.0)
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(&copy.path)
    else {
        return false;
    };
    if !file.metadata().is_ok_and(|meta| {
        meta.is_file() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0
    }) || archive_tools::digest_file(&file).ok() != Some(digest)
    {
        return false;
    }
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: the file was opened with DELETE access, and the buffer is valid for the call.
    if unsafe {
        SetFileInformationByHandle(
            HANDLE(file.as_raw_handle()),
            FileDispositionInfo,
            (&raw const disposition).cast(),
            std::mem::size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    }
    .is_err()
    {
        return false;
    }
    drop(file);
    // Prune only empty folders we created for the member's path. Leave other editor outputs alone.
    for folder in copy
        .path
        .ancestors()
        .skip(1)
        .take_while(|folder| folder.starts_with(&copy.root))
    {
        if fs::remove_dir(folder).is_err() {
            break;
        }
    }
    true
}

impl ArchivePage {
    #[expect(
        clippy::too_many_lines,
        reason = "describes the operation and its completion in one place"
    )]
    pub(super) fn watch_edit(copy: EditCopy, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |page, cx| {
            let mut last = None;
            let mut known = copy.original_stamp;
            let mut check_after_release = false;
            let mut saw_running_process = false;
            let mut office_samples = 0u8;
            let mut saw_office_owner = false;
            loop {
                cx.background_executor().timer(Duration::from_secs(2)).await;
                let page_exists = page.update(cx, |_, _| ()).is_ok();
                let process = copy.editor.as_ref().and_then(process_running);
                saw_running_process |= process == Some(true);
                if !page_exists && !saw_running_process && !saw_office_owner && office_samples == 0
                {
                    return;
                }
                let path = copy.path.clone();
                let process_finished = saw_running_process && process == Some(false);
                let may_finish = process_finished || saw_office_owner;
                let (office_owner, sample) = cx
                    .background_executor()
                    .spawn(async move {
                        if office_lock(&path) {
                            return (true, None);
                        }
                        let sample = (|| {
                            // Exclude writers without treating a background reader as an editor.
                            let file = OpenOptions::new()
                                .read(true)
                                .share_mode((FILE_SHARE_READ | FILE_SHARE_DELETE).0)
                                .open(path)
                                .ok()?;
                            let observed = stamp(&file)?;
                            let digest = if last == Some(observed)
                                && (may_finish || observed != known || check_after_release)
                            {
                                archive_tools::digest_file(&file).ok()
                            } else {
                                None
                            };
                            Some((observed, digest))
                        })();
                        (false, sample)
                    })
                    .await;
                office_samples = if office_owner {
                    office_samples.saturating_add(1)
                } else {
                    0
                };
                saw_office_owner |= office_samples >= 2;
                let Some((observed, digest)) = sample else {
                    last = None;
                    check_after_release = true;
                    continue;
                };
                last = Some(observed);
                let Some(digest) = digest else {
                    continue;
                };
                known = observed;
                check_after_release = false;
                if digest == copy.original_digest {
                    // A sharing violation can be an antivirus scan or the launcher's short lock.
                    // An unchanged copy is removed only after observing a document or editor exit.
                    if may_finish {
                        let removed = cx
                            .background_executor()
                            .spawn(async move {
                                if !delete_copy(&copy, digest) {
                                    return Some(copy);
                                }
                                None
                            })
                            .await;
                        if removed.is_some() {
                            // The editor may have reopened or replaced it after the comparison.
                            // Keep that copy so a later opening can recover it.
                            log::debug!("archive: could not remove the unchanged editor copy");
                        }
                        return;
                    }
                    continue;
                }
                if process == Some(true) && !may_finish {
                    // A long-lived editor can save several times before it closes.
                    continue;
                }
                let _ = page.update_in(cx, |page, window, cx| {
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
                    let _ = window;
                    cx.notify();
                });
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
        let page = cx.weak_entity();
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
            .on_cancel(move |window, cx| {
                let _ = page.update(cx, |page, cx| page.resolve_edit(false, window, cx));
            })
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
                        page.resolve_edit(true, window, cx);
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
                    if delete_copy(&pending.copy, pending.digest) {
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

    fn resolve_edit(&mut self, update: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pending) = self.edits.pop_front() else {
            return;
        };
        if let Some(previous) = pending.previous_focus.as_ref() {
            window.focus(previous, cx);
        }
        if !update {
            self.notice =
                Some(t!("archive.copy_location", path = pending.copy.path.display()).into_owned());
            cx.notify();
            return;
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
            let result = (|| {
                // Hold a read handle denying writers until the confirmed version is in the archive.
                let checked = OpenOptions::new()
                    .read(true)
                    .share_mode(FILE_SHARE_READ.0)
                    .open(&edit.path)
                    .ok();
                let Some(checked) = checked
                    .filter(|file| archive_tools::digest_file(file).ok() == Some(pending.digest))
                else {
                    return Err(archive_tools::ArchiveError::Component {
                        message: t!("archive.edit_copy_changed").into_owned(),
                        unsupported: false,
                    });
                };
                let result = archive_tools::replace_member(
                    &path,
                    &edit.path,
                    &edit.member,
                    archive_stamp,
                    &meter.view.cancel,
                    &|bytes| encoding.decode(shell.as_ref(), bytes),
                );
                drop(checked);
                if result.is_ok() && !meter.cancelled() {
                    delete_copy(&edit, pending.digest);
                }
                result
            })();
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
