//! Deleting to the Recycle Bin with Iris's progress.
//!
//! The items are told apart before any of them moves ([`Limits::sort`]), and each part goes its
//! own way, in this order. Cancelling a stage stops all remaining stages.
//!
//! 1. What doesn't fit its drive's bin is asked about ([`BinQuestion`]). A no ends the delete with
//!    nothing touched; otherwise what fits goes on, and whoever asked deletes the rest for good if
//!    that was the answer.
//! 2. Items under registered sync roots can use the selection's Shell command.
//! 3. What can't be weighed (a sync client's folder not filled in yet, a bin whose limit can't be
//!    read) is Windows', with everything else on its drive: Windows asks if it must. A no there
//!    ends the delete too.
//! 4. The rest fits. The fast Recycle Bin moves what it can (`windows/fast_recycle.rs`), and the
//!    copy engine, with nothing left to ask, what it can't.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;

use super::engine::{EngineUndo, perform_recorded};
use super::perform::{and_then, put_back, with_fast, with_too_big};
use super::{HIDE_PROGRESS, WINDOWS_ASKS};
use crate::error::PlatformError;
use crate::types::{BinAnswer, BinQuestion, FileOp, OpOutcome, OpProgress, Undo, WindowRef};
use crate::windows::fast_recycle::{Batch, Fit, Item, Limits, Outcome, Sorted};

/// How a delete ended, and what undoes what it did.
type Ended = (Result<OpOutcome, PlatformError>, Option<Undo>);

/// Recycles items through the copy engine; `true` where Windows may have to ask about them.
type Engine<'a> =
    dyn FnMut(&[PathBuf], bool) -> (Result<OpOutcome, PlatformError>, EngineUndo) + 'a;

/// A provider's Shell command in the app's menu host. Only return `None` if no
/// command was dispatched and it is safe to use the copy engine instead.
type ShellDelete<'a> = dyn Fn(&[PathBuf]) -> Option<Result<OpOutcome, PlatformError>> + 'a;

/// Recycles a selection on a worker thread. The interactive app can supply its
/// isolated Shell host for items managed by a Cloud Files sync provider.
pub fn recycle_tracked(
    paths: &[PathBuf],
    owner: Option<WindowRef>,
    progress: &Arc<OpProgress>,
    shell: Option<&ShellDelete<'_>>,
) -> Ended {
    let mut engine = |paths: &[PathBuf], windows_asks: bool| {
        let op = FileOp::Delete {
            paths: paths.to_vec(),
            recycle: true,
        };
        // A native confirmation may need the engine's own dialog. In that
        // case let Windows show its provider errors and recovery options too.
        HIDE_PROGRESS.set(!windows_asks);
        WINDOWS_ASKS.set(windows_asks);
        let ran = perform_recorded(&op, owner, false, Some(Arc::clone(progress)), None, false);
        WINDOWS_ASKS.set(false);
        HIDE_PROGRESS.set(false);
        ran
    };
    let mut batch = Batch::tracked(progress);
    if let Some(delete) = shell
        && progress.undo_creation.get().is_none()
        && progress.item_results.get().is_none()
    {
        let mut cache = std::collections::HashMap::new();
        let roots = batch.as_mut().map_or(&mut cache, Batch::sync_roots);
        let managed = |path: &Path| crate::windows::fast_recycle::managed(roots, path);
        let Some((local, synced)) = split_selection(paths, progress, managed) else {
            return (Ok(OpOutcome::Cancelled), None);
        };
        if !synced.is_empty() {
            // Don't carry negative sync-root checks across a modal dialog.
            roots.clear();
            return recycle_parts(
                &local,
                &mut Limits::default(),
                batch,
                progress,
                &mut engine,
                &synced,
                delete,
            );
        }
    }
    recycle(paths, &mut Limits::default(), batch, progress, &mut engine)
}

