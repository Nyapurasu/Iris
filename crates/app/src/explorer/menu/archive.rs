//! Compressing and extracting: the archive jobs of a tab, run one after another in the
//! background, with their progress in the operation center.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::archive_tools::{
    self as archive, ExtractOptions, ExtractProgress, ExtractSummary, archive_kind, folder_name_for,
};
use gpui::Context;
use parking_lot::Mutex;
use rust_i18n::t;

use crate::explorer::extract_undo::ExtractUndo;
use crate::explorer::{AppEvent, Explorer, ExplorerEvent, spawn_thread};
use crate::shell::OpProgress;

pub(crate) struct ExtractJob {
    pub(crate) name: String,
    /// Retains the exact destination across password retries.
    archive: Option<crate::archive_password::PasswordAsk>,
    /// Compressing rather than extracting; changes the banner text.
    pub(crate) compress: bool,
    /// Progress center job. Cancelling sets its `cancel`; the progress center and banner share one
    /// cancel button.
    job: u64,
    ops: Arc<crate::shell::OpProgress>,
    pub(crate) progress: ExtractProgress,
    /// The folder it makes its new folder or zip in, and that name (lowercase): taken for the jobs
    /// queued after it, before it exists.
    claim: Option<(PathBuf, String)>,
}

/// An existing destination can contain both conflicts and links. Unpack once on its
/// volume, then use the regular move dialog. A new directory needs no staging at all.
struct ExtractionLanding {
    ask: flume::Sender<AppEvent>,
    progress: Arc<OpProgress>,
}

impl ExtractionLanding {
    fn place(
        &self,
        stage: &Path,
        dest: &Path,
        shell: &dyn crate::shell::Shell,
        mut summary: ExtractSummary,
    ) -> Result<ExtractSummary, archive::ArchiveError> {
        use crate::explorer::conflicts::{self, Ask, Choice};
        use crate::shell::{FileOp, OpOutcome};
        let failed = |error: String| archive::ArchiveError::Component {
            message: error,
            unsupported: false,
        };
        let cancel = || {
            Ok(ExtractSummary {
                cancelled: true,
                files: 0,
                dirs: 0,
                ..summary
            })
        };
        if summary.cancelled || self.progress.cancel.load(Ordering::Relaxed) {
            return cancel();
        }
        let sources = std::fs::read_dir(stage)
            .and_then(|dir| {
                dir.map(|p| p.map(|e| e.path()))
                    .collect::<std::io::Result<Vec<_>>>()
            })
            .map_err(|e| failed(e.to_string()))?;
        if sources.is_empty() {
            return Ok(summary);
        }
        let op = FileOp::Move {
            sources,
            dest: dest.to_owned(),
        };
        let Some(scan) = conflicts::scan_for(&iris_core::RealFs, &op, &self.progress.cancel, true)
        else {
            return cancel();
        };
        let scan = Arc::new(scan);
        let choices = if scan.conflicts.is_empty() {
            Vec::new()
        } else {
            let (reply, answer) = flume::bounded(1);
            let event = AppEvent::ConflictAsk(Box::new(Ask {
                scan: Arc::clone(&scan),
                progress: Arc::clone(&self.progress),
                reply,
            }));
            let Some(decisions) =
                conflicts::ask_user(&self.ask, event, &answer, &self.progress).flatten()
            else {
                return cancel();
            };
            decisions
        };
        if self.progress.cancel.load(Ordering::Relaxed) {
            return cancel();
        }
        let skipped = choices.iter().filter(|&&c| c == Choice::Skip).count() as u64;
        summary.skipped_existing += skipped;
        summary.files = summary.files.saturating_sub(skipped);
        if let Some(settled) = conflicts::settle(&scan, &choices) {
            if settled.replaced.is_empty() {
                // Both paths are on the staging volume. Commit each new name with
                // no replacement, even if a concurrent writer created it after the scan.
                for item in &settled.items {
                    if self.progress.cancel.load(Ordering::Relaxed) {
                        summary.cancelled = true;
                        break;
                    }
                    let target = item
                        .target()
                        .ok_or_else(|| failed("Missing extraction target".to_owned()))?;
                    crate::platform::sys::move_extracted(&item.source, &target)
                        .map_err(|err| failed(err.to_string()))?;
                }
                return Ok(summary);
            }
            let outcome = shell
                .file_op_settled(&settled, None, &self.progress)
                .0
                .map_err(|e| failed(e.to_string()))?;
            summary.cancelled = outcome == OpOutcome::Cancelled;
        } else {
            summary.files = 0;
            summary.dirs = 0;
        }
        Ok(summary)
    }
}

