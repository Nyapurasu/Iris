//! The file operations the app runs: copies and moves Iris has settled, with its own fast paths
//! for what they can take and the copy engine for the rest, recycling and permanent deletes,
//! and operations run as administrator; and how their parts' results and undo steps merge.

use std::os::windows::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use windows::Win32::Foundation::ERROR_CANCELLED;
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

use super::engine::{Elevated, EngineUndo, perform_recorded};
use super::recycle::{ask_over, recycle_tracked};
use super::{Com, HIDE_PROGRESS, WINDOWS_ASKS, run_on_sta};
use crate::error::PlatformError;
use crate::types::WindowRef;
use crate::types::{FileOp, ItemFailure, Landing, OpOutcome, Placed, PutBack, SettledOp, Undo};
use crate::windows::{fast_copy, fast_move, fast_recycle, purge};

/// Runs a file operation. `silent` suppresses all dialogs, including the permanent
/// delete confirmation; tests only.
pub fn perform(
    op: &FileOp,
    owner: Option<WindowRef>,
    silent: bool,
) -> Result<OpOutcome, PlatformError> {
    perform_undoable(op, owner, silent).0
}

/// Runs a file operation and records how to undo it. A copy or move goes under the items' own
/// names: one whose name is taken is refused ([`SettledOp::unchecked`]), never replaced, and
/// Windows asks nothing about it.
pub fn perform_undoable(
    op: &FileOp,
    owner: Option<WindowRef>,
    silent: bool,
) -> (Result<OpOutcome, PlatformError>, Option<Undo>) {
    let _watches = iris_core::watches::hold(op.leaving());
    let (result, undo) = perform_recorded(op, owner, silent, None, None, false);
    (result, undo.recorded())
}

/// Runs a file operation with progress reported to `progress` instead of Windows'
/// progress window. A copy or move Iris hasn't settled goes under the items' own names, and one
/// whose name is taken is refused ([`SettledOp::unchecked`]); Windows shows no conflict dialog.
pub fn perform_tracked(
    op: &FileOp,
    owner: Option<WindowRef>,
    progress: &std::sync::Arc<crate::types::OpProgress>,
) -> (Result<OpOutcome, PlatformError>, Option<Undo>) {
    if progress.cancel.load(std::sync::atomic::Ordering::Acquire) {
        return (Ok(OpOutcome::Cancelled), None);
    }
    if progress.item_results.get().is_some()
        && matches!(op, FileOp::Rename { .. } | FileOp::RenameMany { .. })
    {
        return perform_file_batch(op, None, owner, progress);
    }
    if matches!(op, FileOp::Copy { .. } | FileOp::Move { .. }) {
        return perform_settled(&SettledOp::unchecked(op.clone()), owner, progress);
    }
    if let FileOp::Delete {
        paths,
        recycle: true,
    } = op
    {
        return recycle_tracked(paths, owner, progress, None);
    }
    let _watches = iris_core::watches::hold(op.leaving());
    // Permanent deletes are done by Iris (no Windows error UI, links removed without touching
    // their targets; see windows/purge.rs). Nothing to undo.
    if let FileOp::Delete {
        paths,
        recycle: false,
    } = op
    {
        return (purge::purge(paths, progress), None);
    }
    HIDE_PROGRESS.set(true);
    let (result, undo) =
        perform_recorded(op, owner, false, Some(Arc::clone(progress)), None, false);
    HIDE_PROGRESS.set(false);
    (result, undo.recorded())
}