/// The two vectors are only built for a selection containing synced items.
/// Otherwise the caller uses the original slice, including the single-item fast path.
fn split_selection(
    paths: &[PathBuf],
    progress: &OpProgress,
    mut managed: impl FnMut(&Path) -> bool,
) -> Option<(Vec<PathBuf>, Vec<PathBuf>)> {
    let mut local = Vec::new();
    let mut synced = Vec::new();
    for (index, path) in paths.iter().enumerate() {
        if progress.cancel.load(Ordering::Acquire) {
            return None;
        }
        if managed(path) {
            if synced.is_empty() {
                local.extend_from_slice(&paths[..index]);
            }
            synced.push(path.clone());
        } else if !synced.is_empty() {
            local.push(path.clone());
        }
    }
    Some((local, synced))
}

/// [`recycle_tracked`], with the bins' `limits`, the fast Recycle Bin's `batch` (`None` with it
/// off) and the copy `engine` given.
fn recycle(
    paths: &[PathBuf],
    limits: &mut Limits,
    batch: Option<Batch>,
    progress: &OpProgress,
    engine: &mut Engine<'_>,
) -> Ended {
    if let [one] = paths {
        return recycle_one(one, limits, batch, progress, engine);
    }
    recycle_parts(paths, limits, batch, progress, engine, &[], &|_| None)
}

fn recycle_parts(
    paths: &[PathBuf],
    limits: &mut Limits,
    batch: Option<Batch>,
    progress: &OpProgress,
    engine: &mut Engine<'_>,
    synced: &[PathBuf],
    delete: &ShellDelete<'_>,
) -> Ended {
    let started = Instant::now();
    let Some(mut sorted) = limits.sort(paths, progress) else {
        return (Ok(OpOutcome::Cancelled), None);
    };
    if !sorted.over.is_empty() || !sorted.windows.is_empty() {
        log::info!(
            "recycle: {} items weighed in {:?}: {} don't fit, {} are Windows' to ask about",
            paths.len(),
            started.elapsed(),
            sorted.over.len(),
            sorted.windows.len()
        );
    }
    let over = std::mem::take(&mut sorted.over);
    let Some(kept) = ask_over(paths.len() + synced.len(), over, progress) else {
        return (Ok(OpOutcome::Cancelled), None);
    };
    // Only from here on, not while the user thinks about it.
    let fits = sorted.fits.iter().map(|item| item.path.as_path());
    let going = sorted.windows.iter().map(PathBuf::as_path).chain(fits);
    let _watches = iris_core::watches::hold(going.chain(synced.iter().map(PathBuf::as_path)));
    if !synced.is_empty() {
        if progress.cancel.load(Ordering::Acquire) {
            return (Ok(OpOutcome::Cancelled), None);
        }
        match delete(synced) {
            None => {
                log::info!(
                    "recycle: using the Windows copy engine for {} synced items",
                    synced.len()
                );
                sorted.windows.extend_from_slice(synced);
            }
            Some(Ok(OpOutcome::Done)) => {
                // Only the local part below can supply Iris undo data.
                progress
                    .done
                    .fetch_add(synced.len() as u64, Ordering::Relaxed);
            }
            Some(stop) => {
                // Includes partial completion. Don't dispatch a pending purge.
                progress.cancel.store(true, Ordering::Release);
                return (stop, None);
            }
        }
    }
    let (result, undo) = recycle_sorted(sorted, batch, progress, engine);
    (with_too_big(result, kept), undo)
}

/// Recycles one item. It needs no sorting: whether it fits is known before it moves anyway.
fn recycle_one(
    path: &Path,
    limits: &mut Limits,
    mut batch: Option<Batch>,
    progress: &OpProgress,
    engine: &mut Engine<'_>,
) -> Ended {
    let stop = || progress.cancel.load(Ordering::Relaxed);

    if stop() {
        return (Ok(OpOutcome::Cancelled), None);
    }
    let watches = iris_core::watches::hold([path]);
    let began = Instant::now();
    let outcome = batch.as_mut().map(|batch| batch.recycle(path, None));
    if let Some(batch) = batch {
        batch.finish();
    }
    let fit = match outcome {
        Some(Outcome::Recycled(now)) => {
            note_fast(progress, began);

            let back = put_back(path, &now).map(|item| Undo::PutBack(vec![item]));
            return (Ok(OpOutcome::Done), back);
        }
        Some(Outcome::TooBig) => Fit::TooBig,
        Some(Outcome::Engine { size }) => limits.take(path, size, &stop),
        None => limits.take(path, None, &stop),
    };
    // Cancelled while it was weighed, or while the bin was counted (#1163).
    if stop() {
        return (Ok(OpOutcome::Cancelled), None);
    }
    if fit == Fit::TooBig {
        drop(watches);
        return match ask_over(1, vec![path.to_path_buf()], progress) {
            Some(kept) => (with_too_big(Ok(OpOutcome::Done), kept), None),
            None => (Ok(OpOutcome::Cancelled), None),
        };
    }
    let (result, undo) = engine(&[path.to_path_buf()], fit == Fit::Unsure);
    (result, undo.recorded())
}