/// The file's name says it is an archive Iris extracts.
pub(super) fn is_archive(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| archive_kind(&name.to_string_lossy()).is_some())
}

/// A tab's extractions and compressions and its place in the process's archive queue.
pub(crate) struct Archives {
    /// This tab's extractions and compressions, in line (#407): the first runs, the others wait
    /// for it.
    pub(crate) jobs: Vec<ExtractJob>,
    /// This tab's place in the archive queue (`op_queue::enter_archive`), unique in the process.
    pub(crate) line: u64,
}

impl Archives {
    pub(in crate::explorer) fn new() -> Self {
        Self {
            jobs: Vec::new(),
            line: next_archive_line(),
        }
    }
}

/// A new tab's key in the archive queue: unique in the process (entity ids start over in every
/// test app, and those share the queue).
fn next_archive_line() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// The progress callback an archive job's thread passes to `iris_core::archive`.
type ArchiveProgress<'a> = dyn Fn(ExtractProgress) + Sync + 'a;

/// How many threads to extract `archive` into `folder` with: several only when both are on
/// solid-state drives, where writing many small files at once is faster; one on a hard disk, a
/// network share, or when that can't be told. Background thread.
fn archive_workers(shell: &dyn crate::shell::Shell, archive: &Path, folder: &Path) -> usize {
    if shell.solid_state(archive) && shell.solid_state(folder) {
        std::thread::available_parallelism().map_or(1, std::num::NonZero::get)
    } else {
        1
    }
}

/// Writes background compress/extract progress (items, bytes) into the progress center entry.
fn report(ops: &crate::shell::OpProgress, p: ExtractProgress) {
    ops.done.store(p.files, Ordering::Relaxed);
    ops.work_in_bytes.store(true, Ordering::Relaxed);
    ops.work_done.store(p.done, Ordering::Relaxed);
    ops.work_total.store(p.total, Ordering::Relaxed);
}

/// The archive is fine but compressed in a way Iris has no reader for.
const fn can_not_read(e: &archive::ArchiveError) -> bool {
    matches!(
        e,
        archive::ArchiveError::UnsupportedMethod { .. }
            | archive::ArchiveError::SystemUnsupported { .. }
            | archive::ArchiveError::SystemReaderMissing { .. }
            | archive::ArchiveError::Component {
                unsupported: true,
                ..
            }
    )
}

/// The extraction stopped for a password: none was given, or it was wrong.
const fn needs_password(e: &archive::ArchiveError) -> bool {
    matches!(
        e,
        archive::ArchiveError::Encrypted | archive::ArchiveError::WrongPassword
    )
}

/// Maps a compress/extract result to a progress center outcome.
fn outcome(
    result: Result<bool, &archive::ArchiveError>,
) -> Result<crate::shell::OpOutcome, &archive::ArchiveError> {
    result.map(|cancelled| {
        if cancelled {
            crate::shell::OpOutcome::Cancelled
        } else {
            crate::shell::OpOutcome::Done
        }
    })
}