/// Runs a copy or move whose name conflicts Iris has settled with the user ([`SettledOp`]), with
/// Iris's progress: every item lands where it says, the engine asks nothing, and a target taken by
/// anything the user didn't choose to replace is refused ([`guard`](super::guard)). Same-volume
/// renames and fast copies take what they can of the items going under their own names, as before.
/// A move removes the folders it emptied by moving their items one by one into folders of the same
/// names. Any other operation runs as [`perform_tracked`] runs it.
pub fn perform_settled(
    op: &SettledOp,
    owner: Option<WindowRef>,
    progress: &std::sync::Arc<crate::types::OpProgress>,
) -> (Result<OpOutcome, PlatformError>, Option<Undo>) {
    if progress.cancel.load(std::sync::atomic::Ordering::Acquire) {
        return (Ok(OpOutcome::Cancelled), None);
    }
    if progress.item_results.get().is_some()
        && matches!(&op.op, FileOp::Copy { .. } | FileOp::Move { .. })
    {
        return perform_file_batch(&op.op, Some(op), owner, progress);
    }
    match &op.op {
        // With fast copy off too when items come from WSL, which the engine can't copy (#594).
        FileOp::Copy { sources, dest } if fast_copy::takes(sources, fast_copy::enabled()) => {
            copy_tracked(op, dest, owner, progress)
        }
        FileOp::Copy { .. } => {
            let (result, undo) = engine_settled(op, owner, progress, false);
            (result, undo.recorded())
        }
        FileOp::Move { .. } => move_tracked(op, owner, progress),
        other => perform_tracked(other, owner, progress),
    }
}

fn perform_file_batch(
    op: &FileOp,
    settled: Option<&SettledOp>,
    owner: Option<WindowRef>,
    progress: &Arc<crate::types::OpProgress>,
) -> (Result<OpOutcome, PlatformError>, Option<Undo>) {
    use crate::types::{FileItemOutcome, FileItemResult};
    let mut failed = Vec::new();
    let mut keep = |path: &Path| {
        let result = std::fs::symlink_metadata(path).and_then(|metadata| {
            if metadata.is_file()
                && metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0
            {
                Ok(())
            } else {
                Err(std::io::Error::from(std::io::ErrorKind::InvalidInput))
            }
        });
        if let Err(error) = result {
            failed.push(ItemFailure::io(path.to_path_buf(), &error));
            if let Some(items) = progress.item_results.get() {
                items.lock().push(FileItemResult {
                    source: path.to_path_buf(),
                    outcome: FileItemOutcome::Failed,
                });
            }
            false
        } else {
            true
        }
    };
    let (result, undo) = if let Some(settled) = settled
        && let FileOp::Copy { sources, .. } | FileOp::Move { sources, .. } = op
    {
        // A source may have become a directory between selection and conflict resolution.
        // A plugin can only act on the original files, even if Iris expanded that directory.
        let checked: std::collections::HashSet<&Path> = sources
            .iter()
            .map(PathBuf::as_path)
            .filter(|path| keep(path))
            .collect();
        let items = settled
            .items
            .iter()
            .filter(|placed| checked.contains(placed.source.as_path()))
            .cloned()
            .collect();
        engine_settled(&settled.with_items(items), owner, progress, false)
    } else {
        let checked = match op {
            FileOp::RenameMany { items } => {
                let items = items
                    .iter()
                    .filter(|(path, _)| keep(path))
                    .cloned()
                    .collect::<Vec<_>>();
                if items.is_empty() {
                    return (Err(PlatformError::Items { failed }), None);
                }
                FileOp::RenameMany { items }
            }
            FileOp::Rename { path, .. } if !keep(path) => {
                return (Err(PlatformError::Items { failed }), None);
            }
            _ => op.clone(),
        };
        HIDE_PROGRESS.set(true);
        let done = perform_recorded(
            &checked,
            owner,
            false,
            Some(Arc::clone(progress)),
            None,
            false,
        );
        HIDE_PROGRESS.set(false);
        done
    };
    let result = match result {
        Ok(OpOutcome::Done) if !failed.is_empty() => Err(PlatformError::Items { failed }),
        Err(PlatformError::Items { failed: more }) if !failed.is_empty() => {
            failed.extend(more);
            Err(PlatformError::Items { failed })
        }
        other => other,
    };
    (result, undo.recorded())
}