/// Recycles what [`Limits::sort`] left to recycle: Windows' share first, then what fits. The items
/// that don't fit aren't touched.
fn recycle_sorted(
    sorted: Sorted,
    mut batch: Option<Batch>,
    progress: &OpProgress,
    engine: &mut Engine<'_>,
) -> Ended {
    let Sorted { windows, fits, .. } = sorted;
    let mut first = Ok(OpOutcome::Done);
    let mut undo = EngineUndo::Recorded(None);
    if !windows.is_empty() {
        let (result, undone) = engine(&windows, true);
        if said_no(&windows, &result) {
            // Preserve the stop independently of partial failures and undo. The app
            // may still have a separate permanent delete waiting for this batch.
            if matches!(
                result,
                Err(PlatformError::Items { .. }) | Ok(OpOutcome::Cancelled)
            ) {
                progress.cancel.store(true, Ordering::Release);
            }
            log::info!("recycle: Windows' share wasn't all deleted; nothing else is");
            return (result, undone.recorded());
        }
        first = result;
        undo = undone;
    }
    let stop = || progress.cancel.load(Ordering::Relaxed);
    let mut fast = Vec::new();
    let mut too_big = Vec::new();
    let mut left = Vec::new();
    let mut cancelled = false;
    for Item { path, bytes, read } in fits {
        // Like the engine: stop before the next item; what is in the bin stays there, and undo
        // puts it back. Paused, it waits here.

        if stop() {
            cancelled = true;
            break;
        }
        let began = Instant::now();
        let outcome = batch
            .as_mut()
            .map(|batch| batch.recycle(&path, read.as_ref()));
        match outcome {
            Some(Outcome::Recycled(now)) => {
                note_fast(progress, began);
                fast.extend(put_back(&path, &now));
                continue;
            }
            // The bin's settings changed since: reported, so Iris asks after all.
            Some(Outcome::TooBig) => {
                too_big.push(path);
                continue;
            }
            Some(Outcome::Engine { .. }) => {
                if let Some(batch) = &mut batch {
                    batch.left_to_engine(&path, bytes);
                }
            }
            None => {}
        }
        // Cancelled while the fast path waited for the bin to be counted (#1163): this item stays
        // where it is too.
        if stop() {
            cancelled = true;
            break;
        }
        left.push(path);
    }
    if let Some(batch) = batch {
        batch.finish();
    }

    let rest = if cancelled {
        Ok(OpOutcome::Cancelled)
    } else if left.is_empty() {
        Ok(OpOutcome::Done)
    } else {
        let (result, undone) = engine(&left, false);
        undo = undo.and(undone);
        result
    };
    (
        and_then(first, with_too_big(rest, too_big)),
        with_fast(undo, fast),
    )
}

/// Counts an item the fast Recycle Bin took, begun at `began`. Not logged: the summary reads the
/// spread when the delete ends.
fn note_fast(progress: &OpProgress, began: Instant) {
    log::trace!("recycled in {:?}", began.elapsed());
    progress.done.fetch_add(1, Ordering::Relaxed);
}

/// Asks about the items of a delete of `total` that don't fit the bin, if there are any. `None`
/// when nothing is to be deleted; else the items left to report: none once the user was asked, all
/// of them when there is nobody to ask ([`OpProgress::ask_bin`]).
pub(super) fn ask_over(
    total: usize,
    over: Vec<PathBuf>,
    progress: &OpProgress,
) -> Option<Vec<PathBuf>> {
    if over.is_empty() {
        return Some(over);
    }
    let ask = progress.ask_bin.lock().clone();
    let Some(ask) = ask else {
        return Some(over);
    };
    match ask(BinQuestion { total, over }) {
        BinAnswer::All | BinAnswer::Fitting => Some(Vec::new()),
        BinAnswer::Cancel => None,
    }
}

