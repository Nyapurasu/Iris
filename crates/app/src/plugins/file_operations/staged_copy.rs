//! Plugin-specific publication of ordinary new files after Explorer settles conflicts.

use std::io;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use iris_core::failure::FailReason;

use super::{Completion, FileItemOutcome, FileItemResult, FileOp, OpOutcome, ShellError, journal};
use crate::platform::types::{ItemFailure, Landing};
use crate::plugins::limits::TRANSFER_STALL;
use crate::shell::{OpProgress, SettledOp, Undo};

pub(super) fn copy_new(
    record: &mut journal::Record,
    report: &Completion,
    settled: &SettledOp,
    progress: &Arc<OpProgress>,
) -> Option<(Result<OpOutcome, ShellError>, Option<Undo>)> {
    if !matches!(settled.op, FileOp::Copy { .. })
        || settled.items.iter().any(|item| {
            !matches!(item.landing, Landing::Free | Landing::Renamed(_))
                || iris_core::fs::is_network_path(&item.source)
                || iris_core::fs::is_network_path(&item.folder)
        })
    {
        return None;
    }
    let _watchdog = match watch_progress(progress) {
        Ok(watchdog) => watchdog,
        Err(error) => return Some((Err(error.into()), None)),
    };
    let mut created = Vec::new();
    let mut failed = Vec::new();
    for item in &settled.items {
        if progress.cancel.load(Ordering::Acquire) || !report.can_start() {
            break;
        }
        let Some(destination) = item.target() else {
            continue;
        };
        let result = crate::platform::plugins::stage_new_copy(
            &item.source,
            &destination,
            progress,
            |temporary, identity| {
                if !report.can_start() || progress.cancel.load(Ordering::Acquire) {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                record.staged.push(journal::Staged {
                    source: item.source.clone(),
                    destination: destination.clone(),
                    temporary: temporary.to_owned(),
                    identity,
                });
                journal::save(&report.receipt.root, &report.receipt.token, record, false)?;
                if !report.can_start() {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                Ok(())
            },
        );
        let outcome = match result {
            Ok(()) => {
                progress.done.fetch_add(1, Ordering::Relaxed);
                created.push(destination.clone());
                FileItemOutcome::Done(Some(destination))
            }
            Err(_) if progress.cancel.load(Ordering::Acquire) || !report.can_start() => {
                FileItemOutcome::Cancelled
            }
            Err(error) => {
                failed.push(ItemFailure::new(
                    item.source.clone(),
                    FailReason::Other,
                    error.to_string(),
                ));
                FileItemOutcome::Failed
            }
        };
        if let Some(results) = progress.item_results.get() {
            results.lock().push(FileItemResult {
                source: item.source.clone(),
                outcome,
            });
        }
    }
    let undo = (!created.is_empty()).then_some(Undo::Remove(created));
    let result = if progress.cancel.load(Ordering::Acquire) || !report.can_start() {
        if failed.is_empty() {
            Ok(OpOutcome::Cancelled)
        } else {
            Err(ShellError::Stopped {
                partial: None,
                failed,
            })
        }
    } else if failed.is_empty() {
        Ok(OpOutcome::Done)
    } else {
        Err(ShellError::Items { failed })
    };
    Some((result, undo))
}

fn watch_progress(progress: &Arc<OpProgress>) -> io::Result<flume::Sender<()>> {
    let progress = Arc::clone(progress);
    let (done, running) = flume::bounded::<()>(0);
    std::thread::Builder::new()
        .name("plugin-copy-watch".into())
        .spawn(move || {
            let measure = || {
                (
                    progress.bytes.load(Ordering::Relaxed),
                    progress.done.load(Ordering::Relaxed),
                )
            };
            let mut previous = measure();
            let mut changed = Instant::now();
            while running.recv_timeout(Duration::from_secs(1))
                == Err(flume::RecvTimeoutError::Timeout)
            {
                let current = measure();
                if current != previous {
                    previous = current;
                    changed = Instant::now();
                } else if changed.elapsed() >= TRANSFER_STALL {
                    progress.cancel.store(true, Ordering::Release);
                    break;
                }
            }
        })?;
    Ok(done)
}