/// What undoes an operation that Iris did in part itself (`fast`) and in part through the
/// engine. Nothing when the engine's part went unrecorded: an undo of only some of the items
/// would look like it undid the whole operation.
pub(super) fn with_fast(engine: EngineUndo, fast: Vec<PutBack>) -> Option<Undo> {
    match engine {
        EngineUndo::Unrecorded => None,
        EngineUndo::Recorded(undo) if fast.is_empty() => undo,
        EngineUndo::Recorded(Some(Undo::PutBack(mut items))) => {
            items.extend(fast);
            Some(Undo::PutBack(items))
        }
        EngineUndo::Recorded(_) => Some(Undo::PutBack(fast)),
    }
}

/// The result of two parts of one operation run one after the other: failures of both, or the
/// first that stopped it.
pub(super) fn and_then(
    first: Result<OpOutcome, PlatformError>,
    then: Result<OpOutcome, PlatformError>,
) -> Result<OpOutcome, PlatformError> {
    match first {
        Ok(OpOutcome::Done) => then,
        Err(PlatformError::Items { failed }) => with_failures(then, failed),
        stopped => stopped,
    }
}

/// Whether the second part of an operation should still run after `first`.
fn goes_on(first: &Result<OpOutcome, PlatformError>, progress: &crate::types::OpProgress) -> bool {
    !progress.cancel.load(std::sync::atomic::Ordering::Acquire)
        && matches!(
            first,
            Ok(OpOutcome::Done) | Err(PlatformError::Items { .. })
        )
}

/// Runs the items of a settled copy or move through the engine, with Iris's progress (and as
/// administrator when `elevate`). The files to replace need the engine to write over them without
/// asking (`FOF_NOCONFIRMATION`), everything else to get a new name rather than a question if its
/// name is taken after all (see [`settled_flags`](super::engine::settled_flags)): when both kinds
/// are there, they run one after the other.
fn engine_settled(
    op: &SettledOp,
    owner: Option<WindowRef>,
    progress: &std::sync::Arc<crate::types::OpProgress>,
    elevate: bool,
) -> (Result<OpOutcome, PlatformError>, EngineUndo) {
    if progress.cancel.load(std::sync::atomic::Ordering::Acquire) {
        return (Ok(OpOutcome::Cancelled), EngineUndo::Recorded(None));
    }
    if op.items.is_empty() {
        return (Ok(OpOutcome::Done), EngineUndo::Recorded(None));
    }
    let replacing = |item: &Placed| item.landing == Landing::Replaces;
    if op.items.iter().any(replacing) && !op.items.iter().all(replacing) {
        let (replace, rest): (Vec<Placed>, Vec<Placed>) =
            op.items.iter().cloned().partition(replacing);
        let (first, first_undo) = engine_settled(&op.with_items(rest), owner, progress, elevate);
        if !goes_on(&first, progress) {
            return (first, first_undo);
        }
        let (then, then_undo) = engine_settled(&op.with_items(replace), owner, progress, elevate);
        return (and_then(first, then), first_undo.and(then_undo));
    }
    HIDE_PROGRESS.set(true);
    let done = perform_recorded(
        &op.op,
        owner,
        false,
        Some(Arc::clone(progress)),
        Some(op),
        elevate,
    );
    HIDE_PROGRESS.set(false);
    if !elevate && matches!(op.op, FileOp::Move { .. }) && done.0.is_err() {
        return super::long_retry::complete_move(op, done, progress);
    }
    if !elevate && matches!(op.op, FileOp::Copy { .. }) && done.0.is_err() {
        return super::long_retry::complete(op, done, progress);
    }
    done
}

/// Whether `placed` goes under its own name straight into the folder `dest`: what the fast paths
/// may take.
fn free_in(placed: &Placed, dest: &Path) -> bool {
    placed.landing == Landing::Free
        && iris_core::path::key(&placed.folder) == iris_core::path::key(dest)
}