impl Explorer {
    /// Extracts `archive_path` into a new folder next to it, or `here`; `password` for a
    /// protected zip or 7z (#346), asked for after a first try without one. Waits for this tab's
    /// extraction or compression running now, if any (#407).
    pub(crate) fn extract_archive(
        &mut self,
        archive_path: PathBuf,
        here: bool,
        password: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let name = archive_path
            .file_name()
            .map_or_default(|n| n.to_string_lossy().into_owned());
        let Some(model) = self.model.as_ref() else {
            return;
        };
        let parent = model.path.clone();
        // Extracting into a new folder picks a unique name, among the items listed and the folders
        // the jobs before it will make. On a collision existing files still aren't overwritten.
        let (dest, folder) = if here {
            (parent, None)
        } else {
            let taken = self.taken_names(&parent);
            let folder =
                iris_core::path::unique_name(&folder_name_for(&name), |n| taken.contains(n));
            (parent.join(&folder), Some(folder))
        };
        self.extract_archive_to(
            archive_path,
            dest,
            folder,
            password,
            crate::archive_tools::NameEncoding::default(),
            None,
            cx,
        );
    }

    pub(crate) fn extract_archive_to(
        &mut self,
        archive_path: PathBuf,
        dest: PathBuf,
        folder: Option<String>,
        password: Option<String>,
        encoding: archive::NameEncoding,
        selection: Option<std::collections::HashSet<String>>,
        cx: &mut Context<Self>,
    ) {
        let name = archive_path
            .file_name()
            .map_or_default(|n| n.to_string_lossy().into_owned());
        let Some(kind) = archive_kind(&name) else {
            return;
        };
        let (job, ops) =
            crate::op_center::OpCenter::begin(cx, "op.extract", Some((name.clone(), 1)));
        let claim = dest
            .parent()
            .zip(dest.file_name())
            .map(|(p, n)| (p.to_owned(), n.to_string_lossy().to_lowercase()));
        let landing = ExtractionLanding {
            ask: self.events_tx.clone(),
            progress: Arc::clone(&ops),
        };
        self.queue_archive_job(
            ExtractJob {
                name,
                archive: Some(crate::archive_password::PasswordAsk {
                    archive: archive_path.clone(),
                    destination: dest.clone(),
                    select_folder: folder.clone(),
                    wrong: false,
                    encoding,
                    selection: selection.clone(),
                }),
                compress: false,
                job,
                ops,
                progress: ExtractProgress::default(),
                claim,
            },
            "extract",
            move |shell, progress, ops| {
                let decode = |bytes: &[u8]| encoding.decode(shell, bytes);
                let created = std::fs::create_dir(&dest).is_ok();
                // Only a directory created by this job can be undone as a unit.
                let made = (created && folder.is_some()).then(|| dest.clone());
                let stage = if created {
                    None
                } else {
                    tempfile::Builder::new()
                        .prefix(".iris-unpack-")
                        .tempdir_in(&dest)
                        .ok()
                };
                let result = archive::extract(
                    &archive_path,
                    stage
                        .as_ref()
                        .map_or(dest.as_path(), tempfile::TempDir::path),
                    kind,
                    &ExtractOptions {
                        test_only: false,
                        selection: selection.as_ref(),
                        member: None,
                        cancel: &ops.cancel,
                        progress,
                        decode_legacy: &decode,
                        password: password.as_deref(),
                        workers: archive_workers(shell, &archive_path, &dest),
                    },
                )
                .map_err(|e| archive::password_error(kind, e))
                .and_then(|summary| match stage {
                    Some(stage) => landing.place(stage.path(), &dest, shell, summary),
                    None => Ok(summary),
                });
                drop(password);
                // Stopped before writing anything (a password to ask for, a method Iris can't
                // read): the new folder goes. Only while it is empty, so nothing extracted is lost.
                if created && result.is_err() {
                    let _ = std::fs::remove_dir(&dest);
                }
                AppEvent::ExtractDone {
                    job,
                    result,
                    folder,
                    undo: ExtractUndo::of(made),
                }
            },
            cx,
        );
    }

    /// Zips into the same folder, named after the first item, or after the folder for several
    /// items (made unique). Runs in the background with cancellable progress in the banner, after
    /// this tab's extraction or compression running now, if any (#407).
    pub(super) fn start_compress(&mut self, targets: &[(PathBuf, bool)], cx: &mut Context<Self>) {
        let Some(model) = self.model.as_ref() else {
            return;
        };
        self.compress_into(targets, model.path.clone(), cx);
    }