/// Whether the user turned down Windows' question about `items`, or stopped it otherwise, going by
/// how the engine ended (`result`). When some items failed, the engine's "aborted" isn't in the
/// result any more: then an item that is still there without a failure of its own was turned down.
fn said_no(items: &[PathBuf], result: &Result<OpOutcome, PlatformError>) -> bool {
    match result {
        Ok(OpOutcome::Done) => false,
        Err(PlatformError::Items { failed }) => {
            use iris_core::path::{key, unverbatim, verbatim};
            // One ordered lookup for an exact failure and one for descendants.
            // The separator matters: "a.txt" and "ab" can sort before "a\child".
            let keys: std::collections::BTreeSet<_> = failed
                .iter()
                .map(|failure| key(&unverbatim(&failure.path)))
                .collect();
            let explained = |item: &Path| {
                let mut prefix = key(item);
                if prefix.is_empty() {
                    return false;
                }
                if keys.contains(&prefix) {
                    return true;
                }
                if !prefix.ends_with('\\') {
                    prefix.push('\\');
                }
                keys.range::<str, _>((
                    std::ops::Bound::Included(prefix.as_str()),
                    std::ops::Bound::Unbounded,
                ))
                .next()
                .is_some_and(|path| path.starts_with(&prefix))
            };
            items
                .iter()
                .any(|item| !explained(item) && std::fs::symlink_metadata(verbatim(item)).is_ok())
        }
        Ok(OpOutcome::Cancelled) | Err(_) => true,
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::fs;

    use iris_core::failure::FailReason;

    use super::*;
    use crate::types::{ItemFailure, PutBack};

    #[test]
    fn only_synced_items_use_the_shell_and_local_items_are_not_replayed() {
        let (dir, paths) = files(4);
        let calls = Calls::default();
        let progress = OpProgress::default();
        let (local, synced) = split_selection(&paths, &progress, |path| {
            path == paths[1] || path == paths[3]
        })
        .unwrap();
        assert_eq!(local, [paths[0].clone(), paths[2].clone()]);
        let (result, undo) = recycle_parts(
            &local,
            &mut Limits::fixed(dir.path(), Some(200)),
            None,
            &progress,
            &mut noting(&calls, || Ok(OpOutcome::Done)),
            &synced,
            &|items| {
                assert_eq!(items, &[paths[1].clone(), paths[3].clone()]);
                assert!(calls.borrow().is_empty());
                Some(Ok(OpOutcome::Done))
            },
        );
        assert!(matches!(result, Ok(OpOutcome::Done)));
        assert_eq!(*calls.borrow(), [(local, false)]);
        assert_eq!(progress.done.load(Ordering::Relaxed), 2);
        assert_eq!(undo, None);
    }

    #[test]
    fn shell_unavailable_uses_the_engine_once_with_windows_confirmations() {
        let (dir, paths) = files(2);
        let calls = Calls::default();
        let progress = OpProgress::default();
        let (result, _) = recycle_parts(
            &[],
            &mut Limits::fixed(dir.path(), Some(1)),
            None,
            &progress,
            &mut noting(&calls, || Ok(OpOutcome::Done)),
            &paths,
            &|_| None,
        );
        assert!(matches!(result, Ok(OpOutcome::Done)));
        assert_eq!(*calls.borrow(), [(paths, true)]);
    }

    #[test]
    fn no_retry_or_pending_permanent_delete_after_shell_stops() {
        let (dir, paths) = files(3);
        for cancelled in [true, false] {
            let calls = Calls::default();
            let (progress, asked) = answering(BinAnswer::All);
            let (result, undo) = recycle_parts(
                &paths[..2],
                &mut Limits::fixed(dir.path(), Some(100)),
                None,
                &progress,
                &mut noting(&calls, || Ok(OpOutcome::Done)),
                &paths[2..],
                &|_| {
                    assert_eq!(asked.lock()[0].total, 3);
                    Some(if cancelled {
                        Ok(OpOutcome::Cancelled)
                    } else {
                        Err(PlatformError::HostGone)
                    })
                },
            );
            assert_eq!(result.is_ok(), cancelled);
            assert!(progress.cancel.load(Ordering::Acquire));
            assert!(calls.borrow().is_empty());
            assert_eq!(undo, None);
        }
    }

    #[test]
    fn declining_oversized_local_items_precedes_any_shell_dispatch() {
        let (dir, paths) = files(2);
        let (progress, _) = answering(BinAnswer::Cancel);
        let (result, _) = recycle_parts(
            &paths[..1],
            &mut Limits::fixed(dir.path(), Some(1)),
            None,
            &progress,
            &mut |_, _| panic!("local engine dispatched"),
            &paths[1..],
            &|_| panic!("Shell dispatched"),
        );
        assert!(matches!(result, Ok(OpOutcome::Cancelled)));
    }

    /// A temp folder of `count` files of 100 bytes, deleted with the guard.
    fn files(count: usize) -> (tempfile::TempDir, Vec<PathBuf>) {
        let dir = crate::windows::long_tempdir("iris-test-recycle-");
        let paths = (0..count)
            .map(|i| {
                let path = dir.path().join(format!("f{i:02}.bin"));
                fs::write(&path, [0u8; 100]).unwrap();
                path
            })
            .collect();
        (dir, paths)
    }

    /// What the engine was asked to recycle, in order, with whether Windows could ask.
    type Calls = RefCell<Vec<(Vec<PathBuf>, bool)>>;

    /// An engine that notes what it is given and ends every time as `ends` says, moving nothing.
    fn noting<'a>(
        calls: &'a Calls,
        ends: impl Fn() -> Result<OpOutcome, PlatformError> + 'a,
    ) -> impl FnMut(&[PathBuf], bool) -> (Result<OpOutcome, PlatformError>, EngineUndo) + 'a {
        move |paths, asks| {
            calls.borrow_mut().push((paths.to_vec(), asks));
            (ends(), EngineUndo::Recorded(None))
        }
    }

    /// Progress whose question gets `answer`, and the questions it got.
    fn answering(answer: BinAnswer) -> (OpProgress, Arc<parking_lot::Mutex<Vec<BinQuestion>>>) {
        let progress = OpProgress::default();
        let asked = Arc::new(parking_lot::Mutex::new(Vec::new()));
        let questions = Arc::clone(&asked);
        *progress.ask_bin.lock() = Some(Arc::new(move |question: BinQuestion| {
            questions.lock().push(question);
            answer
        }));
        (progress, asked)
    }

    /// #1132: 11 of 20 files don't fit. The question comes before anything moves, and after a no
    /// nothing has.
    #[test]
    fn a_no_leaves_every_item() {
        let (dir, paths) = files(20);
        let calls = Calls::default();
        let (progress, asked) = answering(BinAnswer::Cancel);
        let (result, undo) = recycle(
            &paths,
            &mut Limits::fixed(dir.path(), Some(950)),
            None,
            &progress,
            &mut noting(&calls, || Ok(OpOutcome::Done)),
        );
        assert!(matches!(result, Ok(OpOutcome::Cancelled)), "{result:?}");
        assert_eq!(undo, None);
        assert!(calls.borrow().is_empty(), "nothing went to the engine");
        assert!(paths.iter().all(|path| path.exists()));
        let question = BinQuestion {
            total: 20,
            over: paths[9..].to_vec(),
        };
        assert_eq!(question.fitting(), 9);
        assert_eq!(*asked.lock(), [question], "asked once, about all of them");
    }

    /// Any other answer recycles the nine that fit, all of them in one go with nothing for Windows
    /// to ask, and leaves the rest to whoever asked.
    #[test]
    fn a_yes_recycles_only_what_fits() {
        let (dir, paths) = files(20);
        for answer in [BinAnswer::All, BinAnswer::Fitting] {
            let calls = Calls::default();
            let (progress, asked) = answering(answer);
            let (result, _) = recycle(
                &paths,
                &mut Limits::fixed(dir.path(), Some(950)),
                None,
                &progress,
                &mut noting(&calls, || Ok(OpOutcome::Done)),
            );
            assert!(matches!(result, Ok(OpOutcome::Done)), "{result:?}");
            assert_eq!(calls.into_inner(), [(paths[..9].to_vec(), false)]);
            assert_eq!(asked.lock().len(), 1);
        }
    }

    /// With nobody to ask, what fits goes and the rest is reported; when everything fits, nobody
    /// is asked.
    #[test]
    fn without_anyone_to_ask_the_rest_is_reported() {
        let (dir, paths) = files(20);
        let calls = Calls::default();
        let (result, _) = recycle(
            &paths,
            &mut Limits::fixed(dir.path(), Some(950)),
            None,
            &OpProgress::default(),
            &mut noting(&calls, || Ok(OpOutcome::Done)),
        );
        let Err(PlatformError::Items { failed }) = result else {
            panic!("{result:?}");
        };
        assert!(failed.iter().all(|f| f.reason == FailReason::TooBigForBin));
        let reported: Vec<&PathBuf> = failed.iter().map(|f| &f.path).collect();
        assert_eq!(reported, paths[9..].iter().collect::<Vec<_>>());
        assert_eq!(calls.into_inner(), [(paths[..9].to_vec(), false)]);

        let calls = Calls::default();
        let (progress, asked) = answering(BinAnswer::Cancel);
        let (result, _) = recycle(
            &paths,
            &mut Limits::fixed(dir.path(), Some(2_000)),
            None,
            &progress,
            &mut noting(&calls, || Ok(OpOutcome::Done)),
        );
        assert!(matches!(result, Ok(OpOutcome::Done)), "{result:?}");
        assert!(asked.lock().is_empty(), "everything fits");
        assert_eq!(calls.into_inner(), [(paths, false)]);
    }

    /// One item bigger than its bin is asked about the same, and stays after a no.
    #[test]
    fn one_item_that_doesnt_fit_is_asked_about() {
        let (dir, paths) = files(1);
        let calls = Calls::default();
        for (answer, ends) in [
            (BinAnswer::Cancel, OpOutcome::Cancelled),
            (BinAnswer::All, OpOutcome::Done),
        ] {
            let (progress, asked) = answering(answer);
            let (result, undo) = recycle(
                &paths,
                &mut Limits::fixed(dir.path(), Some(99)),
                None,
                &progress,
                &mut noting(&calls, || Ok(OpOutcome::Done)),
            );
            assert!(
                result.is_ok_and(|outcome| outcome == ends),
                "after {answer:?}"
            );
            assert_eq!(undo, None);
            let question = BinQuestion {
                total: 1,
                over: paths.clone(),
            };
            assert_eq!(*asked.lock(), [question]);
        }
        assert!(calls.borrow().is_empty());
        assert!(paths[0].exists());
    }

    /// A bin whose limit can't be read: all of it goes to Windows, which may ask.
    #[test]
    fn what_cant_be_weighed_is_windows_to_ask_about() {
        let (dir, paths) = files(3);
        let calls = Calls::default();
        let (progress, asked) = answering(BinAnswer::Cancel);
        let (result, _) = recycle(
            &paths,
            &mut Limits::fixed(dir.path(), None),
            None,
            &progress,
            &mut noting(&calls, || Ok(OpOutcome::Done)),
        );
        assert!(matches!(result, Ok(OpOutcome::Done)), "{result:?}");
        assert_eq!(calls.into_inner(), [(paths, true)]);
        assert!(asked.lock().is_empty());
    }

    /// Windows' share goes first, and when the user turns it down nothing else goes: not when the
    /// engine says it was stopped, nor when it only reports another item's failure.
    #[test]
    fn a_no_to_windows_leaves_the_rest() {
        let (_dir, paths) = files(4);
        // As if the last two were on another drive, whose bin has room for them.
        let sorted = || Sorted {
            over: Vec::new(),
            windows: paths[..2].to_vec(),
            fits: paths[2..]
                .iter()
                .map(|path| Item {
                    path: path.clone(),
                    bytes: 100,
                    read: None,
                })
                .collect(),
        };
        let in_use = |paths: &[PathBuf]| {
            let failed = paths
                .iter()
                .map(|path| ItemFailure::new(path.clone(), FailReason::InUse, String::new()))
                .collect();
            Err(PlatformError::Items { failed })
        };
        let run = |ends: &dyn Fn() -> Result<OpOutcome, PlatformError>| {
            let calls = Calls::default();
            let progress = OpProgress::default();
            let (result, _) = recycle_sorted(sorted(), None, &progress, &mut noting(&calls, ends));
            (
                result,
                calls.into_inner(),
                progress.cancel.load(Ordering::Acquire),
            )
        };
        let windows = (paths[..2].to_vec(), true);
        let rest = (paths[2..].to_vec(), false);

        let (result, calls, stopped) = run(&|| Ok(OpOutcome::Cancelled));
        assert!(stopped);
        assert!(matches!(result, Ok(OpOutcome::Cancelled)), "{result:?}");
        assert_eq!(calls.as_slice(), std::slice::from_ref(&windows));

        let (result, calls, stopped) = run(&|| in_use(&paths[..1]));
        assert!(stopped);
        assert!(
            matches!(&result, Err(PlatformError::Items { failed }) if failed.len() == 1),
            "{result:?}"
        );
        assert_eq!(
            calls.as_slice(),
            std::slice::from_ref(&windows),
            "the second was turned down"
        );

        // Each failed for a reason of its own: nobody said no.
        let (_, calls, stopped) = run(&|| in_use(&paths[..2]));
        assert!(!stopped);
        assert_eq!(calls, [windows.clone(), rest.clone()]);

        let (result, calls, stopped) = run(&|| Ok(OpOutcome::Done));
        assert!(matches!(result, Ok(OpOutcome::Done)), "{result:?}");
        assert!(!stopped);
        assert_eq!(calls, [windows, rest]);
    }

    #[test]
    fn recycle_failures_match_whole_paths_and_children_only() {
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path().join("A");
        std::fs::create_dir(&parent).unwrap();
        let check = |paths: &[&str]| {
            let failed = paths
                .iter()
                .map(|path| {
                    ItemFailure::new(
                        iris_core::path::verbatim(&dir.path().join(path)),
                        FailReason::InUse,
                        String::new(),
                    )
                })
                .collect();
            said_no(
                std::slice::from_ref(&parent),
                &Err(PlatformError::Items { failed }),
            )
        };
        assert!(check(&["a.txt", "ab"]));
        assert!(!check(&["a.txt", "ab", r"a\child"]));
        assert!(!check(&["a"]));
    }

    /// What Windows' share and the rest did is undone together.
    #[test]
    fn both_parts_are_undone_together() {
        let (_dir, paths) = files(2);
        let sorted = Sorted {
            over: Vec::new(),
            windows: paths[..1].to_vec(),
            fits: vec![Item {
                path: paths[1].clone(),
                bytes: 100,
                read: None,
            }],
        };
        let back = |path: &Path| PutBack {
            now: format!("bin of {}", path.display()),
            parent: path.parent().unwrap().to_path_buf(),
            name: path.file_name().unwrap().to_string_lossy().into_owned(),
        };
        let (result, undo) = recycle_sorted(
            sorted,
            None,
            &OpProgress::default(),
            &mut |given: &[PathBuf], _: bool| {
                let items = given.iter().map(|path| back(path)).collect();
                (
                    Ok(OpOutcome::Done),
                    EngineUndo::Recorded(Some(Undo::PutBack(items))),
                )
            },
        );
        assert!(matches!(result, Ok(OpOutcome::Done)), "{result:?}");
        assert_eq!(
            undo,
            Some(Undo::PutBack(paths.iter().map(|p| back(p)).collect()))
        );
    }

    /// Cancelled before or while the items are weighed: nothing is asked and nothing moves.
    #[test]
    fn a_cancel_while_weighing_moves_nothing() {
        let (dir, paths) = files(3);
        for count in [1, 3] {
            let calls = Calls::default();
            let (progress, asked) = answering(BinAnswer::All);
            progress.cancel.store(true, Ordering::Relaxed);
            let (result, undo) = recycle(
                &paths[..count],
                &mut Limits::fixed(dir.path(), Some(50)),
                None,
                &progress,
                &mut noting(&calls, || Ok(OpOutcome::Done)),
            );
            assert!(matches!(result, Ok(OpOutcome::Cancelled)), "{result:?}");
            assert_eq!(undo, None);
            assert!(asked.lock().is_empty() && calls.borrow().is_empty());
        }
    }
}