/// A settled copy with fast copy on, or with items from WSL (windows/fast_copy.rs): Iris copies
/// what it can take of the items going under their own names into the destination, then the
/// engine copies the rest, so whatever it renames sees Iris's copies. Failures and undo are
/// merged.
fn copy_tracked(
    op: &SettledOp,
    dest: &Path,
    owner: Option<WindowRef>,
    progress: &std::sync::Arc<crate::types::OpProgress>,
) -> (Result<OpOutcome, PlatformError>, Option<Undo>) {
    use std::sync::atomic::Ordering;
    let (free, others): (Vec<&Placed>, Vec<&Placed>) =
        op.items.iter().partition(|item| free_in(item, dest));
    let sources: Vec<PathBuf> = free.iter().map(|item| item.source.clone()).collect();
    let mut fast = fast_copy::copy(&sources, dest, progress);
    if fast.cancelled {
        // Like the engine: what is copied stays, and undo removes it.
        let undo = fast_copy::merged_undo(&fast, dest, None);
        return (Ok(OpOutcome::Cancelled), undo);
    }
    let mut inside = Vec::new();
    fast.failed.retain(|failure| {
        if failure.reason != iris_core::failure::FailReason::AccessDenied {
            return true;
        }
        for (index, item) in free.iter().enumerate() {
            let Ok(relative) = failure.path.strip_prefix(&item.source) else {
                continue;
            };
            if relative.as_os_str().is_empty() {
                fast.rest.push((index, item.source.clone()));
                return false;
            }
            if let Some(folder) = item
                .target()
                .and_then(|top| Some(top.join(relative.parent()?)))
            {
                inside.push(Placed {
                    source: failure.path.clone(),
                    folder,
                    landing: crate::types::Landing::Free,
                });
                return false;
            }
        }
        true
    });
    fast.rest.sort_by_key(|(index, _)| *index);
    let left: Vec<Placed> = fast
        .rest
        .iter()
        .filter_map(|(ix, _)| free.get(*ix).copied().cloned())
        .chain(others.into_iter().cloned())
        .chain(inside)
        .collect();
    let (result, engine_undo) = if left.is_empty() {
        (Ok(OpOutcome::Done), EngineUndo::Recorded(None))
    } else {
        // The engine reports its own work, starting from nothing.
        progress.transfer_total.store(0, Ordering::Relaxed);
        progress.work_done.store(0, Ordering::Relaxed);
        progress.work_total.store(0, Ordering::Relaxed);
        progress.work_in_bytes.store(false, Ordering::Relaxed);
        engine_settled(&op.with_items(left), owner, progress, false)
    };
    let undo = match engine_undo {
        EngineUndo::Recorded(engine) => fast_copy::merged_undo(&fast, dest, engine),
        // See EngineUndo::Unrecorded.
        EngineUndo::Unrecorded => None,
    };
    (with_failures(result, fast.failed), undo)
}