    pub(super) fn compress_into(
        &mut self,
        targets: &[(PathBuf, bool)],
        parent: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let Some((first, _)) = targets.first() else {
            return;
        };
        let stem = zip_stem_for_targets(self.current_path(), targets);
        let taken = self.taken_names(&parent);
        let name = iris_core::path::unique_file_name(&stem, "zip", |n| taken.contains(n));
        let dest = parent.join(&name);
        let sources: Vec<PathBuf> = targets.iter().map(|(p, _)| p.clone()).collect();
        let first_name = first.file_name().map_or_else(
            || first.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        let (job, ops) =
            crate::op_center::OpCenter::begin(cx, "op.compress", Some((first_name, sources.len())));
        let claim = Some((parent, name.to_lowercase()));
        self.queue_archive_job(
            ExtractJob {
                name: name.clone(),
                archive: None,
                compress: true,
                job,
                ops,
                progress: ExtractProgress::default(),
                claim,
            },
            "compress",
            move |shell, progress, ops| {
                let local_time = |t: std::time::SystemTime| shell.local_parts(t);
                let result = archive::compress(
                    &sources,
                    &dest,
                    &archive::CompressOptions {
                        cancel: &ops.cancel,
                        progress,
                        local_time: &local_time,
                    },
                );
                let proof = result.as_ref().ok().and_then(|_| {
                    crate::platform::sys::capture_removals(std::slice::from_ref(&dest))
                });
                AppEvent::CompressDone {
                    job,
                    proof,
                    result,
                    name,
                    dest,
                }
            },
            cx,
        );
    }

    /// Names in `folder` (lowercase) that a new folder or zip can't take: the items listed, and
    /// what this tab's queued and running jobs will make there before it shows up.
    fn taken_names(&self, folder: &Path) -> std::collections::HashSet<String> {
        let listed = self
            .model
            .as_ref()
            .filter(|model| model.path == folder)
            .into_iter()
            .flat_map(|model| model.entries.iter().map(|e| e.name.to_lowercase()));
        let claimed = self
            .archives
            .jobs
            .iter()
            .filter_map(|job| job.claim.as_ref())
            .filter(|(parent, _)| parent == folder)
            .map(|(_, name)| name.clone());
        listed.chain(claimed).collect()
    }

    /// Puts `job` in this tab's line (#407) and starts its thread, which waits for the jobs before
    /// it (Cancel while waiting takes it out of the line), then runs `work` with the progress
    /// callback and sends back the event `work` returns.
    fn queue_archive_job(
        &mut self,
        job: ExtractJob,
        thread: &'static str,
        work: impl FnOnce(&dyn crate::shell::Shell, &ArchiveProgress<'_>, &OpProgress) -> AppEvent
        + Send
        + 'static,
        cx: &mut Context<Self>,
    ) {
        let (id, ops) = (job.job, Arc::clone(&job.ops));
        // Behind another job: "Queued" in the progress center from the start.
        if !self.archives.jobs.is_empty() {
            ops.queued.store(true, Ordering::Relaxed);
        }
        self.archives.jobs.push(job);
        self.notice.text = None;
        let tab = self.archives.line;
        let shell = Arc::clone(&self.services.shell);
        let tx = self.events_tx.clone();
        spawn_thread(thread, move || {
            let Some(_turn) = crate::op_queue::enter_archive(tab, &ops) else {
                let _ = tx.send(AppEvent::ArchiveJobDropped(id));
                return;
            };
            // Banner progress is sent at most every 100 ms to avoid flooding the UI; the progress
            // center reads counters directly.
            let last = Mutex::new(Instant::now());
            let progress_tx = tx.clone();
            let counters = Arc::clone(&ops);
            let progress = move |p: ExtractProgress| {
                report(&counters, p);
                let mut last = last.lock();
                if last.elapsed() >= Duration::from_millis(100) {
                    *last = Instant::now();
                    drop(last);
                    let _ = progress_tx.send(AppEvent::ExtractProgress {
                        job: id,
                        progress: p,
                    });
                }
            };
            let done = work(shell.as_ref(), &progress, ops.as_ref());
            let _ = tx.send(done);
        });
        cx.notify();
    }

    /// Takes the job with this progress center id out of the line.
    fn take_extract_job(&mut self, id: u64) -> Option<ExtractJob> {
        let at = self.archives.jobs.iter().position(|job| job.job == id)?;
        Some(self.archives.jobs.remove(at))
    }

    /// A job cancelled before its turn came: it did nothing, so it only leaves the line.
    pub(in crate::explorer) fn handle_archive_job_dropped(
        &mut self,
        id: u64,
        cx: &mut Context<Self>,
    ) {
        if let Some(job) = self.take_extract_job(id) {
            let verb = if job.compress {
                "op.compress"
            } else {
                "op.extract"
            };
            crate::op_center::OpCenter::finish(cx, job.job, verb, &outcome(Ok(true)));
        }
        cx.notify();
    }

    pub(in crate::explorer) fn handle_compress_done(
        &mut self,
        id: u64,
        result: Result<archive::CompressSummary, archive::ArchiveError>,
        name: String,
        dest: PathBuf,
        proof: Option<std::sync::Arc<crate::platform::types::RemovalSnapshot>>,
        cx: &mut Context<Self>,
    ) {
        if let Some(job) = self.take_extract_job(id) {
            // The count the job ends with, not the last progress tick the writer got to.
            if let Ok(s) = &result {
                job.ops.done.store(s.files, Ordering::Relaxed);
            }
            let state = outcome(result.as_ref().map(|s| s.cancelled));
            crate::op_center::OpCenter::finish(cx, job.job, "op.compress", &state);
        }
        match result {
            Err(e) => {
                self.error = Some(t!("compress.failed", name = name, error = e).into_owned());
            }
            Ok(s) if s.cancelled => {
                self.notice.text = Some(t!("compress.cancelled").into_owned());
            }
            Ok(s) => {
                let mut msg = tn!(
                    "compress.done",
                    usize::try_from(s.files).unwrap_or(usize::MAX),
                    name = name.as_str()
                )
                .into_owned();
                // A clean run is in the operation center only (#266); skipped files are worth a toast.
                if s.skipped > 0 {
                    msg.push_str(&t!("compress.skipped", count = s.skipped));
                    self.notice.text = Some(msg);
                }
                // Ctrl+Z moves the new archive to the recycle bin.
                let undo = crate::explorer::ops::UndoHistory::push(
                    cx,
                    "op.compress",
                    crate::shell::Undo::Remove(vec![dest.clone()]),
                    None,
                    true,
                    proof,
                );
                crate::op_center::OpCenter::set_undo(cx, id, undo);
                if dest.parent() == self.current_path() {
                    self.selection.select_name(Arc::from(name.as_str()));
                    self.scroll_to_cursor = Some(gpui::ScrollStrategy::Nearest);
                    self.resolve_cursor();
                    // Named in the render, where focus can be checked once it is listed (#409).
                    if !self.search.mode {
                        self.awaited.rename_archive(Arc::from(name.as_str()));
                    }
                }
            }
        }
        cx.notify();
    }

    pub(in crate::explorer) fn handle_extract_progress(
        &mut self,
        id: u64,
        p: ExtractProgress,
        cx: &mut Context<Self>,
    ) {
        if let Some(job) = self.archives.jobs.iter_mut().find(|job| job.job == id) {
            job.progress = p;
            cx.notify();
        }
    }

    pub(in crate::explorer) fn handle_extract_done(
        &mut self,
        id: u64,
        result: Result<ExtractSummary, archive::ArchiveError>,
        folder: Option<String>,
        undo: ExtractUndo,
        cx: &mut Context<Self>,
    ) {
        let job = self.take_extract_job(id);
        // A protected archive: ask for its password (again, if this one was wrong) instead of
        // failing. The try that stopped to ask isn't a job in the operation center.
        if let (Err(e), Some(job)) = (&result, &job)
            && needs_password(e)
            && let Some(mut ask) = job.archive.clone()
        {
            crate::op_center::OpCenter::forget(cx, job.job);
            ask.wrong = matches!(e, archive::ArchiveError::WrongPassword);
            cx.emit(ExplorerEvent::ArchivePassword(ask));
            cx.notify();
            return;
        }
        let archive = job
            .as_ref()
            .and_then(|j| j.archive.as_ref().map(|ask| ask.archive.clone()));
        let name = match job {
            Some(job) => {
                // The count the job ends with, not the last progress tick the writer got to.
                if let Ok(s) = &result {
                    job.ops.done.store(s.files, Ordering::Relaxed);
                }
                let state = outcome(result.as_ref().map(|s| s.cancelled));
                crate::op_center::OpCenter::finish(cx, job.job, "op.extract", &state);
                let files = job.ops.done.load(Ordering::Relaxed);
                self.record_extraction(job.job, undo, files, cx);
                job.name
            }
            None => String::new(),
        };
        match result {
            Err(e) => {
                self.error = Some(t!("extract.failed", name = name, error = e).into_owned());
                // Compressed in a way Iris can't read: the app Windows has for it may (#341).
                if can_not_read(&e) {
                    self.error_action = archive.map(crate::explorer::ErrorAction::OpenDefault);
                }
            }
            Ok(s) => {
                let count = s.files as usize;
                let mut msg = if s.cancelled {
                    tn!("extract.cancelled", count).into_owned()
                } else {
                    tn!("extract.done", count).into_owned()
                };
                if s.skipped_existing > 0 {
                    msg.push_str(&tn!(
                        "extract.skipped_existing",
                        usize::try_from(s.skipped_existing).unwrap_or(usize::MAX)
                    ));
                }
                if s.skipped_unsafe > 0 {
                    msg.push_str(&tn!(
                        "extract.skipped_unsafe",
                        usize::try_from(s.skipped_unsafe).unwrap_or(usize::MAX)
                    ));
                }
                // A clean, complete run is in the operation center only (#266).
                if s.cancelled || s.skipped_existing > 0 || s.skipped_unsafe > 0 {
                    self.notice.text = Some(msg);
                }
                if let Some(folder) = folder {
                    // Selected as soon as the new folder shows up in the list.
                    self.selection.select_name(Arc::from(folder.as_str()));
                    self.scroll_to_cursor = Some(gpui::ScrollStrategy::Nearest);
                    self.resolve_cursor();
                }
            }
        }
        cx.notify();
    }

    /// Delivers a compression's end without running one, so a test decides how it ended.
    #[cfg(test)]
    pub(crate) fn compress_done_for_test(
        &mut self,
        result: Result<archive::CompressSummary, archive::ArchiveError>,
        name: &str,
        dest: PathBuf,
        cx: &mut Context<Self>,
    ) {
        // Not a job of this tab's line: only the end is delivered.
        self.handle_compress_done(0, result, name.to_owned(), dest, None, cx);
    }

    /// Cancels the job the banner shows: the first in line, the one running.
    pub(crate) fn cancel_extract(&mut self) {
        if let Some(job) = self.archives.jobs.first() {
            job.ops.cancel.store(true, Ordering::Relaxed);
        }
    }
}

/// An item's name without its extension; a folder's name is whole.
fn stem_of(path: &std::path::Path, is_dir: bool) -> Option<&std::ffi::OsStr> {
    if is_dir {
        path.file_name()
    } else {
        path.file_stem().or_else(|| path.file_name())
    }
}

fn zip_stem_for(path: &std::path::Path, is_dir: bool) -> String {
    stem_of(path, is_dir).map_or_else(|| "archive".into(), |s| s.to_string_lossy().into_owned())
}

/// Whether all of `targets` have one name but for their extensions (`trip.jpg` and `trip.raw`).
fn share_a_stem(targets: &[(PathBuf, bool)]) -> bool {
    let mut stems = targets.iter().map(|(path, is_dir)| stem_of(path, *is_dir));
    let Some(Some(first)) = stems.next() else {
        return false;
    };
    stems.all(|stem| stem.is_some_and(|stem| stem.eq_ignore_ascii_case(first)))
}

/// The archive name for several items that all sit directly in `dir`: the folder's name, as
/// WinRAR, 7-Zip and Bandizip do (#409). `None` for one item, for items of one name with
/// different extensions, for items from other folders (a nested tree view), and for a folder
/// without a name (a drive or share root); the first item's name is used then.
fn zip_stem_for_selection(dir: &std::path::Path, targets: &[(PathBuf, bool)]) -> Option<String> {
    if share_a_stem(targets) || targets.iter().any(|(p, _)| p.parent() != Some(dir)) {
        return None;
    }
    let name = dir.file_name()?.to_string_lossy();
    (!name.trim().is_empty()).then(|| name.into_owned())
}

/// The archive name (without `.zip`) for `targets` compressed in `dir`: what the menu label says
/// and what [`Explorer::start_compress`] uses. `targets` is not empty.
pub(super) fn zip_stem_for_targets(
    dir: Option<&std::path::Path>,
    targets: &[(PathBuf, bool)],
) -> String {
    dir.and_then(|dir| zip_stem_for_selection(dir, targets))
        .unwrap_or_else(|| zip_stem_for(&targets[0].0, targets[0].1))
}

#[cfg(test)]
mod compress_name_tests {
    use super::{zip_stem_for_selection, zip_stem_for_targets};
    use std::path::{Path, PathBuf};

    fn items(paths: &[&str]) -> Vec<(PathBuf, bool)> {
        paths.iter().map(|p| (PathBuf::from(p), false)).collect()
    }

    #[test]
    fn several_items_take_the_folder_name() {
        let targets = items(&[r"C:\Work\Report\a.txt", r"C:\Work\Report\b.txt"]);
        assert_eq!(
            zip_stem_for_selection(Path::new(r"C:\Work\Report"), &targets).as_deref(),
            Some("Report")
        );
    }

    /// One document saved in several formats is named after it, a folder of that name with them
    /// too; a folder's dot is no extension.
    #[test]
    fn items_of_one_name_keep_it() {
        let dir = Path::new("Work").join("Report");
        let of = |items: &[(&str, bool)]| {
            let targets: Vec<(PathBuf, bool)> = items
                .iter()
                .map(|(name, is_dir)| (dir.join(name), *is_dir))
                .collect();
            zip_stem_for_targets(Some(&dir), &targets)
        };
        assert_eq!(of(&[("trip.docx", false), ("Trip.pdf", false)]), "trip");
        assert_eq!(of(&[("trip", true), ("trip.pdf", false)]), "trip");
        assert_eq!(of(&[("v1.2", true), ("v1.txt", false)]), "Report");
        assert_eq!(
            of(&[("trip.docx", false), ("trip.pdf", false), ("b.txt", false)]),
            "Report"
        );
    }

    #[test]
    fn one_item_keeps_its_own_name() {
        let targets = items(&[r"C:\Work\Report\a.txt"]);
        assert_eq!(
            zip_stem_for_selection(Path::new(r"C:\Work\Report"), &targets),
            None
        );
    }

    #[test]
    fn a_root_has_no_folder_name() {
        let targets = items(&[r"C:\a.txt", r"C:\b.txt"]);
        assert_eq!(zip_stem_for_selection(Path::new(r"C:\"), &targets), None);
        let share = items(&[r"\\srv\share\a.txt", r"\\srv\share\b.txt"]);
        assert_eq!(
            zip_stem_for_selection(Path::new(r"\\srv\share"), &share),
            None
        );
    }

    #[test]
    fn items_from_other_folders_keep_the_first_name() {
        let targets = items(&[r"C:\Work\Report\a.txt", r"C:\Work\Report\sub\b.txt"]);
        assert_eq!(
            zip_stem_for_selection(Path::new(r"C:\Work\Report"), &targets),
            None
        );
    }
}