/// A settled move: what is only a rename on one volume is renamed here (windows/fast_move.rs),
/// folder by folder, the rest goes through the engine. Then the folders whose items were moved
/// one by one into folders of the same names are removed when nothing is left in them.
fn move_tracked(
    op: &SettledOp,
    owner: Option<WindowRef>,
    progress: &std::sync::Arc<crate::types::OpProgress>,
) -> (Result<OpOutcome, PlatformError>, Option<Undo>) {
    let _watches = hold_watches(op);
    let mut fast = Vec::new();
    let mut left: Vec<Placed> = Vec::new();
    // The items going under their own names, by the folder they go into, in order.
    let mut groups: Vec<(PathBuf, Vec<&Placed>)> = Vec::new();
    for item in &op.items {
        if item.landing != Landing::Free {
            left.push(item.clone());
            continue;
        }
        match groups.iter_mut().find(|(folder, _)| free_in(item, folder)) {
            Some((_, group)) => group.push(item),
            None => groups.push((item.folder.clone(), vec![item])),
        }
    }
    for (folder, group) in groups {
        let sources: Vec<PathBuf> = group.iter().map(|item| item.source.clone()).collect();
        let renamed = fast_move::rename(&sources, &folder, progress);
        fast.extend(renamed.put_back);
        if renamed.cancelled {
            let undo = (!fast.is_empty()).then_some(Undo::PutBack(fast));
            return (Ok(OpOutcome::Cancelled), undo);
        }
        let rest: std::collections::HashSet<String> = renamed
            .rest
            .iter()
            .map(|p| iris_core::path::key(p))
            .collect();
        left.extend(
            group
                .into_iter()
                .filter(|item| rest.contains(&iris_core::path::key(&item.source)))
                .cloned(),
        );
    }
    let (result, undo) = if left.is_empty() {
        (Ok(OpOutcome::Done), EngineUndo::Recorded(None))
    } else {
        engine_settled(&op.with_items(left), owner, progress, false)
    };
    if goes_on(&result, progress) {
        remove_emptied(&op.emptied, progress);
    }
    (result, with_fast(undo, fast))
}

/// Closes Iris's own folder watches inside what a settled operation takes away until the guard
/// drops: its items, and the folders a merging move empties and removes. A directory handle open
/// anywhere inside a folder, even one that shares delete, makes Windows refuse to move, rename or
/// delete the folder ("in use", #1131). See `iris_core::watches`.
fn hold_watches(op: &SettledOp) -> iris_core::watches::Hold<'static> {
    let emptied = op.emptied.iter().map(PathBuf::as_path);
    iris_core::watches::hold(op.op.leaving().into_iter().chain(emptied))
}

/// Removes each of `folders` (deepest first) that a move left empty, and tells the shell which
/// went. One that still holds anything (an item skipped or refused) stays as it is: only an empty
/// folder can be removed.
fn remove_emptied(folders: &[PathBuf], progress: &crate::types::OpProgress) {
    use std::os::windows::fs::MetadataExt;
    for folder in folders {
        if progress.cancel.load(std::sync::atomic::Ordering::Acquire) {
            break;
        }
        let path = iris_core::path::verbatim(folder);
        let result = std::fs::remove_dir(&path).or_else(|error| {
            if error.kind() != std::io::ErrorKind::PermissionDenied {
                return Err(error);
            }
            let meta = std::fs::symlink_metadata(&path)?;

            if !meta.is_dir()
                || meta.file_attributes() & 0x400 != 0
                || !meta.permissions().readonly()
            {
                return Err(error);
            }
            let mut writable = meta.permissions();

            #[expect(
                clippy::permissions_set_readonly_false,
                reason = "Windows only, clears the read-only attribute without changing ACLs"
            )]
            writable.set_readonly(false);
            std::fs::set_permissions(&path, writable)?;
            // Never recurse. A late arrival must survive and keep its folder's attributes.
            std::fs::remove_dir(&path).inspect_err(|_| {
                let _ = std::fs::set_permissions(&path, meta.permissions());
            })
        });
        if let Err(error) = result {
            log::debug!("{} stays: {error}", folder.display());
        }
    }
}

/// `result` with the items kept back as too big for the Recycle Bin added to its failures. A
/// cancel, or a failure of the whole operation, stays what is reported; those items are still
/// where they were.
pub(super) fn with_too_big(
    result: Result<OpOutcome, PlatformError>,
    too_big: Vec<PathBuf>,
) -> Result<OpOutcome, PlatformError> {
    use iris_core::failure::FailReason;
    let big = too_big
        .into_iter()
        .map(|path| ItemFailure::new(path, FailReason::TooBigForBin, String::new()))
        .collect();
    with_failures(result, big)
}

/// `result` with `failed` added to its failures. A cancel, or a failure of the whole operation,
/// stays what is reported.
pub(super) fn with_failures(
    result: Result<OpOutcome, PlatformError>,
    failed: Vec<ItemFailure>,
) -> Result<OpOutcome, PlatformError> {
    if failed.is_empty() {
        return result;
    }
    match result {
        Ok(OpOutcome::Done) => Err(PlatformError::Items { failed }),
        Err(PlatformError::Items { failed: mut all }) => {
            all.extend(failed);
            Err(PlatformError::Items { failed: all })
        }
        other => other,
    }
}

/// Runs `op` as administrator (#586), after it failed for lack of permission. The system asks for
/// that permission (UAC) once, before anything runs, and the copy engine then runs in an elevated
/// server (`engine::Elevated`); a "no" comes back as a cancel. The engine shows no window of its
/// own (`FOF_NO_UI`): progress goes to `progress`, and setting `progress.cancel` stops it before
/// the next item, as for any operation Iris tracks. Iris has settled every name conflict
/// ([`SettledOp`]); a name taken after that stops the operation instead of being replaced
/// ([`guard`](super::guard)). Items that don't fit the Recycle Bin are asked about first, before
/// the system asks for permission, as in [`perform_tracked`]. Nothing is recorded to undo: putting the items back would
/// need the same permission.
///
/// The engine runs on a thread of its own, a single-threaded apartment ([`run_on_sta`]); this
/// waits for it. Background thread.
pub fn perform_elevated(
    op: &SettledOp,
    owner: Option<WindowRef>,
    progress: &Arc<crate::types::OpProgress>,
) -> Result<OpOutcome, PlatformError> {
    let mut too_big = Vec::new();
    let mut unsure = false;
    let going;
    let op = match &op.op {
        FileOp::Delete {
            paths,
            recycle: true,
        } => {
            let Some(sorted) = fast_recycle::Limits::default().sort(paths, progress) else {
                return Ok(OpOutcome::Cancelled);
            };
            let Some(kept) = ask_over(paths.len(), sorted.over, progress) else {
                return Ok(OpOutcome::Cancelled);
            };
            too_big = kept;
            unsure = !sorted.windows.is_empty();
            // The elevated engine runs once for all of them.
            let mut rest = sorted.windows;
            rest.extend(sorted.fits.into_iter().map(|item| item.path));
            if rest.is_empty() {
                return with_too_big(Ok(OpOutcome::Done), too_big);
            }
            going = SettledOp::plain(FileOp::Delete {
                paths: rest,
                recycle: true,
            });
            &going
        }
        _ => op,
    };
    let _watches = hold_watches(op);
    let is_transfer = matches!(op.op, FileOp::Copy { .. } | FileOp::Move { .. });
    if is_transfer && op.items.is_empty() {
        // Every item was skipped when its name was settled: nothing to ask permission for.
        remove_emptied(&op.emptied, progress);
        return Ok(OpOutcome::Done);
    }
    let progress = Arc::clone(progress);
    let result = run_on_sta(move || -> Result<OpOutcome, PlatformError> {
        // Held across every part, so the elevated server (and its proxies) outlive them all.
        let _com = Com::init()?;
        // The system asks here, once, before anything runs. Declared after `_com`: dropped first.
        // SAFETY: COM is initialized on this thread until `_com` drops.
        let _elevated = match unsafe { Elevated::begin(owner) } {
            Ok(elevated) => elevated,
            // The user said no, or the prompt went away without an answer (ended, timed out):
            // nothing ran, as with Cancel, and the card asks again.
            Err(e) => {
                if e.code() != ERROR_CANCELLED.to_hresult() {
                    log::warn!("elevation: the prompt ended without an answer: {e}");
                }
                progress
                    .refused
                    .store(true, std::sync::atomic::Ordering::Relaxed);
                return Ok(OpOutcome::Cancelled);
            }
        };
        progress
            .approved
            .store(true, std::sync::atomic::Ordering::Relaxed);
        if is_transfer {
            let (result, _) = engine_settled(op, owner, &progress, true);
            if goes_on(&result, &progress) {
                remove_emptied(&op.emptied, &progress);
            }
            result
        } else {
            // This thread ends with the operation, and the setting with it.
            WINDOWS_ASKS.set(unsure);
            perform_recorded(&op.op, owner, false, Some(progress), Some(op), true).0
        }
    })
    .unwrap_or_else(|e| Err(e.into()));
    with_too_big(result, too_big)
}

/// How to undo moving `from` to `now`.
pub(super) fn put_back(from: &Path, now: &Path) -> Option<PutBack> {
    Some(PutBack {
        now: now.to_string_lossy().into_owned(),
        parent: from.parent()?.to_path_buf(),
        name: from.file_name()?.to_string_lossy().into_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cancel_with_item_errors_stops_the_overwrite_phase() {
        let progress = crate::types::OpProgress::default();
        let failed = vec![ItemFailure::new(
            PathBuf::from("busy.txt"),
            iris_core::failure::FailReason::InUse,
            String::new(),
        )];
        let partial = Err(PlatformError::Items { failed });
        assert!(goes_on(&partial, &progress));
        assert!(!goes_on(&Ok(OpOutcome::Cancelled), &progress));
        progress
            .cancel
            .store(true, std::sync::atomic::Ordering::Release);
        assert!(!goes_on(&partial, &progress));
        assert!(!goes_on(&Ok(OpOutcome::Done), &progress));
        let dir = tempfile::tempdir().unwrap();
        remove_emptied(&[dir.path().to_path_buf()], &progress);
        assert!(dir.path().is_dir());
    }

    #[test]
    fn cancelled_transfers_and_undo_do_not_start() {
        let progress = Arc::new(crate::types::OpProgress::default());
        progress
            .cancel
            .store(true, std::sync::atomic::Ordering::Release);
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("keep.txt");
        std::fs::write(&source, b"original").unwrap();
        let sources = vec![source.clone()];
        let dest = dir.path().join("out");
        std::fs::create_dir(&dest).unwrap();
        for op in [
            FileOp::Copy {
                sources: sources.clone(),
                dest: dest.clone(),
            },
            FileOp::Move {
                sources: sources.clone(),
                dest: dest.clone(),
            },
        ] {
            let (result, undo) = perform_settled(&SettledOp::unchecked(op), None, &progress);
            assert!(matches!(result, Ok(OpOutcome::Cancelled)));
            assert!(undo.is_none());
        }
        assert!(matches!(
            super::super::undo::undo_tracked(&Undo::Remove(sources), None, &progress),
            Ok(OpOutcome::Cancelled)
        ));
        assert_eq!(std::fs::read(source).unwrap(), b"original");
        assert!(!dest.join("keep.txt").exists());
    }

    /// When the engine didn't take the progress sink, an operation it shared with Iris's own
    /// fast path is not offered for undo, not even the fast part; recorded parts still merge.
    #[test]
    fn unrecorded_engine_part_makes_the_operation_not_undoable() {
        let item = |name: &str| PutBack {
            now: format!(r"C:\dst\{name}"),
            parent: PathBuf::from(r"C:\src"),
            name: name.to_owned(),
        };
        assert_eq!(with_fast(EngineUndo::Unrecorded, vec![item("fast")]), None);
        assert_eq!(with_fast(EngineUndo::Unrecorded, Vec::new()), None);
        assert_eq!(EngineUndo::Unrecorded.recorded(), None);
        assert_eq!(
            with_fast(EngineUndo::Recorded(None), vec![item("fast")]),
            Some(Undo::PutBack(vec![item("fast")]))
        );
        assert_eq!(
            with_fast(
                EngineUndo::Recorded(Some(Undo::PutBack(vec![item("engine")]))),
                vec![item("fast")]
            ),
            Some(Undo::PutBack(vec![item("engine"), item("fast")]))
        );
    }
}
