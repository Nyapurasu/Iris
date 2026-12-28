//! Remote locations (SFTP, WebDAV) in the shell layer: [`RemoteShell`] wraps the Windows shell
//! and handles every call that involves a remote URL, so the explorer runs its usual file
//! operations (copy, move, rename, new folder, delete, open, clipboard) on servers too.
//!
//! - Copying in uploads, copying out downloads, moves on one server are renames. Name conflicts
//!   are settled with the user first, as for any copy or move (`explorer/conflicts.rs`); nothing
//!   is written over but a file the user chose to replace, and a name taken after that is
//!   refused.
//! - Deleting on a server is permanent (the explorer confirms first); there is no undo.
//! - Opening downloads to the cache under `%TEMP%` and opens that copy. Changes to it are not
//!   uploaded back.
//! - Shell-only features (context menu extensions, Explorer, terminals, shortcuts, icons read
//!   from the file) answer "not available" for remote paths.

use std::collections::{HashMap, HashSet};
use std::io::{Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use iris_core::failure::FailReason;
use iris_core::remote::RemoteUrl;
use iris_core::{Entry, EntryKind};
use iris_remote::{NoProgress, RemoteError, Remotes, TransferSink};
use parking_lot::Mutex;

use crate::shell::WindowRef;
use crate::shell::{
    ClipboardFiles, CloudPin, CloudScan, DragImage, DragImageRequest, DragOutEnd, FileOp, Found,
    ItemFailure, Landing, NetConnect, OpOutcome, OpProgress, PdfRender, PickRequest, Place, Placed,
    RecentFilesVisibility, RecycledItem, Seen, SettledOp, Shell, ShellError, ShellMenu, Undo,
};

/// Largest file opened from a server (it is downloaded first).
const OPEN_MAX: u64 = 4 * 1024 * 1024 * 1024;
/// Most bytes downloaded to put remote items on the clipboard when they can't go there as
/// virtual files.
pub(crate) const STAGE_MAX: u64 = 512 * 1024 * 1024;

fn remote(path: &Path) -> Option<RemoteUrl> {
    RemoteUrl::from_path(path)
}

/// Progress of a remote transfer, written into the explorer's [`OpProgress`].
struct Sink<'a>(&'a OpProgress);

impl TransferSink for Sink<'_> {
    fn cancelled(&self) -> bool {
        self.0.cancel.load(Ordering::Relaxed)
    }
    fn add_bytes(&self, n: u64) {
        self.0.bytes.fetch_add(n, Ordering::Relaxed);
        self.0.work_done.fetch_add(n, Ordering::Relaxed);
    }
}

impl Sink<'_> {
    fn item_done(&self) {
        self.0.done.fetch_add(1, Ordering::Relaxed);
    }
    fn add_total(&self, bytes: u64) {
        self.0.work_in_bytes.store(true, Ordering::Relaxed);
        self.0.bytes_total.fetch_add(bytes, Ordering::Relaxed);
        self.0.work_total.fetch_add(bytes, Ordering::Relaxed);
    }
}

/// Name free in `taken` (lowercase names), Explorer style: `a (2).txt`, `folder (2)`.
pub(crate) fn free_name(name: &str, is_dir: bool, taken: &HashSet<String>) -> String {
    let exists = |n: &str| taken.contains(n);
    match name.rsplit_once('.') {
        Some((stem, ext)) if !is_dir && !stem.is_empty() => {
            iris_core::path::unique_file_name(stem, ext, exists)
        }
        _ => iris_core::path::unique_name(name, exists),
    }
}

type RemoteMoves = Option<Vec<iris_remote::hub::MoveSource>>;

#[derive(Default)]
struct Uploads {
    files: Vec<(PathBuf, u64, SystemTime)>,
    folders: Vec<PathBuf>,
}

impl Uploads {
    fn recycle(
        self,
        shell: &dyn Shell,
        owner: Option<WindowRef>,
        sink: &Sink<'_>,
    ) -> Result<(), ShellError> {
        let mut paths = Vec::with_capacity(self.files.len());
        for (path, size, modified) in self.files {
            if sink.cancelled() {
                return Err(RemoteError::Cancelled.into());
            }
            let now = std::fs::symlink_metadata(&path).map_err(RemoteError::from)?;
            if !now.is_file() || now.len() != size || now.modified().ok() != Some(modified) {
                return Err(RemoteError::Server(
                    "Source changed during transfer. Original kept.".into(),
                )
                .into());
            }
            paths.push(path);
        }
        if sink.cancelled()
            || (!paths.is_empty()
                && matches!(
                    shell.file_op(
                        &FileOp::Delete {
                            paths,
                            recycle: true
                        },
                        owner
                    )?,
                    OpOutcome::Cancelled
                ))
        {
            return Err(RemoteError::Cancelled.into());
        }
        for folder in self.folders {
            if sink.cancelled() {
                return Err(RemoteError::Cancelled.into());
            }
            std::fs::remove_dir(folder).map_err(RemoteError::from)?;
        }
        Ok(())
    }
}

/// Copies a local file or folder to `url` (which must not exist yet).
fn upload_tree(
    remotes: &Remotes,
    local: &Path,
    url: &RemoteUrl,
    sink: &Sink<'_>,
    uploads: &mut Option<Uploads>,
) -> Result<(), RemoteError> {
    if sink.cancelled() {
        return Err(RemoteError::Cancelled);
    }
    let meta = std::fs::symlink_metadata(local)?;
    if meta.is_symlink()
        && (uploads.is_some() || std::fs::metadata(local).is_ok_and(|m| m.is_dir()))
    {
        return skip_folder_link(uploads.is_some());
    }
    #[cfg(windows)]
    if meta.is_dir() && std::os::windows::fs::MetadataExt::file_attributes(&meta) & 0x400 != 0 {
        return skip_folder_link(uploads.is_some());
    }
    if meta.is_dir() {
        remotes.mkdir(url)?;
        let mut names = HashSet::new();
        for item in std::fs::read_dir(local)? {
            if sink.cancelled() {
                return Err(RemoteError::Cancelled);
            }
            let item = item?;
            let name = item.file_name().to_string_lossy().into_owned();
            let child =
                free_remote_child(remotes, url, &name, item.file_type()?.is_dir(), &mut names)?;
            upload_tree(remotes, &item.path(), &child, sink, uploads)?;
        }
        if let Some(log) = uploads {
            log.folders.push(local.to_owned());
        }
        remotes.restore_date(url, meta.modified().ok());
        sink.item_done();
        return Ok(());
    }
    let mut file = std::fs::File::open(local)?;
    let opened = file.metadata()?;
    let len = opened.len();
    sink.add_total(len);
    remotes.upload_file(local, url, &mut file, len, sink)?;
    remotes.restore_date(url, opened.modified().ok());
    if let Some(log) = uploads {
        log.files.push((local.to_owned(), len, opened.modified()?));
    }
    sink.item_done();
    Ok(())
}

/// Copies a remote file or folder to `local` (which must not exist yet).
fn download_tree(
    remotes: &Remotes,
    url: &RemoteUrl,
    entry: &Entry,
    local: &Path,
    sink: &Sink<'_>,
    moves: &mut RemoteMoves,
) -> Result<(), RemoteError> {
    if sink.cancelled() {
        return Err(RemoteError::Cancelled);
    }
    let version = moves
        .as_ref()
        .map(|_| remotes.move_source(url, entry))
        .transpose()?;
    match entry.kind {
        EntryKind::Dir => {
            std::fs::create_dir(local)?;
            let children = remotes.list(url)?;
            let mut taken = HashSet::new();
            for child in children {
                let name = iris_remote::hub::local_name(&child.name);
                let name = free_name(&name, child.is_dir_like(), &taken);
                taken.insert(name.to_lowercase());
                download_tree(
                    remotes,
                    &url.join(&child.name),
                    &child,
                    &local.join(name),
                    sink,
                    moves,
                )?;
            }
            if let Some(time) = entry.modified {
                let _ = iris_core::fs::set_modified(local, time);
            }
        }
        // A folder link on the server is not followed (it may loop).
        EntryKind::Link { is_dir: true } => return skip_folder_link(moves.is_some()),
        EntryKind::File | EntryKind::Link { is_dir: false } => {
            download_file(remotes, url, entry, local, sink, || Ok(false))?;
        }
    }
    if let (Some(log), Some(version)) = (moves, version) {
        log.push(version);
    }
    sink.item_done();
    Ok(())
}

fn skip_folder_link(moving: bool) -> Result<(), RemoteError> {
    if moving {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "Cannot move a folder link across file systems",
        )
        .into())
    } else {
        Ok(())
    }
}

fn download_file(
    remotes: &Remotes,
    url: &RemoteUrl,
    entry: &Entry,
    target: &Path,
    sink: &Sink<'_>,
    may_replace: impl FnOnce() -> Result<bool, RemoteError>,
) -> Result<(), RemoteError> {
    let parent = target.parent().ok_or(RemoteError::NotFound)?;
    let mut temp = tempfile::Builder::new()
        .prefix(".iris-transfer-")
        .tempfile_in(parent)?;
    sink.add_total(entry.size);
    remotes.download_entry(url, entry, temp.as_file_mut(), sink)?;
    if sink.cancelled() {
        return Err(RemoteError::Cancelled);
    }
    if let Some(time) = entry.modified {
        let _ = temp.as_file().set_modified(time);
    }
    temp.as_file().sync_all()?;
    if may_replace()? {
        temp.persist(target)
    } else {
        temp.persist_noclobber(target)
    }
    .map_err(|error| error.error)?;
    Ok(())
}

/// Relaying one file at a time keeps server names intact, including case variants.
fn relay_tree(
    remotes: &Remotes,
    from: &RemoteUrl,
    entry: &Entry,
    to: &RemoteUrl,
    sink: &Sink<'_>,
    moves: &mut RemoteMoves,
) -> Result<(), RemoteError> {
    if sink.cancelled() {
        return Err(RemoteError::Cancelled);
    }
    let version = moves
        .as_ref()
        .map(|_| remotes.move_source(from, entry))
        .transpose()?;
    match entry.kind {
        EntryKind::Dir => {
            remotes.mkdir(to)?;
            let mut names = HashSet::new();
            for child in remotes.list(from)? {
                if sink.cancelled() {
                    return Err(RemoteError::Cancelled);
                }
                let target =
                    free_remote_child(remotes, to, &child.name, child.is_dir_like(), &mut names)?;
                relay_tree(
                    remotes,
                    &from.join(&child.name),
                    &child,
                    &target,
                    sink,
                    moves,
                )?;
            }
        }
        EntryKind::Link { is_dir: true } => return skip_folder_link(moves.is_some()),
        EntryKind::File | EntryKind::Link { is_dir: false } => {
            std::fs::create_dir_all(remotes.cache_dir())?;
            let mut file = tempfile::tempfile_in(remotes.cache_dir())?;
            sink.add_total(entry.size.saturating_mul(2));
            remotes.download_entry(from, entry, &mut file, sink)?;
            let bytes = file.metadata()?.len();
            file.seek(SeekFrom::Start(0))?;
            remotes.upload_file(Path::new(""), to, &mut file, bytes, sink)?;
        }
    }
    remotes.restore_date(to, entry.modified);
    if let (Some(log), Some(version)) = (moves, version) {
        log.push(version);
    }
    sink.item_done();
    Ok(())
}

fn free_remote_child(
    remotes: &Remotes,
    folder: &RemoteUrl,
    name: &str,
    is_dir: bool,
    taken: &mut HashSet<String>,
) -> Result<RemoteUrl, RemoteError> {
    let desired = folder.join(name);
    if taken.insert(name.to_lowercase()) {
        return Ok(desired);
    }
    // SFTP servers can distinguish case. Query only when two incoming names could alias.
    match remotes.stat(&desired) {
        Err(RemoteError::NotFound) => Ok(desired),
        Ok(_) => {
            let name = free_name(name, is_dir, taken);
            taken.insert(name.to_lowercase());
            Ok(folder.join(&name))
        }
        Err(error) => Err(error),
    }
}

/// Reserve a private name before writing anything at a server destination.
fn remote_stage(remotes: &Remotes, folder: &RemoteUrl) -> Result<RemoteUrl, RemoteError> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    loop {
        let serial = NEXT.fetch_add(1, Ordering::Relaxed);
        let stage = folder.join(&format!(
            ".iris-transfer-{}-{stamp}-{serial}",
            std::process::id()
        ));
        match remotes.mkdir(&stage) {
            Ok(()) => return Ok(stage),
            Err(RemoteError::Exists) => {}
            Err(error) => return Err(error),
        }
    }
}

fn write_remote(
    remotes: &Remotes,
    folder: &RemoteUrl,
    target: &RemoteUrl,
    source_on_server: Option<&RemoteUrl>,
    sink: &Sink<'_>,
    prepare: impl FnOnce(&RemoteUrl) -> Result<(), RemoteError>,
    may_replace: impl FnOnce() -> Result<bool, RemoteError>,
) -> Result<(), RemoteError> {
    let stage = remote_stage(remotes, folder)?;
    let new = stage.join("new");
    let old = stage.join("old");
    let mut keep_backup = false;
    let result = (|| {
        if source_on_server.is_none() {
            prepare(&new)?;
        }
        if sink.cancelled() {
            return Err(RemoteError::Cancelled);
        }
        let replace = may_replace()?;
        if replace {
            // SFTP v3 has no portable overwrite operation. Preserve the old file until the
            // complete new file is ready, and restore it if publishing fails.
            keep_backup = true;
            remotes.rename(target, &old)?;
        }
        let installed = remotes.rename(source_on_server.unwrap_or(&new), target);
        if replace && (installed.is_ok() || remotes.rename(&old, target).is_ok()) {
            keep_backup = false;
        }
        installed
    })();
    if keep_backup {
        log::warn!(
            "remote transfer: previous destination retained at {}",
            old.path
        );
    } else if let Err(error) = remotes.delete(&stage, &NoProgress) {
        log::debug!("remote transfer: staging folder cleanup failed: {error}");
    }
    result
}

/// Lowercase names already in a local folder.
fn local_names(dir: &Path) -> HashSet<String> {
    std::fs::read_dir(dir).map_or_default(|rd| {
        rd.filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().to_lowercase())
            .collect()
    })
}

// ───────────────────────── Virtual files (#529) ─────────────────────────

/// Longest relative name a file descriptor holds (`cFileName`: 260 units with the terminator).
const MAX_VIRTUAL_NAME: usize = 259;

/// One file or folder of remote items handed to another program as a virtual file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct VirtualItem {
    /// Where it goes in the target folder: a Windows name for each level, joined by `\`.
    pub(crate) rel: String,
    /// The file on the server; `None` for a folder.
    pub(crate) url: Option<RemoteUrl>,
    /// Bytes, for files whose size is listed.
    pub(crate) size: Option<u64>,
    pub(crate) modified: Option<SystemTime>,
}

impl VirtualItem {
    pub(crate) const fn is_dir(&self) -> bool {
        self.url.is_none()
    }
}

/// An item given, and the part of [`Listing::items`] it is.
#[derive(Debug)]
pub(crate) struct Top {
    pub(crate) url: RemoteUrl,
    /// The item as it was given (the path the panes show it under).
    pub(crate) path: PathBuf,
    pub(crate) range: std::ops::Range<usize>,
    /// Nothing under it was left out (a folder link, a name too long).
    pub(crate) whole: bool,
}

/// Every file and folder of some remote items, each folder before what is in it.
#[derive(Debug, Default)]
pub(crate) struct Listing {
    pub(crate) items: Vec<VirtualItem>,
    pub(crate) tops: Vec<Top>,
    /// Per item: a program read all of its bytes (folders: from the start).
    read: Vec<std::sync::atomic::AtomicBool>,
    /// A program said it moved the items (a cut): each original goes once it is read in full.
    moved_out: std::sync::atomic::AtomicBool,
    /// Per top: its original was handed over for deletion already.
    taken: Vec<std::sync::atomic::AtomicBool>,
}

impl Listing {
    /// A program read all of item `index`.
    pub(crate) fn mark_read(&self, index: usize) {
        if let Some(read) = self.read.get(index) {
            read.store(true, Ordering::Relaxed);
        }
    }

    /// Whether a program read all of item `index`.
    pub(crate) fn was_read(&self, index: usize) -> bool {
        self.read
            .get(index)
            .is_some_and(|read| read.load(Ordering::Relaxed))
    }

    /// The items given that a program read in full, all of what is under them included: after
    /// it moved them, only these originals may be deleted.
    pub(crate) fn fully_read(&self) -> Vec<RemoteUrl> {
        self.tops
            .iter()
            .filter(|top| top.whole && !top.range.is_empty())
            .filter(|top| top.range.clone().all(|i| self.was_read(i)))
            .map(|top| top.url.clone())
            .collect()
    }

    /// Records that a program moved the items; whether it had said so before.
    pub(crate) fn set_moved_out(&self) -> bool {
        self.moved_out.swap(true, Ordering::Relaxed)
    }

    /// Whether a program said it moved the items.
    pub(crate) fn moved_out(&self) -> bool {
        self.moved_out.load(Ordering::Relaxed)
    }

    /// The items given that are read in full (as [`Self::fully_read`]) and not handed over for
    /// deletion yet, with their paths; each is handed over once.
    pub(crate) fn take_fully_read(&self) -> Vec<(RemoteUrl, PathBuf)> {
        self.tops
            .iter()
            .zip(&self.taken)
            .filter(|(top, _)| top.whole && !top.range.is_empty())
            .filter(|(top, _)| top.range.clone().all(|i| self.was_read(i)))
            .filter(|(_, taken)| !taken.swap(true, Ordering::Relaxed))
            .map(|(top, _)| (top.url.clone(), top.path.clone()))
            .collect()
    }
}

/// Lists remote items as virtual files: each one, and everything under a folder. Folder links
/// are not followed (they may loop); names too long for a descriptor are left out. Background
/// thread.
pub(crate) fn list_virtual(remotes: &Remotes, sources: &[PathBuf]) -> Result<Listing, RemoteError> {
    let mut listing = Listing::default();
    let mut taken = HashSet::new();
    for source in sources {
        let url = remote(source).ok_or(RemoteError::NotFound)?;
        let entry = remotes.stat(&url)?;
        let name = free_name(
            &iris_remote::hub::local_name(&entry.name),
            entry.is_dir_like(),
            &taken,
        );
        taken.insert(name.to_lowercase());
        let start = listing.items.len();
        let whole = list_tree(remotes, &url, &entry, name, &mut listing.items)?;
        let range = start..listing.items.len();
        listing.tops.push(Top {
            url,
            path: source.clone(),
            range,
            whole,
        });
    }
    listing.read = listing
        .items
        .iter()
        .map(|item| std::sync::atomic::AtomicBool::new(item.is_dir()))
        .collect();
    listing.taken = listing
        .tops
        .iter()
        .map(|_| std::sync::atomic::AtomicBool::new(false))
        .collect();
    Ok(listing)
}

/// Adds `entry` as `rel`, and what is in it; whether nothing was left out.
fn list_tree(
    remotes: &Remotes,
    url: &RemoteUrl,
    entry: &Entry,
    rel: String,
    out: &mut Vec<VirtualItem>,
) -> Result<bool, RemoteError> {
    if rel.encode_utf16().count() > MAX_VIRTUAL_NAME {
        log::warn!("not handed to another program, the name is too long: {rel}");
        return Ok(false);
    }
    match entry.kind {
        EntryKind::Dir => {
            let mut whole = true;
            let mut taken = HashSet::new();
            out.push(VirtualItem {
                rel: rel.clone(),
                url: None,
                size: None,
                modified: entry.modified,
            });
            for child in remotes.list(url)? {
                let name = free_name(
                    &iris_remote::hub::local_name(&child.name),
                    child.is_dir_like(),
                    &taken,
                );
                taken.insert(name.to_lowercase());
                let child_url = url.join(&child.name);
                whole &= list_tree(remotes, &child_url, &child, format!("{rel}\\{name}"), out)?;
            }
            Ok(whole)
        }
        // A folder link on the server is not followed (it may loop).
        EntryKind::Link { is_dir: true } => Ok(false),
        EntryKind::File | EntryKind::Link { is_dir: false } => {
            out.push(VirtualItem {
                rel,
                url: Some(url.clone()),
                size: (entry.kind == EntryKind::File).then_some(entry.size),
                modified: entry.modified,
            });
            Ok(true)
        }
    }
}

/// Remote items copied, cut or dragged to other programs as virtual files (#529): listed when a
/// program first asks what they are, read from the server only as it reads their bytes.
pub(crate) struct RemoteItems {
    pub(crate) remotes: Arc<Remotes>,
    /// The items given (remote paths), in order.
    pub(crate) sources: Vec<PathBuf>,
    /// Cut: a program that moves them may have the originals deleted.
    pub(crate) cut: bool,
    listing: Mutex<Option<Arc<Listing>>>,
}

impl RemoteItems {
    pub(crate) fn new(remotes: Arc<Remotes>, sources: Vec<PathBuf>, cut: bool) -> Arc<Self> {
        Arc::new(Self {
            remotes,
            sources,
            cut,
            listing: Mutex::new(None),
        })
    }

    /// The listing, made from the server on the first call (one caller lists, the others wait
    /// for it). Background thread.
    #[expect(
        clippy::significant_drop_tightening,
        reason = "held while listing, so the other callers wait for this one instead of listing too"
    )]
    pub(crate) fn listing(&self) -> Result<Arc<Listing>, RemoteError> {
        let mut slot = self.listing.lock();
        if let Some(listing) = &*slot {
            return Ok(Arc::clone(listing));
        }
        let listing = Arc::new(list_virtual(&self.remotes, &self.sources)?);
        *slot = Some(Arc::clone(&listing));
        Ok(listing)
    }

    /// The listing if it is made already; never waits.
    pub(crate) fn listed(&self) -> Option<Arc<Listing>> {
        self.listing.try_lock().and_then(|slot| slot.clone())
    }
}

/// A fresh folder under the cache for one staging (clipboard, drag out, copy between servers).
fn stage_dir(remotes: &Remotes) -> std::io::Result<PathBuf> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let dir = remotes
        .cache_dir()
        .join("staged")
        .join(format!("{stamp}-{n}"));
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// A staging folder that is deleted when this is dropped, unless [`Self::keep`] is called: a
/// staging that fails partway leaves nothing behind (#529).
struct StageGuard(Option<PathBuf>);

impl StageGuard {
    /// The folder stays (its copies are in use).
    fn keep(&mut self) {
        self.0 = None;
    }
}

impl Drop for StageGuard {
    fn drop(&mut self) {
        if let Some(dir) = self.0.take()
            && let Err(err) = std::fs::remove_dir_all(&dir)
            && err.kind() != std::io::ErrorKind::NotFound
        {
            log::info!("staging folder {} not removed: {err}", dir.display());
        }
    }
}

/// Downloads remote items into a new staging folder and returns their local copies, in order
/// (local paths pass through). Refuses past `max` bytes in total. If anything fails, the
/// staging folder is deleted again. Background thread.
pub(crate) fn stage_local_copies(
    remotes: &Remotes,
    paths: &[PathBuf],
    max: u64,
) -> Result<Vec<PathBuf>, RemoteError> {
    let progress = OpProgress::default();
    let sink = Sink(&progress);
    let mut staged = StageGuard(None);
    let mut out = Vec::with_capacity(paths.len());
    let mut names = HashSet::new();
    for path in paths {
        let Some(url) = remote(path) else {
            out.push(path.clone());
            continue;
        };
        let entry = remotes.stat(&url)?;
        if progress.bytes.load(Ordering::Relaxed) + entry.size > max {
            return Err(RemoteError::TooLarge);
        }
        let dir = if let Some(d) = &staged.0 {
            d.clone()
        } else {
            let d = stage_dir(remotes)?;
            staged.0 = Some(d.clone());
            d
        };
        let name = iris_remote::hub::local_name(&entry.name);
        let name = free_name(&name, entry.is_dir_like(), &names);
        names.insert(name.to_lowercase());
        let local = dir.join(name);
        download_tree(remotes, &url, &entry, &local, &sink, &mut None)?;
        if progress.bytes.load(Ordering::Relaxed) > max {
            return Err(RemoteError::TooLarge);
        }
        out.push(local);
    }
    staged.keep();
    Ok(out)
}

/// How long copies in the download cache are kept: older ones go at the next start (#529).
const CACHE_MAX_AGE: Duration = Duration::from_hours(24);

/// Deletes what earlier runs left in the download cache `dir` (#529): staging folders older
/// than [`CACHE_MAX_AGE`] (copies made for the clipboard or a drag out), and downloaded copies
/// (opened files, previews) not used for as long and not open in a program now. Only touches
/// the folders Iris makes there. Background thread.
pub(crate) fn prune_cache(dir: &Path, now: SystemTime) {
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in read.flatten() {
        if !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name == "staged" {
            prune_staged(&entry.path(), now);
        } else if is_fetch_folder(&name) {
            prune_fetched(&entry.path(), now);
        }
    }
}

/// Whether `time` is longer ago than [`CACHE_MAX_AGE`]; unknown times are not.
fn is_stale(time: Option<SystemTime>, now: SystemTime) -> bool {
    time.is_some_and(|t| now.duration_since(t).is_ok_and(|age| age > CACHE_MAX_AGE))
}

/// The download cache's folders are named by 16 hex digits of a hash (`Remotes::fetch`).
fn is_fetch_folder(name: &str) -> bool {
    name.len() == 16 && name.bytes().all(|b| b.is_ascii_hexdigit())
}

/// When a staging folder was made, from its name (`<milliseconds since 1970>-<n>`, see
/// [`stage_dir`]).
fn staged_time(name: &str) -> Option<SystemTime> {
    let millis: u64 = name.split_once('-')?.0.parse().ok()?;
    Some(SystemTime::UNIX_EPOCH + Duration::from_millis(millis))
}

fn prune_staged(staged: &Path, now: SystemTime) {
    let Ok(read) = std::fs::read_dir(staged) else {
        return;
    };
    for entry in read.flatten() {
        let time = staged_time(&entry.file_name().to_string_lossy())
            .or_else(|| entry.metadata().ok().and_then(|m| m.created().ok()));
        if !is_stale(time, now) {
            continue;
        }
        let path = entry.path();
        let removed = if entry.file_type().is_ok_and(|t| t.is_dir()) {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        };
        if let Err(err) = removed {
            log::info!("old staging {} not removed: {err}", path.display());
        }
    }
}

fn prune_fetched(folder: &Path, now: SystemTime) {
    let Ok(read) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in read.flatten() {
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        // Last used: downloaded (created), or found in the cache again (`Remotes::fetch` sets
        // the access time then, as Windows may not keep it).
        let used = [meta.created().ok(), meta.accessed().ok()]
            .into_iter()
            .flatten()
            .max();
        let path = entry.path();
        if meta.is_file()
            && is_stale(used, now)
            && !in_use(&path)
            && let Err(err) = std::fs::remove_file(&path)
        {
            log::debug!("old download {} not removed: {err}", path.display());
        }
    }
    // An old folder left empty goes too (a new one may be about to get a download).
    let made = std::fs::metadata(folder).and_then(|m| m.created()).ok();
    if is_stale(made, now) {
        let _ = std::fs::remove_dir(folder);
    }
}

/// Whether a program has the file open: opening it without sharing then fails.
fn in_use(path: &Path) -> bool {
    crate::platform::sys::file_in_use(path)
}

/// HTTP that always fails (WinHTTP unavailable, tests).
struct NoHttp;

impl iris_remote::dav::Transport for NoHttp {
    fn send(
        &self,
        _: iris_remote::dav::Request<'_>,
        _: &mut dyn std::io::Write,
        _: iris_remote::dav::Progress<'_>,
    ) -> Result<u16, RemoteError> {
        Err(RemoteError::Server("HTTP is unavailable".into()))
    }
}

/// The app's remote hub: host keys in `%APPDATA%\Iris\known_hosts`, downloads
/// under `%TEMP%\Iris\remote`, passwords in Credential Manager. Applies the saved locations' key
/// files. Touches no network.
pub(crate) fn start(
    store: &gpui::Entity<crate::settings::SettingsStore>,
    cx: &gpui::App,
) -> Arc<Remotes> {
    let known_hosts = crate::paths::known_hosts_file();
    let transport: Arc<dyn iris_remote::dav::Transport> =
        match crate::platform::sys::webdav_transport() {
            Some(http) => http,
            None => Arc::new(NoHttp),
        };
    let remotes = Remotes::new(iris_remote::RemotesConfig {
        known_hosts,
        cache_dir: crate::paths::remote_cache_dir(),
        secrets: Arc::new(crate::platform::sys::SystemSecrets),
        transport,
        portable: Arc::new(crate::platform::sys::SystemPortable::new()),
    });
    let mut places = Vec::new();
    for place in &store.read(cx).settings.remote_places {
        if let Some(url) = remote(&place.url) {
            remotes.set_key_file(&url, place.key_file.clone());
            places.push(url);
        }
    }
    // Passwords saved by host alone, before 0.12.3, go under their location's name.
    crate::explorer::spawn_thread("remote-saved-passwords", move || {
        use iris_remote::creds::SecretStore as _;
        crate::platform::sys::SystemSecrets.adopt_host_passwords(&places);
    });
    for origin in &store.read(cx).settings.insecure_http {
        if let Some(url) = remote(Path::new(origin)) {
            remotes.set_insecure_allowed(&url, true);
        }
    }
    let cache = remotes.cache_dir().to_path_buf();
    crate::explorer::spawn_thread("remote-cache-prune", move || {
        prune_cache(&cache, SystemTime::now());
    });
    let (changed, folders) = flume::unbounded::<PathBuf>();
    if CHANGED.set(changed).is_ok() {
        cx.spawn(async move |cx| {
            while let Ok(folder) = folders.recv_async().await {
                cx.update(|cx| crate::workspace::reload_remote_everywhere(&folder, cx));
            }
        })
        .detach();
    }
    remotes
}

/// Where [`changed_elsewhere`] sends folders, for the UI ([`start`]).
static CHANGED: std::sync::OnceLock<flume::Sender<PathBuf>> = std::sync::OnceLock::new();

/// A remote folder changed outside Iris's own operations: a program moved cut items out of it
/// (#529). Servers send no change notifications, so the panes showing it relist, as after an
/// operation of Iris's. Any thread.
pub(crate) fn changed_elsewhere(folder: PathBuf) {
    if let Some(changed) = CHANGED.get() {
        let _ = changed.send(folder);
    }
}

/// Whether the user allowed sending the password over plain http to the server of `path`.
/// Menus use this to offer [`revoke_insecure_http`] only where it applies.
pub(crate) fn insecure_http_allowed(remotes: &Remotes, path: &Path) -> bool {
    remote(path).is_some_and(|url| remotes.insecure_allowed(&url))
}

/// Takes back the plain-http allowance for the server of `path` (a saved location's menu
/// entry "Require a secure connection"). The next sign-in over http asks again.
pub(crate) fn revoke_insecure_http(remotes: &Remotes, path: &Path, cx: &mut gpui::App) {
    let Some(url) = remote(path) else {
        return;
    };
    remotes.set_insecure_allowed(&url, false);
    let origin = url.origin();
    crate::settings::SettingsStore::global(cx).update(cx, |s, cx| {
        s.update(|st| st.set_insecure_http(&origin, false), cx);
    });
}

/// A hub for tests: keys in memory, nothing remembered, no HTTP.
#[cfg(test)]
pub(crate) fn test_remotes() -> Arc<Remotes> {
    Remotes::new(iris_remote::RemotesConfig {
        known_hosts: None,
        cache_dir: std::env::temp_dir().join(format!("arke-test-remote-{}", std::process::id())),
        secrets: Arc::new(iris_remote::creds::NoSecrets),
        transport: Arc::new(NoHttp),
        portable: Arc::new(iris_remote::mtp::NoDevices),
    })
}

/// A hub for tests with these phones, its download cache in `cache_dir`.
#[cfg(test)]
pub(crate) fn test_remotes_with(
    portable: Arc<dyn iris_remote::mtp::Portable>,
    cache_dir: PathBuf,
) -> Arc<Remotes> {
    Remotes::new(iris_remote::RemotesConfig {
        known_hosts: None,
        cache_dir,
        secrets: Arc::new(iris_remote::creds::NoSecrets),
        transport: Arc::new(NoHttp),
        portable,
    })
}

/// The Windows shell plus remote locations (see the module docs).
pub(crate) struct RemoteShell {
    inner: Arc<dyn Shell>,
    remotes: Arc<Remotes>,
    /// Remote items last copied or cut to the clipboard.
    clip: Mutex<Option<ClipRecord>>,
}

/// Remote items Iris put on the clipboard: pasted inside Iris, the originals are copied or moved
/// straight from the server (with progress), whatever other programs are given.
#[derive(Clone)]
struct ClipRecord {
    /// The clipboard sequence number right after.
    seq: u32,
    paths: Vec<PathBuf>,
    cut: bool,
}

impl RemoteShell {
    pub(crate) fn new(inner: Arc<dyn Shell>, remotes: Arc<Remotes>) -> Self {
        Self {
            inner,
            remotes,
            clip: Mutex::new(None),
        }
    }

    /// Remote items on the clipboard as virtual files, nothing downloaded (#529). `None` if they
    /// can't be (some are local, or the system refused): then they are staged.
    fn set_virtual(&self, files: &ClipboardFiles) -> Result<Option<u32>, ShellError> {
        if !files.paths.iter().all(|p| remote(p).is_some()) {
            return Ok(None);
        }
        let items = RemoteItems::new(Arc::clone(&self.remotes), files.paths.clone(), files.cut);
        match self.inner.set_clipboard_remote(&items) {
            Ok(seq) => Ok(Some(seq)),
            // Staging would only download to find the clipboard still busy.
            Err(ShellError::ClipboardBusy) => Err(ShellError::ClipboardBusy),
            Err(err) => {
                log::warn!("remote items not on the clipboard as virtual files: {err}");
                Ok(None)
            }
        }
    }

    /// Local copies on the clipboard, downloaded first (up to [`STAGE_MAX`]): what other
    /// programs get when the items can't go there as virtual files.
    fn set_staged(&self, files: &ClipboardFiles) -> Result<u32, ShellError> {
        let staged = match stage_local_copies(&self.remotes, &files.paths, STAGE_MAX) {
            Ok(staged) => staged,
            Err(RemoteError::TooLarge) => return Err(ShellError::RemoteClipTooLarge),
            Err(err) => return Err(err.into()),
        };
        self.inner.set_clipboard_files(&ClipboardFiles {
            paths: staged,
            cut: false,
        })
    }

    fn touches_remote(op: &FileOp) -> bool {
        match op {
            FileOp::Copy { sources, dest } | FileOp::Move { sources, dest } => {
                remote(dest).is_some() || sources.iter().any(|p| remote(p).is_some())
            }
            FileOp::Delete { paths, .. } => paths.iter().any(|p| remote(p).is_some()),
            FileOp::Rename { path, .. } => remote(path).is_some(),
            FileOp::RenameMany { items } => items.iter().any(|(p, _)| remote(p).is_some()),
            FileOp::NewFolder { parent, .. } | FileOp::NewFile { parent, .. } => {
                remote(parent).is_some()
            }
        }
    }

    fn need(path: &Path) -> Result<RemoteUrl, RemoteError> {
        remote(path).ok_or(RemoteError::NotFound)
    }

    fn remote_op(
        &self,
        op: &FileOp,
        owner: Option<WindowRef>,
        progress: &Arc<OpProgress>,
    ) -> Result<(), ShellError> {
        let remotes = &*self.remotes;
        let sink = Sink(progress);
        match op {
            // Not settled with the user: every item under its own name, and one whose name is
            // taken is refused.
            FileOp::Copy { .. } | FileOp::Move { .. } => {
                self.transfer(&SettledOp::unchecked(op.clone()), owner, progress)
            }
            FileOp::Delete { paths, .. } => {
                for path in paths {
                    remotes.delete(&Self::need(path)?, &sink)?;
                    sink.item_done();
                }
                Ok(())
            }
            FileOp::Rename { path, new_name } => {
                let from = Self::need(path)?;
                let to = from.parent().unwrap_or_else(|| from.clone()).join(new_name);
                Ok(remotes.rename(&from, &to)?)
            }
            FileOp::RenameMany { items } => {
                for (path, new_name) in items {
                    let from = Self::need(path)?;
                    let to = from.parent().unwrap_or_else(|| from.clone()).join(new_name);
                    remotes.rename(&from, &to)?;
                }
                Ok(())
            }
            FileOp::NewFolder { parent, name } => {
                Ok(remotes.mkdir(&Self::need(parent)?.join(name))?)
            }
            FileOp::NewFile { parent, name } => {
                let actual = remotes.create_empty(&Self::need(parent)?.join(name))?;
                let _ = progress.remote_leaf.set(actual);
                Ok(())
            }
        }
    }

    /// The names in `folder`, local or on a server, lowercased.
    fn names_in(&self, folder: &Path) -> HashSet<String> {
        match remote(folder) {
            Some(url) => self
                .remotes
                .list(&url)
                .map_or_default(|entries| entries.iter().map(|e| e.name.to_lowercase()).collect()),
            None => local_names(folder),
        }
    }

    /// What is at `target` now, on a server or here.
    /// What the listing of its folder says is at `target` now, which is on a server or device.
    fn listed_at(&self, target: &Path) -> Option<Found> {
        let (folder, name) = (remote(target.parent()?)?, target.file_name()?.to_str()?);
        let entries = self.remotes.list(&folder).ok()?;
        let entry = entries.iter().find(|entry| &*entry.name == name)?;
        Some(Found {
            is_dir: entry.is_dir_like(),
            size: entry.size,
            modified: entry.modified,
        })
    }

    /// Whether an item can be written at `target`, where `found` is now: nothing, or still the
    /// file of `replaced` the user chose to replace.
    fn may_write(&self, replaced: &[Seen], target: &Path, found: Option<&Found>) -> bool {
        if SettledOp::may_write(replaced, None, target, found) {
            return true;
        }
        let (Some(found), Some(_)) = (found, remote(target)) else {
            return false;
        };
        let key = iris_core::path::key(target);
        let mut chosen = (replaced.iter())
            .filter(|seen| iris_core::path::key(&seen.path) == key && seen.size == found.size);
        chosen.any(|seen| {
            remote(target).is_some_and(|url| url.scheme == iris_core::remote::Scheme::Ftp)
                && (seen.modified.is_some() && !found.is_dir)
                && self
                    .listed_at(target)
                    .is_some_and(|listed| seen.is(&listed))
        })
    }

    fn found_at(&self, target: &Path) -> Option<Found> {
        let found = |is_dir: bool, size: u64, modified: Option<SystemTime>| Found {
            is_dir,
            size,
            modified,
        };
        match remote(target) {
            Some(url) => match self.remotes.stat(&url) {
                Ok(e) => Some(found(e.is_dir_like(), e.size, e.modified)),
                Err(RemoteError::NotFound) => None,
                Err(_) => Some(Found::UNKNOWN),
            },
            None => match std::fs::symlink_metadata(target) {
                Ok(m) => Some(found(m.is_dir(), m.len(), m.modified().ok())),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(_) => Some(Found::UNKNOWN),
            },
        }
    }

    /// A settled copy or move between any mix of local and remote locations: each item lands
    /// where it was settled (`explorer/conflicts.rs`), and one whose target is taken by
    /// anything but a file the user chose to replace, still as they saw it, is refused and
    /// reported. Items from here to here go through the Windows shell, settled the same way.
    #[expect(
        clippy::too_many_lines,
        reason = "one item at a time, whichever way it goes: up, down, across or on one server"
    )]
    fn transfer(
        &self,
        op: &SettledOp,
        owner: Option<WindowRef>,
        progress: &Arc<OpProgress>,
    ) -> Result<(), ShellError> {
        let remotes = &*self.remotes;
        let sink = Sink(progress);
        if sink.cancelled() {
            return Err(RemoteError::Cancelled.into());
        }
        let is_move = op.is_move();
        let (local, items): (Vec<Placed>, Vec<Placed>) = op
            .items
            .iter()
            .cloned()
            .partition(|item| remote(&item.source).is_none() && remote(&item.folder).is_none());
        // Discover totals while walking the source once. Never stat a cancelled batch.
        let mut failed: Vec<ItemFailure> = Vec::new();
        let mut moved_local = is_move.then(Uploads::default);
        // Names in the folders copies beside themselves go into, read once.
        let mut names: HashMap<String, HashSet<String>> = HashMap::new();
        for item in &items {
            if sink.cancelled() {
                return Err(RemoteError::Cancelled.into());
            }
            let entry = remote(&item.source)
                .map(|url| remotes.stat(&url))
                .transpose()?;
            let to_server = remote(&item.folder);
            let own = match &entry {
                Some(e) if to_server.is_none() => iris_remote::hub::local_name(&e.name),
                Some(e) => e.name.to_string(),
                None => item
                    .source
                    .file_name()
                    .map_or_default(|n| n.to_string_lossy().into_owned()),
            };
            let is_dir = entry
                .as_ref()
                .map_or_else(|| item.source.is_dir(), Entry::is_dir_like);
            let name = match &item.landing {
                Landing::Renamed(name) => name.clone(),
                Landing::Duplicate => {
                    let taken = names
                        .entry(iris_core::path::key(&item.folder))
                        .or_insert_with(|| self.names_in(&item.folder));
                    let name = free_name(&own, is_dir, taken);
                    taken.insert(name.to_lowercase());
                    name
                }
                Landing::Free | Landing::Replaces => own,
            };
            let target = item.folder.join(&name);
            let found = self.found_at(&target);
            let replacing = item.landing == Landing::Replaces;
            let replaced: &[Seen] = if replacing { &op.replaced } else { &[] };
            if !self.may_write(replaced, &target, found.as_ref()) {
                failed.push(ItemFailure::new(
                    target,
                    FailReason::NameTaken,
                    String::new(),
                ));
                continue;
            }
            let may_replace = || {
                let now = self.found_at(&target);
                if self.may_write(replaced, &target, now.as_ref()) {
                    Ok(now.is_some())
                } else {
                    Err(RemoteError::Exists)
                }
            };
            let mut moves = is_move.then(Vec::new);
            match (remote(&item.source), to_server, entry) {
                (None, Some(folder), _) => {
                    let url = folder.join(&name);
                    write_remote(
                        remotes,
                        &folder,
                        &url,
                        None,
                        &sink,
                        |temp| upload_tree(remotes, &item.source, temp, &sink, &mut moved_local),
                        may_replace,
                    )?;
                }
                (Some(from), Some(folder), Some(entry)) => {
                    let url = folder.join(&name);
                    let rename = is_move && from.same_origin(&folder);
                    write_remote(
                        remotes,
                        &folder,
                        &url,
                        rename.then_some(&from),
                        &sink,
                        |temp| relay_tree(remotes, &from, &entry, temp, &sink, &mut moves),
                        may_replace,
                    )?;
                    if rename {
                        sink.item_done();
                    }
                }
                (Some(from), None, Some(entry)) => match entry.kind {
                    EntryKind::Dir => {
                        let stage = tempfile::Builder::new()
                            .prefix(".iris-transfer-")
                            .tempdir_in(&item.folder)
                            .map_err(RemoteError::from)?;
                        let tree = stage.path().join("new");
                        download_tree(remotes, &from, &entry, &tree, &sink, &mut moves)?;
                        if sink.cancelled() {
                            return Err(RemoteError::Cancelled.into());
                        }
                        if may_replace()? {
                            return Err(RemoteError::Exists.into());
                        }
                        std::fs::rename(tree, &target).map_err(RemoteError::from)?;
                    }
                    EntryKind::Link { is_dir: true } => skip_folder_link(is_move)?,
                    EntryKind::File | EntryKind::Link { is_dir: false } => {
                        if let Some(log) = &mut moves {
                            log.push(remotes.move_source(&from, &entry)?);
                        }
                        download_file(remotes, &from, &entry, &target, &sink, may_replace)?;
                        sink.item_done();
                    }
                },
                // From here to here goes through the shell (`local`); a remote item that
                // couldn't be read has failed above.
                _ => {}
            }
            for source in moves.into_iter().flatten() {
                remotes.remove_transferred(source, &sink)?;
            }
            if let Some(results) = progress
                .item_results
                .get()
                .or_else(|| progress.duplicate_results.get())
            {
                use iris_platform::types::{FileItemOutcome, FileItemResult};
                results.lock().push(FileItemResult {
                    source: item.source.clone(),
                    outcome: FileItemOutcome::Done(Some(target)),
                });
            }
        }
        if !local.is_empty() {
            let (result, _) = self
                .inner
                .file_op_settled(&op.with_items(local), owner, progress);
            match result {
                Ok(OpOutcome::Done) => {}
                Ok(OpOutcome::Cancelled) => return Err(RemoteError::Cancelled.into()),
                Err(ShellError::Items { failed: more }) => failed.extend(more),
                Err(e) => return Err(e),
            }
        }
        if let Some(uploads) = moved_local.filter(|u| !u.files.is_empty() || !u.folders.is_empty())
        {
            uploads.recycle(self.inner.as_ref(), owner, &sink)?;
            // Folders here whose items were moved one by one into folders of the same names on
            // the server; one that still holds anything stays. Folders on a server stay: a
            // delete there takes everything in them.
            for folder in op.emptied.iter().filter(|f| remote(f).is_none()) {
                let _ = std::fs::remove_dir(folder);
            }
        }
        if failed.is_empty() {
            Ok(())
        } else {
            Err(ShellError::Items { failed })
        }
    }
}

fn outcome(result: Result<(), ShellError>) -> Result<OpOutcome, ShellError> {
    match result {
        Ok(()) => Ok(OpOutcome::Done),
        Err(ShellError::Remote(RemoteError::Cancelled)) => Ok(OpOutcome::Cancelled),
        Err(e) => Err(e),
    }
}

impl Shell for RemoteShell {
    fn load_places(&self) -> Vec<Place> {
        let mut places = self.inner.load_places();
        places.extend(phone_places());
        places
    }
    fn quick_access_pinned(&self) -> Option<Vec<PathBuf>> {
        self.inner.quick_access_pinned()
    }
    fn drives_now(&self) -> Option<Vec<(PathBuf, u32)>> {
        self.inner.drives_now()
    }
    fn recent_files_visibility(&self) -> RecentFilesVisibility {
        self.inner.recent_files_visibility()
    }

    fn set_recent_files_visible(&self, visible: bool) -> Result<(), ShellError> {
        self.inner.set_recent_files_visible(visible)
    }

    fn file_favorites(&self) -> Option<Vec<PathBuf>> {
        self.inner.file_favorites()
    }

    fn set_file_favorite(&self, path: &Path, favorite: bool) -> Result<(), ShellError> {
        if remote(path).is_some() {
            return Err(ShellError::Unsupported);
        }
        self.inner.set_file_favorite(path, favorite)
    }
    fn window_at_cursor(&self) -> Option<(WindowRef, (i32, i32))> {
        self.inner.window_at_cursor()
    }
    fn disk_spaces(&self, roots: &[PathBuf]) -> Vec<(PathBuf, (u64, u64))> {
        self.inner.disk_spaces(roots)
    }
    fn open(&self, path: &Path, sort: Option<iris_core::SortSpec>) -> Result<(), ShellError> {
        match remote(path) {
            // A downloaded copy has no folder to step through.
            Some(url) => {
                let local = self.remotes.fetch(&url, OPEN_MAX)?;
                self.inner.open(&local, None)
            }
            None => self.inner.open(path, sort),
        }
    }
    fn expand_env(&self, input: &str) -> String {
        self.inner.expand_env(input)
    }
    fn format_time(&self, time: SystemTime) -> String {
        self.inner.format_time(time)
    }
    fn format_time_short(&self, time: SystemTime) -> String {
        self.inner.format_time_short(time)
    }
    fn format_time_with(
        &self,
        time: SystemTime,
        format: iris_core::format::DateTimeFormat,
    ) -> String {
        self.inner.format_time_with(time, format)
    }
    fn file_op(&self, op: &FileOp, owner: Option<WindowRef>) -> Result<OpOutcome, ShellError> {
        if Self::touches_remote(op) {
            let progress = Arc::new(OpProgress::default());
            return outcome(self.remote_op(op, owner, &progress));
        }
        self.inner.file_op(op, owner)
    }
    fn file_op_undoable(
        &self,
        op: &FileOp,
        owner: Option<WindowRef>,
    ) -> (Result<OpOutcome, ShellError>, Option<Undo>) {
        if Self::touches_remote(op) {
            return (self.file_op(op, owner), None);
        }
        self.inner.file_op_undoable(op, owner)
    }
    fn file_op_tracked(
        &self,
        op: &FileOp,
        owner: Option<WindowRef>,
        progress: &Arc<OpProgress>,
    ) -> (Result<OpOutcome, ShellError>, Option<Undo>) {
        if Self::touches_remote(op) {
            // No undo on servers: there is no recycle bin to put things back from.
            return (outcome(self.remote_op(op, owner, progress)), None);
        }
        self.inner.file_op_tracked(op, owner, progress)
    }
    fn file_op_settled(
        &self,
        op: &SettledOp,
        owner: Option<WindowRef>,
        progress: &Arc<OpProgress>,
    ) -> (Result<OpOutcome, ShellError>, Option<Undo>) {
        if Self::touches_remote(&op.op) {
            // No undo on servers, as above.
            return (outcome(self.transfer(op, owner, progress)), None);
        }
        self.inner.file_op_settled(op, owner, progress)
    }
    fn can_elevate(&self, paths: &[PathBuf]) -> bool {
        // Servers and phones have permissions of their own.
        !paths.iter().any(|p| remote(p).is_some()) && self.inner.can_elevate(paths)
    }
    fn file_op_elevated(
        &self,
        op: &SettledOp,
        owner: Option<WindowRef>,
        progress: &Arc<OpProgress>,
    ) -> Result<OpOutcome, ShellError> {
        if Self::touches_remote(&op.op) {
            return Err(ShellError::NotOnRemote);
        }
        self.inner.file_op_elevated(op, owner, progress)
    }
    fn drag_out(
        &self,
        paths: &[PathBuf],
        offers: crate::shell::DragOffers,
        image: Option<&DragImage>,
        after_lost_press: bool,
    ) -> Result<DragOutEnd, ShellError> {
        // Remote drags hand over virtual files (`drag_out_remote`), never URLs.
        if paths.iter().any(|p| remote(p).is_some()) {
            return Ok(DragOutEnd::Finished);
        }
        self.inner.drag_out(paths, offers, image, after_lost_press)
    }
    fn drag_out_remote(
        &self,
        items: &Arc<RemoteItems>,
        image: Option<&DragImage>,
        after_lost_press: bool,
    ) -> Result<DragOutEnd, ShellError> {
        self.inner.drag_out_remote(items, image, after_lost_press)
    }
    fn covered_at_cursor(&self, owner: Option<WindowRef>) -> bool {
        self.inner.covered_at_cursor(owner)
    }
    fn drag_image(
        &self,
        base: Option<iris_core::thumbs::Thumbnail>,
        request: &DragImageRequest,
    ) -> Option<DragImage> {
        if remote(&request.path).is_some() {
            let request = DragImageRequest {
                own_icon: false,
                ..request.clone()
            };
            return self.inner.drag_image(base, &request);
        }
        self.inner.drag_image(base, request)
    }
    fn undo(&self, undo: &Undo, owner: Option<WindowRef>) -> Result<OpOutcome, ShellError> {
        self.inner.undo(undo, owner)
    }
    fn undo_tracked(
        &self,
        undo: &Undo,
        owner: Option<WindowRef>,
        progress: &Arc<OpProgress>,
    ) -> Result<OpOutcome, ShellError> {
        self.inner.undo_tracked(undo, owner, progress)
    }
    fn recycle_bin_watch_dirs(&self) -> Vec<PathBuf> {
        self.inner.recycle_bin_watch_dirs()
    }
    fn recycle_bin(
        &self,
        found: &mut dyn FnMut(Vec<RecycledItem>) -> bool,
    ) -> Result<usize, ShellError> {
        self.inner.recycle_bin(found)
    }
    fn recycle_restore(
        &self,
        items: &[RecycledItem],
        owner: Option<WindowRef>,
    ) -> Result<OpOutcome, ShellError> {
        self.inner.recycle_restore(items, owner)
    }
    fn recycle_restore_to(
        &self,
        items: &[RecycledItem],
        dest: &Path,
        owner: Option<WindowRef>,
    ) -> Result<OpOutcome, ShellError> {
        self.inner.recycle_restore_to(items, dest, owner)
    }
    fn recycle_drag_ids(
        &self,
        items: &[RecycledItem],
    ) -> Result<crate::shell::RecycleIds, ShellError> {
        self.inner.recycle_drag_ids(items)
    }
    fn drag_out_recycled(
        &self,
        ids: &crate::shell::RecycleIds,
        image: Option<&DragImage>,
        after_lost_press: bool,
    ) -> Result<DragOutEnd, ShellError> {
        self.inner.drag_out_recycled(ids, image, after_lost_press)
    }
    fn recycle_purge(
        &self,
        items: &[RecycledItem],
        progress: &OpProgress,
    ) -> Result<OpOutcome, ShellError> {
        self.inner.recycle_purge(items, progress)
    }
    fn set_clipboard_files(&self, files: &ClipboardFiles) -> Result<u32, ShellError> {
        if !files.paths.iter().any(|p| remote(p).is_some()) {
            *self.clip.lock() = None;
            return self.inner.set_clipboard_files(files);
        }
        // Other programs get virtual files, read from the server as they paste, or else local
        // copies; inside Iris, a paste transfers the originals.
        let seq = match self.set_virtual(files)? {
            Some(seq) => seq,
            None => self.set_staged(files)?,
        };
        *self.clip.lock() = Some(ClipRecord {
            seq,
            paths: files.paths.clone(),
            cut: files.cut,
        });
        Ok(seq)
    }
    fn clipboard_files(&self) -> Result<Option<(ClipboardFiles, u32)>, ShellError> {
        let record = self.clip.lock().clone();
        if let Some(record) = record
            && (self.inner.clipboard_seq() == record.seq
                || self.inner.clipboard_is_remote(record.seq))
        {
            let files = ClipboardFiles {
                paths: record.paths,
                cut: record.cut,
            };
            return Ok(Some((files, record.seq)));
        }
        self.inner.clipboard_files()
    }
    fn set_clipboard_remote(&self, items: &Arc<RemoteItems>) -> Result<u32, ShellError> {
        self.inner.set_clipboard_remote(items)
    }
    fn clipboard_is_remote(&self, seq: u32) -> bool {
        self.inner.clipboard_is_remote(seq)
    }
    fn clipboard_virtual_files(&self) -> Result<Option<crate::platform::VirtualDrop>, ShellError> {
        self.inner.clipboard_virtual_files()
    }
    fn keep_cut_if(&self, files: &ClipboardFiles, seq: u32) {
        if !files.paths.iter().any(|p| remote(p).is_some()) {
            self.inner.keep_cut_if(files, seq);
        }
    }
    fn clear_clipboard_if(&self, seq: u32) {
        self.inner.clear_clipboard_if(seq);
    }
    fn clipboard_seq(&self) -> u32 {
        self.inner.clipboard_seq()
    }
    fn clipboard_has_content(&self) -> bool {
        self.inner.clipboard_has_content()
    }
    fn clipboard_content(&self, seq: u32) -> Result<(&'static str, Vec<u8>), ShellError> {
        self.inner.clipboard_content(seq)
    }
    fn clipboard_has_files(&self) -> bool {
        self.inner.clipboard_has_files()
    }
    fn is_local_disk(&self, path: &Path) -> bool {
        remote(path).is_none() && self.inner.is_local_disk(path)
    }
    fn is_fixed_disk(&self, path: &Path) -> bool {
        remote(path).is_none() && self.inner.is_fixed_disk(path)
    }
    fn has_recycle_bin(&self, path: &Path) -> bool {
        remote(path).is_none() && self.inner.has_recycle_bin(path)
    }
    fn file_icon(&self, path: &Path, size: u32) -> Option<iris_core::thumbs::Thumbnail> {
        if remote(path).is_some() {
            return None;
        }
        self.inner.file_icon(path, size)
    }
    fn type_icon(&self, ext: &str, px: u32) -> Option<iris_core::thumbs::Thumbnail> {
        self.inner.type_icon(ext, px)
    }
    fn attribute_icon(
        &self,
        ext: &str,
        folder: bool,
        px: u32,
    ) -> Option<iris_core::thumbs::Thumbnail> {
        self.inner.attribute_icon(ext, folder, px)
    }
    fn drive_icon(&self, remote: bool, px: u32) -> Option<iris_core::thumbs::Thumbnail> {
        self.inner.drive_icon(remote, px)
    }
    fn home_icon(&self, px: u32) -> Option<iris_core::thumbs::Thumbnail> {
        self.inner.home_icon(px)
    }
    fn this_pc_icon(&self, px: u32) -> Option<iris_core::thumbs::Thumbnail> {
        self.inner.this_pc_icon(px)
    }
    fn recycle_bin_icon(&self, px: u32) -> Option<iris_core::thumbs::Thumbnail> {
        self.inner.recycle_bin_icon(px)
    }
    fn supports_stock_warmup(&self) -> bool {
        self.inner.supports_stock_warmup()
    }
    fn custom_drive_icon(&self, root: &Path, px: u32) -> Option<iris_core::thumbs::Thumbnail> {
        self.inner.custom_drive_icon(root, px)
    }
    fn has_thumbnail_handler(&self, extension: &str) -> bool {
        self.inner.has_thumbnail_handler(extension)
    }

    fn onedrive_thumbnail(
        &self,
        path: &Path,
        px: u32,
    ) -> Result<Option<iris_core::thumbs::Thumbnail>, ShellError> {
        if remote(path).is_some() {
            return Ok(None);
        }
        self.inner.onedrive_thumbnail(path, px)
    }
    fn shell_thumbnail_cached(
        &self,
        path: &Path,
        px: u32,
    ) -> Result<Option<iris_core::thumbs::Thumbnail>, ShellError> {
        if remote(path).is_some() {
            return Ok(None);
        }
        self.inner.shell_thumbnail_cached(path, px)
    }
    fn shell_thumbnail(
        &self,
        path: &Path,
        max_side: u32,
    ) -> Result<Option<iris_core::thumbs::Thumbnail>, ShellError> {
        if remote(path).is_some() {
            return Ok(None);
        }
        self.inner.shell_thumbnail(path, max_side)
    }
    fn folder_thumbnail(
        &self,
        path: &Path,
        max_side: u32,
    ) -> Result<Option<iris_core::thumbs::Thumbnail>, ShellError> {
        if remote(path).is_some() {
            return Ok(None);
        }
        self.inner.folder_thumbnail(path, max_side)
    }
    fn media_details(
        &self,
        path: &Path,
    ) -> Result<Option<iris_core::media_info::MediaDetails>, ShellError> {
        if remote(path).is_some() {
            return Ok(None);
        }
        self.inner.media_details(path)
    }
    fn open_video(&self, path: &Path, max: (u32, u32)) -> Option<crate::video_host::VideoSession> {
        if remote(path).is_some() {
            return None;
        }
        self.inner.open_video(path, max)
    }
    fn icon_resource(
        &self,
        path: &Path,
        index: i32,
        px: u32,
    ) -> Option<iris_core::thumbs::Thumbnail> {
        if remote(path).is_some() {
            return None;
        }
        self.inner.icon_resource(path, index, px)
    }
    fn shell_menu(
        &self,
        paths: &[PathBuf],
        background: bool,
        extended: bool,
    ) -> Result<ShellMenu, ShellError> {
        if paths.iter().any(|p| remote(p).is_some()) {
            return Err(ShellError::NotOnRemote);
        }
        self.inner.shell_menu(paths, background, extended)
    }
    fn shell_menu_prefetch(&self) -> bool {
        self.inner.shell_menu_prefetch()
    }
    fn shell_new_items(&self) -> &[crate::shell::ShellNewItem] {
        self.inner.shell_new_items()
    }
    fn create_shell_new(
        &self,
        dir: &Path,
        index: usize,
        new_prefix: &str,
    ) -> Result<Option<crate::platform::types::CreatedFile>, ShellError> {
        if remote(dir).is_some() {
            return Err(ShellError::NotOnRemote);
        }
        self.inner.create_shell_new(dir, index, new_prefix)
    }
    fn invoke_shell_menu(
        &self,
        session: u64,
        id: u32,
        client_point: (i32, i32),
        owner: Option<WindowRef>,
    ) -> Result<(), ShellError> {
        self.inner
            .invoke_shell_menu(session, id, client_point, owner)
    }
    fn release_shell_menu(&self, session: u64) {
        self.inner.release_shell_menu(session);
    }
    fn fill_shell_submenu(
        &self,
        session: u64,
        index: u32,
    ) -> Result<Vec<crate::shell::ShellMenuEntry>, ShellError> {
        self.inner.fill_shell_submenu(session, index)
    }
    fn packaged_commands_of_type(&self, kind: &str) -> Vec<String> {
        self.inner.packaged_commands_of_type(kind)
    }
    fn blocked_shell_extensions(&self) -> Arc<[String]> {
        self.inner.blocked_shell_extensions()
    }
    fn shell_menu_kind(&self, paths: &[PathBuf], background: bool) -> Option<String> {
        if paths.iter().any(|p| remote(p).is_some()) {
            return None;
        }
        self.inner.shell_menu_kind(paths, background)
    }
    fn packaged_item_types(&self, clsid: &str) -> Vec<String> {
        self.inner.packaged_item_types(clsid)
    }
    fn com_class_registered(&self, clsid: &str) -> bool {
        self.inner.com_class_registered(clsid)
    }
    fn packaged_commands(&self, kind: &str) -> Vec<String> {
        self.inner.packaged_commands(kind)
    }
    fn shell_menu_handlers(
        &self,
        paths: &[PathBuf],
        background: bool,
    ) -> Result<Vec<crate::shell::MenuHandler>, ShellError> {
        if paths.iter().any(|p| remote(p).is_some()) {
            return Err(ShellError::NotOnRemote);
        }
        self.inner.shell_menu_handlers(paths, background)
    }
    fn shell_menu_handler(
        &self,
        paths: &[PathBuf],
        background: bool,
        extended: bool,
        handler: &crate::shell::MenuHandler,
        group: u64,
    ) -> Result<(ShellMenu, std::time::Duration), ShellError> {
        if paths.iter().any(|p| remote(p).is_some()) {
            return Err(ShellError::NotOnRemote);
        }
        self.inner
            .shell_menu_handler(paths, background, extended, handler, group)
    }
    fn shell_drop_handlers(
        &self,
        folder: &Path,
    ) -> Result<Vec<crate::shell::MenuHandler>, ShellError> {
        if remote(folder).is_some() {
            return Err(ShellError::NotOnRemote);
        }
        self.inner.shell_drop_handlers(folder)
    }
    fn shell_drop_handler(
        &self,
        paths: &[PathBuf],
        folder: &Path,
        handler: &crate::shell::MenuHandler,
        group: u64,
    ) -> Result<(ShellMenu, std::time::Duration), ShellError> {
        if remote(folder).is_some() || paths.iter().any(|p| remote(p).is_some()) {
            return Err(ShellError::NotOnRemote);
        }
        self.inner.shell_drop_handler(paths, folder, handler, group)
    }
    fn set_clipboard_text(&self, text: &str) -> Result<(), ShellError> {
        self.inner.set_clipboard_text(text)
    }
    fn reveal_in_explorer(&self, path: &Path, select: bool) -> Result<(), ShellError> {
        const FTP_PATH: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
            .remove(b'/')
            .remove(b'.')
            .remove(b'-')
            .remove(b'_')
            .remove(b'~');
        if let Some(url) = remote(path) {
            // File Explorer asks for its own credentials. Never pass userinfo on the command
            // line or rewrite a secure protocol as FTP.
            if select
                || url.scheme != iris_core::remote::Scheme::Ftp
                || !url
                    .host
                    .chars()
                    .all(|c| c.is_alphanumeric() || ".-_:".contains(c))
            {
                return Err(ShellError::NotOnRemote);
            }
            let encoded = percent_encoding::utf8_percent_encode(&url.path, FTP_PATH);
            let target = format!("ftp://{}{encoded}", url.host_port());
            return self.inner.reveal_in_explorer(Path::new(&target), false);
        }
        self.inner.reveal_in_explorer(path, select)
    }
    fn file_details(&self, path: &Path) -> crate::shell::FileDetails {
        if remote(path).is_some() {
            return crate::shell::FileDetails::default();
        }
        self.inner.file_details(path)
    }
    fn set_attributes(&self, paths: &[PathBuf], set: u32, clear: u32) -> Result<(), ShellError> {
        if paths.iter().any(|p| remote(p).is_some()) {
            return Err(ShellError::NotOnRemote);
        }
        self.inner.set_attributes(paths, set, clear)
    }
    fn is_blocked(&self, path: &Path) -> bool {
        remote(path).is_none() && self.inner.is_blocked(path)
    }
    fn unblock(&self, path: &Path) -> Result<(), ShellError> {
        if remote(path).is_some() {
            return Err(ShellError::NotOnRemote);
        }
        self.inner.unblock(path)
    }
    fn default_app(&self, path: &Path) -> Option<String> {
        if remote(path).is_some() {
            return None;
        }
        self.inner.default_app(path)
    }
    fn volume_info(&self, root: &Path) -> Option<crate::shell::VolumeInfo> {
        if remote(root).is_some() {
            return None;
        }
        self.inner.volume_info(root)
    }
    fn show_properties(
        &self,
        paths: &[PathBuf],
        owner: Option<WindowRef>,
    ) -> Result<(), ShellError> {
        if paths.iter().any(|p| remote(p).is_some()) {
            return Err(ShellError::NotOnRemote);
        }
        self.inner.show_properties(paths, owner)
    }
    fn shortcut_target(&self, path: &Path) -> Option<(PathBuf, bool)> {
        if remote(path).is_some() {
            return None;
        }
        self.inner.shortcut_target(path)
    }
    fn shortcut_record(&self, path: &Path) -> Option<(PathBuf, Option<bool>)> {
        if remote(path).is_some() {
            return None;
        }
        self.inner.shortcut_record(path)
    }
    fn set_cloud_pin(&self, paths: &[PathBuf], pin: CloudPin) -> Result<(), ShellError> {
        if paths.iter().any(|p| remote(p).is_some()) {
            return Err(ShellError::NotOnRemote);
        }
        self.inner.set_cloud_pin(paths, pin)
    }
    fn create_shortcuts(
        &self,
        sources: &[PathBuf],
        dest: &Path,
    ) -> Result<Vec<PathBuf>, ShellError> {
        if remote(dest).is_some() || sources.iter().any(|p| remote(p).is_some()) {
            return Err(ShellError::NotOnRemote);
        }
        self.inner.create_shortcuts(sources, dest)
    }
    fn recent_files(&self, limit: usize) -> Vec<crate::home::RecentFile> {
        self.inner.recent_files(limit)
    }
    fn is_ejectable(&self, root: &Path) -> bool {
        remote(root).is_none() && self.inner.is_ejectable(root)
    }
    fn is_optical(&self, root: &Path) -> bool {
        remote(root).is_none() && self.inner.is_optical(root)
    }
    fn disc_media(&self, root: &Path) -> crate::shell::DiscMedia {
        if remote(root).is_some() {
            return crate::shell::DiscMedia::NotOptical;
        }
        self.inner.disc_media(root)
    }
    fn eject_drive(&self, root: &Path) -> Result<(), ShellError> {
        self.inner.eject_drive(root)
    }
    fn eject_with_windows(&self, root: &Path) -> Result<(), ShellError> {
        self.inner.eject_with_windows(root)
    }
    fn format_drive(&self, root: &Path, owner: Option<WindowRef>) -> Result<(), ShellError> {
        if remote(root).is_some() {
            return Err(ShellError::NotOnRemote);
        }
        self.inner.format_drive(root, owner)
    }
    fn disk_cleanup(&self, root: &Path) -> Result<(), ShellError> {
        if remote(root).is_some() {
            return Err(ShellError::NotOnRemote);
        }
        self.inner.disk_cleanup(root)
    }
    fn choose_app(&self, path: &Path, owner: Option<WindowRef>) -> Result<(), ShellError> {
        if remote(path).is_some() {
            return Err(ShellError::NotOnRemote);
        }
        self.inner.choose_app(path, owner)
    }
    fn open_terminal(&self, dir: &Path) -> Result<(), ShellError> {
        if remote(dir).is_some() {
            return Err(ShellError::NotOnRemote);
        }
        self.inner.open_terminal(dir)
    }
    fn run_in(&self, command_line: &str, dir: &Path) -> Result<(), ShellError> {
        if remote(dir).is_some() {
            return Err(ShellError::NotOnRemote);
        }
        self.inner.run_in(command_line, dir)
    }
    fn run_program(&self, program: &Path, args: &std::ffi::OsStr) -> Result<(), ShellError> {
        self.inner.run_program(program, args)
    }
    fn run_with_files(&self, program: &Path, files: &[PathBuf]) -> Result<(), ShellError> {
        if remote(program).is_some() || files.iter().any(|f| remote(f).is_some()) {
            return Err(ShellError::NotOnRemote);
        }
        self.inner.run_with_files(program, files)
    }
    fn write_pipe(&self, pipe: &str, line: &str) -> Result<(), ShellError> {
        self.inner.write_pipe(pipe, line)
    }
    fn local_parts(&self, time: SystemTime) -> Option<[u16; 6]> {
        self.inner.local_parts(time)
    }
    fn decode_ansi(&self, bytes: &[u8]) -> String {
        self.inner.decode_ansi(bytes)
    }
    fn solid_state(&self, path: &Path) -> bool {
        remote(path).is_none() && self.inner.solid_state(path)
    }
    fn net_probe(&self) -> Option<Arc<dyn iris_core::net::NetProbe>> {
        self.inner.net_probe()
    }
    fn net_connect(&self, request: &NetConnect) -> Result<Option<u32>, ShellError> {
        self.inner.net_connect(request)
    }
    fn net_disconnect(&self, drive: &Path) -> Result<(), ShellError> {
        self.inner.net_disconnect(drive)
    }
    fn set_autostart(&self, on: bool) -> Result<(), ShellError> {
        self.inner.set_autostart(on)
    }
    fn set_start_menu(&self, on: bool) -> Result<(), ShellError> {
        self.inner.set_start_menu(on)
    }
    fn taskbar_app_id(&self) -> Option<String> {
        self.inner.taskbar_app_id()
    }
    fn update_pinned_shortcuts(&self) -> Result<usize, ShellError> {
        self.inner.update_pinned_shortcuts()
    }
    fn map_drive_dialog(&self, owner: Option<WindowRef>) -> Result<bool, ShellError> {
        self.inner.map_drive_dialog(owner)
    }
    fn disconnect_drive_dialog(&self, owner: Option<WindowRef>) -> Result<bool, ShellError> {
        self.inner.disconnect_drive_dialog(owner)
    }
    fn pick_file(
        &self,
        request: &PickRequest,
        owner: Option<WindowRef>,
    ) -> Result<Option<PathBuf>, ShellError> {
        self.inner.pick_file(request, owner)
    }
    fn drive_key(&self, path: &Path) -> String {
        // One queue per server connection: jobs on the same server take turns.
        remote(path).map_or_else(|| self.inner.drive_key(path), |url| url.origin())
    }
    fn render_pdf(&self, path: &Path, page: u32, max: (u32, u32)) -> Result<PdfRender, ShellError> {
        if remote(path).is_some() {
            return Err(ShellError::NotOnRemote);
        }
        self.inner.render_pdf(path, page, max)
    }
    fn pdf_thumbnail(
        &self,
        path: &Path,
        max_side: u32,
    ) -> Result<Option<iris_core::thumbs::Thumbnail>, ShellError> {
        if remote(path).is_some() {
            return Ok(None);
        }
        // The local shell renders it in the thumbnail host; the trait's default would render it
        // in this process.
        self.inner.pdf_thumbnail(path, max_side)
    }
    fn cloud_scan(&self, dir: &Path, items: &[Arc<str>]) -> CloudScan {
        if remote(dir).is_some() {
            return CloudScan::default();
        }
        self.inner.cloud_scan(dir, items)
    }
    fn bitlocker_locked(&self, path: &Path) -> bool {
        remote(path).is_none() && self.inner.bitlocker_locked(path)
    }
    fn bitlocker_authorize(
        &self,
        path: &Path,
    ) -> Result<Option<crate::shell::BitLockerSession<'_>>, ShellError> {
        self.inner.bitlocker_authorize(path)
    }
    fn bitlocker_unlock(&self, path: &Path, owner: Option<WindowRef>) -> Result<bool, ShellError> {
        self.inner.bitlocker_unlock(path, owner)
    }
    fn cloud_verify(&self, dir: &Path, plain: Vec<Arc<str>>) -> (Vec<Arc<str>>, Vec<Arc<str>>) {
        if remote(dir).is_some() {
            return (plain, Vec::new());
        }
        self.inner.cloud_verify(dir, plain)
    }
    fn cloud_visible_items(
        &self,
        dir: &Path,
        items: &[crate::shell::CloudItem],
        native: bool,
        google: bool,
    ) -> crate::shell::CloudItems {
        if remote(dir).is_some() {
            return crate::shell::CloudItems::default();
        }
        self.inner.cloud_visible_items(dir, items, native, google)
    }
    fn folder_visit(&self, slot: u64, visit: Option<crate::shell::FolderVisit>) {
        if visit.as_ref().is_some_and(|v| remote(&v.dir).is_some()) {
            return;
        }
        self.inner.folder_visit(slot, visit);
    }
    fn folder_revisit(&self, slot: u64) {
        // Remote folders are never announced, so the pane's announcement is a local folder's.
        self.inner.folder_revisit(slot);
    }
}

/// The phones connected now, as last read ([`refresh_phones`]). Reading them takes WPD a moment
/// (the first time, while it starts), so the sidebar never waits for it: it takes this list and
/// is reloaded once a new one is in.
static PHONES: parking_lot::Mutex<Vec<iris_remote::mtp::Device>> =
    parking_lot::Mutex::new(Vec::new());

/// The phones in [`PHONES`] as places under This PC (#292).
fn phone_places() -> Vec<Place> {
    PHONES
        .lock()
        .iter()
        .map(|device| Place {
            label: device.name.clone(),
            path: PathBuf::from(format!("mtp://{}", device.key)),
            kind: crate::shell::PlaceKind::Phone,
        })
        .collect()
}

/// The last of the reads of [`PHONES`] asked for: what an older one answers is dropped.
static PHONES_ASKED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// How long after a notice of a portable device the phones are read again, one after the other: a
/// phone changes its USB mode as it is plugged in and is gone from the list in between, and the
/// last notice can come before it is back (#1713).
const PHONES_AGAIN: [Duration; 2] = [Duration::from_secs(1), Duration::from_secs(4)];

/// Reads which phones are connected at startup; see [`phones_changed`] for later.
pub(crate) fn refresh_phones(remotes: Arc<Remotes>, cx: &mut gpui::App) {
    read_phones(remotes, &[], cx);
}

/// Windows says a portable device came or went: reads the phones now and, as that can be too
/// early or fail, twice more ([`PHONES_AGAIN`]).
pub(crate) fn phones_changed(remotes: Arc<Remotes>, cx: &mut gpui::App) {
    read_phones(remotes, &PHONES_AGAIN, cx);
}

/// Reads which phones are connected (in the background), now and after each of `again`, and, when
/// that changed, has every sidebar list its places again. A later call takes over from this one.
fn read_phones(remotes: Arc<Remotes>, again: &'static [Duration], cx: &mut gpui::App) {
    let turn = PHONES_ASKED.fetch_add(1, Ordering::Relaxed) + 1;
    let superseded = move || PHONES_ASKED.load(Ordering::Relaxed) != turn;
    cx.spawn(async move |cx| {
        for wait in std::iter::once(None).chain(again.iter().copied().map(Some)) {
            if let Some(wait) = wait {
                cx.background_executor().timer(wait).await;
                if superseded() {
                    return;
                }
            }
            let remotes = Arc::clone(&remotes);
            let read = cx
                .background_executor()
                .spawn(async move { remotes.portable_devices() })
                .await;
            if superseded() {
                return;
            }
            match read {
                Ok(devices) => {
                    if keep_phones(devices) {
                        cx.update(crate::workspace::reload_places_everywhere);
                    }
                }
                Err(err) => log::info!("portable devices not listed: {err}"),
            }
        }
    })
    .detach();
}

/// Takes `devices` as the phones connected now; whether that changed them.
fn keep_phones(devices: Vec<iris_remote::mtp::Device>) -> bool {
    let mut phones = PHONES.lock();
    let changed = *phones != devices;
    if changed {
        log::info!("portable devices: {}", devices.len());
        *phones = devices;
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use iris_remote::testing_mtp::{FakeDevices, Node};

    const DAY: Duration = Duration::from_hours(24);

    #[test]
    fn regression_arke_failed_remote_publish_restores_the_previous_file() {
        use iris_remote::testing::{PASSWORD, USER, serve_sftp};
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("old.txt");
        std::fs::write(&old, b"old content").unwrap();
        let port = serve_sftp(dir.path().to_path_buf(), 9);
        let folder = remote(Path::new(&format!("sftp://{USER}@127.0.0.1:{port}/"))).unwrap();
        let remotes = test_remotes();
        let Err(RemoteError::HostKeyUnknown(key)) = remotes.list(&folder) else {
            panic!("expected the test server's unknown host key");
        };
        remotes.trust(&key).unwrap();
        remotes
            .sign_in(&folder, Some(PASSWORD.into()), false)
            .unwrap();
        let progress = OpProgress::default();
        let sink = Sink(&progress);
        let target = folder.join("old.txt");
        assert!(
            write_remote(
                &remotes,
                &folder,
                &target,
                None,
                &sink,
                |_| {
                    assert_eq!(std::fs::read(&old).unwrap(), b"old content");
                    Err(RemoteError::Cancelled)
                },
                || Ok(true)
            )
            .is_err()
        );
        // Simulate losing the staged file between transfer and commit.
        assert!(
            write_remote(
                &remotes,
                &folder,
                &target,
                None,
                &sink,
                |_| Ok(()),
                || Ok(true)
            )
            .is_err()
        );
        assert_eq!(std::fs::read(&old).unwrap(), b"old content");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn regression_arke_remote_names_that_fold_to_one_local_name_keep_both_files() {
        let devices = Arc::new(FakeDevices::default());
        devices.plug(
            "phone",
            "Phone",
            Node::folder([(
                "photos",
                Node::folder([
                    ("A.txt", Node::file(b"uppercase")),
                    ("a.txt", Node::file(b"lowercase")),
                ]),
            )]),
        );
        let cache = tempfile::tempdir().unwrap();
        let remotes = test_remotes_with(devices, cache.path().to_path_buf());
        let progress = OpProgress::default();
        let source = remote(Path::new("mtp://phone/photos")).unwrap();
        let target = cache.path().join("downloaded");
        download_tree(
            &remotes,
            &source,
            &remotes.stat(&source).unwrap(),
            &target,
            &Sink(&progress),
            &mut None,
        )
        .unwrap();
        let mut files: Vec<_> = std::fs::read_dir(target)
            .unwrap()
            .map(|entry| std::fs::read(entry.unwrap().path()).unwrap())
            .collect();
        files.sort();
        assert_eq!(files, [b"lowercase".to_vec(), b"uppercase".to_vec()]);
    }

    /// A phone with two photos in `DCIM`, and the guard of the hub's download cache.
    fn phone() -> (Arc<FakeDevices>, Arc<Remotes>, tempfile::TempDir) {
        let devices = Arc::new(FakeDevices::default());
        devices.plug(
            "phone",
            "Phone",
            Node::folder([(
                "Internal",
                Node::folder([(
                    "DCIM",
                    Node::folder([
                        ("a.jpg", Node::file(b"jpeg bytes")),
                        ("b.jpg", Node::file(b"more jpeg bytes")),
                    ]),
                )]),
            )]),
        );
        let cache = tempfile::Builder::new()
            .prefix("arke-stage-test-")
            .tempdir()
            .unwrap();
        let remotes = test_remotes_with(
            Arc::clone(&devices) as Arc<dyn iris_remote::mtp::Portable>,
            cache.path().to_path_buf(),
        );
        (devices, remotes, cache)
    }

    fn entries(dir: &Path) -> usize {
        std::fs::read_dir(dir).map_or(0, Iterator::count)
    }

    /// A staging that fails partway, or goes over the limit, deletes its folder again (#529).
    #[test]
    fn a_staging_that_fails_leaves_no_folder_behind() {
        let (_devices, remotes, _cache) = phone();
        let staged = remotes.cache_dir().join("staged");
        let dcim = PathBuf::from("mtp://phone/Internal/DCIM");
        let photo = dcim.join("a.jpg");
        // The first item is downloaded, then the second isn't there.
        let failed = stage_local_copies(&remotes, &[photo.clone(), dcim.join("gone.jpg")], 1 << 20);
        assert!(matches!(failed, Err(RemoteError::NotFound)), "{failed:?}");
        assert_eq!(entries(&staged), 0, "the partial staging was removed");
        // A folder is only found too large once its files are downloaded.
        let too_large = stage_local_copies(&remotes, std::slice::from_ref(&dcim), 12);
        assert!(
            matches!(too_large, Err(RemoteError::TooLarge)),
            "{too_large:?}"
        );
        assert_eq!(
            entries(&staged),
            0,
            "the staging over the limit was removed"
        );
        // One that works keeps its copies.
        let copies = stage_local_copies(&remotes, &[photo], 1 << 20).unwrap();
        assert_eq!(std::fs::read(&copies[0]).unwrap(), b"jpeg bytes");
        assert_eq!(entries(&staged), 1);
    }

    /// Remote items are listed for other programs as each item and everything under a folder,
    /// folders first, with free Windows names and the files' sizes; only items read in full
    /// (all under them) count as moved out (#529).
    #[test]
    fn remote_items_are_listed_with_relative_names_folders_and_sizes() {
        let (_devices, remotes, _cache) = phone();
        let dcim = PathBuf::from("mtp://phone/Internal/DCIM");
        let listing = list_virtual(&remotes, &[dcim.clone(), dcim.join("a.jpg")]).unwrap();
        let listed: Vec<(&str, bool, Option<u64>)> = listing
            .items
            .iter()
            .map(|i| (i.rel.as_str(), i.is_dir(), i.size))
            .collect();
        assert_eq!(
            listed,
            [
                ("DCIM", true, None),
                (r"DCIM\a.jpg", false, Some(10)),
                (r"DCIM\b.jpg", false, Some(15)),
                ("a.jpg", false, Some(10)),
            ]
        );
        assert_eq!(
            listing.items[1].url,
            RemoteUrl::from_path(&dcim.join("a.jpg"))
        );
        assert_eq!(listing.tops.len(), 2);
        assert_eq!(listing.tops[0].range, 0..3);
        assert!(listing.tops.iter().all(|top| top.whole));

        assert!(listing.fully_read().is_empty());
        listing.mark_read(1);
        listing.mark_read(3);
        assert_eq!(
            listing.fully_read(),
            [listing.tops[1].url.clone()],
            "the folder isn't read in full yet"
        );
        listing.mark_read(2);
        assert_eq!(listing.fully_read().len(), 2);
        assert!(!listing.set_moved_out());
        assert!(listing.moved_out());
        assert_eq!(listing.take_fully_read().len(), 2);
        assert!(
            listing.take_fully_read().is_empty(),
            "each original is handed over once"
        );

        // The same name twice gets a free one, as a paste would.
        let twice = list_virtual(&remotes, &[dcim.clone(), dcim]).unwrap();
        let tops: Vec<&str> = twice
            .tops
            .iter()
            .map(|top| twice.items[top.range.start].rel.as_str())
            .collect();
        assert_eq!(tops, ["DCIM", "DCIM (2)"]);
    }

    /// Sets all of a file's times to `when`.
    fn age(path: &Path, when: SystemTime) {
        crate::platform::sys::set_file_times(path, when).unwrap();
    }

    /// At start, old staging folders and old downloads go; recent ones, a download open in a
    /// program and folders Iris doesn't make stay (#529).
    #[test]
    fn old_copies_are_pruned_and_recent_or_open_ones_kept() {
        let dir = tempfile::Builder::new()
            .prefix("arke-prune-test-")
            .tempdir()
            .unwrap();
        let root = dir.path();
        let now = SystemTime::now();
        let since = |t: SystemTime| t.duration_since(SystemTime::UNIX_EPOCH).unwrap();
        let old_stage = root
            .join("staged")
            .join(format!("{}-0", since(now - 2 * DAY).as_millis()));
        let new_stage = root
            .join("staged")
            .join(format!("{}-1", since(now).as_millis()));
        for stage in [&old_stage, &new_stage] {
            std::fs::create_dir_all(stage.join("DCIM")).unwrap();
            std::fs::write(stage.join("DCIM").join("a.jpg"), b"x").unwrap();
        }
        let fetched = root.join("0123456789abcdef");
        std::fs::create_dir_all(&fetched).unwrap();
        let (old, open, fresh) = (
            fetched.join("old.jpg"),
            fetched.join("open.jpg"),
            fetched.join("fresh.jpg"),
        );
        let other = root.join("not-ours");
        std::fs::create_dir_all(&other).unwrap();
        let foreign = other.join("keep.txt");
        for file in [&old, &open, &fresh, &foreign] {
            std::fs::write(file, b"x").unwrap();
        }
        for file in [&old, &open, &foreign] {
            age(file, now - 2 * DAY);
        }
        let held = std::fs::File::open(&open).unwrap();

        prune_cache(root, now);
        assert!(!old_stage.exists(), "an old staging folder goes");
        assert!(new_stage.join("DCIM").join("a.jpg").exists());
        assert!(!old.exists(), "an old download goes");
        assert!(open.exists(), "a download open in a program stays");
        assert!(fresh.exists());
        assert!(foreign.exists(), "folders Iris doesn't make are left alone");

        drop(held);
        prune_cache(root, now + 2 * DAY);
        assert!(!fetched.exists(), "an old folder left empty goes too");
        assert!(!new_stage.exists());
        assert!(foreign.exists());
    }

    #[test]
    fn staging_folders_are_dated_by_their_names() {
        let t = SystemTime::UNIX_EPOCH + Duration::from_millis(1_767_323_045_123);
        assert_eq!(staged_time("1767323045123-4"), Some(t));
        assert_eq!(staged_time("photos"), None);
        assert!(is_fetch_folder("0123456789abcdef"));
        assert!(!is_fetch_folder("staged"));
        assert!(
            !is_stale(None, SystemTime::now()),
            "an unknown time is never old"
        );
    }

    /// A connected phone shows under This PC, opening its `mtp://` location (#292).
    #[test]
    fn phones_are_places_under_this_pc() {
        *PHONES.lock() = vec![iris_remote::mtp::Device {
            key: "pixel-7-3fa2c1".into(),
            name: "Pixel 7".into(),
        }];
        let places = phone_places();
        assert_eq!(places.len(), 1);
        assert_eq!(places[0].label, "Pixel 7");
        assert_eq!(places[0].path, PathBuf::from("mtp://pixel-7-3fa2c1"));
        assert_eq!(places[0].kind, crate::shell::PlaceKind::Phone);
        assert!(iris_core::remote::is_remote(&places[0].path));
        PHONES.lock().clear();
        assert!(phone_places().is_empty());
    }

    /// Windows' last notice about a phone can come before the phone is in its list: it is read
    /// again a little later, and gone again when it is pulled out (#1713).
    #[gpui::test]
    fn a_phone_listed_only_after_the_notice_is_found(cx: &mut gpui::TestAppContext) {
        let (devices, remotes, _cache) = phone();
        devices.unplug("phone");
        cx.update(|cx| phones_changed(Arc::clone(&remotes), cx));
        cx.run_until_parked();
        assert!(phone_places().is_empty(), "not listed yet");

        devices.plug("phone", "Phone", Node::folder([]));
        cx.executor().advance_clock(PHONES_AGAIN[0]);
        cx.run_until_parked();
        assert_eq!(phone_places().len(), 1, "read again after the notice");

        devices.unplug("phone");
        cx.executor().advance_clock(PHONES_AGAIN[1]);
        cx.run_until_parked();
        assert!(phone_places().is_empty());
    }

    /// Notices in quick succession are read side by side: the last one asked counts, whichever
    /// answers last (the order differs from one iteration to the next).
    #[gpui::test(iterations = 20)]
    fn an_older_read_of_the_phones_is_dropped(cx: &mut gpui::TestAppContext) {
        PHONES.lock().clear();
        let (_devices, with_phone, _cache) = phone();
        let (none, without, _other_cache) = phone();
        none.unplug("phone");
        cx.update(|cx| {
            phones_changed(without, cx);
            phones_changed(with_phone, cx);
        });
        cx.run_until_parked();
        assert_eq!(phone_places().len(), 1, "the older answer came last");
    }

    #[test]
    fn free_names_never_overwrite() {
        let taken: HashSet<String> = ["a.txt", "a (2).txt", "docs"]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        assert_eq!(free_name("a.txt", false, &taken), "a (3).txt");
        assert_eq!(free_name("A.TXT", false, &taken), "A (3).TXT");
        assert_eq!(free_name("docs", true, &taken), "docs (2)");
        assert_eq!(free_name("b.txt", false, &taken), "b.txt");
        assert_eq!(free_name(".env", false, &taken), ".env");
    }

    #[test]
    fn only_operations_on_servers_are_routed() {
        let local = PathBuf::from(r"C:\a");
        let server = PathBuf::from("sftp://u@h/home");
        assert!(!RemoteShell::touches_remote(&FileOp::Copy {
            sources: vec![local.clone()],
            dest: PathBuf::from(r"D:\"),
        }));
        assert!(RemoteShell::touches_remote(&FileOp::Copy {
            sources: vec![local.clone()],
            dest: server.clone(),
        }));
        assert!(RemoteShell::touches_remote(&FileOp::Delete {
            paths: vec![server.join("x")],
            recycle: true,
        }));
        assert!(RemoteShell::touches_remote(&FileOp::NewFolder {
            parent: server,
            name: "n".into(),
        }));
        assert!(!RemoteShell::touches_remote(&FileOp::Rename {
            path: local,
            new_name: "b".into(),
        }));
    }
}

#[cfg(test)]
mod webdav_transfers {
    use super::*;
    use iris_remote::RemoteResult;
    use iris_remote::dav::{Progress, Request, Transport};
    use std::sync::atomic::AtomicBool;
    #[derive(Default)]
    struct Dav {
        late: AtomicBool,
        deleted_late: AtomicBool,
        calls: Mutex<Vec<String>>,
        tick: AtomicU64,
        conflict: AtomicBool,
    }
    impl Transport for Dav {
        fn send(
            &self,
            req: Request<'_>,
            out: &mut dyn std::io::Write,
            _: Progress<'_>,
        ) -> RemoteResult<u16> {
            self.calls
                .lock()
                .push(format!("{} {}", req.method, req.url));
            match req.method {
                "PROPFIND" => {
                    let dir = |p: &str, prop: &str| {
                        format!(
                            "<response><href>{p}</href><propstat><prop>{prop}</prop><status>HTTP/1.1 200 OK</status></propstat></response>"
                        )
                    };
                    let file = |p: &str| {
                        dir(
                            p,
                            &format!(
                                "<getetag>&quot;v1&quot;</getetag><getcontentlength>3</getcontentlength><getlastmodified>Sun, 06 Nov 1994 08:49:{:02} GMT</getlastmodified>",
                                37 + self.tick.load(Ordering::Relaxed)
                            ),
                        )
                    };
                    let body = if req.url.ends_with("/photo.txt") {
                        file("/photo.txt")
                    } else if req.url.ends_with("/photo.jpg") {
                        file("/photo.jpg")
                    } else if req.url.ends_with("/old.txt") || req.url.ends_with("/first.txt") {
                        file("/old.txt")
                    } else {
                        let mut body = dir("/docs/", "<resourcetype><collection/></resourcetype>");
                        if req.headers.iter().any(|(k, v)| *k == "Depth" && v == "1") {
                            body.push_str(&file("/docs/first.txt"));
                            if self.late.load(Ordering::Relaxed) {
                                body.push_str(&file("/docs/late.txt"));
                            }
                        }
                        body
                    };
                    write!(out, "<multistatus xmlns='DAV:'>{body}</multistatus>")?;
                    Ok(207)
                }
                "GET" => {
                    if req.url.contains("/photo.") {
                        let until = std::time::Instant::now() + Duration::from_secs(2);
                        while self
                            .calls
                            .lock()
                            .iter()
                            .filter(|c| c.starts_with("GET "))
                            .count()
                            < 2
                            && std::time::Instant::now() < until
                        {
                            std::thread::sleep(Duration::from_millis(1));
                        }
                        out.write_all(if req.url.ends_with("jpg") {
                            b"jpg"
                        } else {
                            b"txt"
                        })?;
                        return Ok(200);
                    }
                    self.late.store(true, Ordering::Relaxed);
                    out.write_all(if self.tick.load(Ordering::Relaxed) == 0 {
                        b"one"
                    } else {
                        b"two"
                    })?;
                    Ok(200)
                }
                "DELETE" => {
                    assert!(
                        req.headers
                            .iter()
                            .any(|(k, v)| *k == "If-Match" && v == "\"v1\"")
                    );
                    if self.conflict.load(Ordering::Relaxed) {
                        return Ok(412);
                    }
                    if req.url.ends_with("/docs/") && self.late.swap(false, Ordering::Relaxed) {
                        self.deleted_late.store(true, Ordering::Relaxed);
                    }
                    Ok(204)
                }
                _ => panic!("unexpected method"),
            }
        }
    }

    #[test]
    fn parallel_cache_reads_with_the_same_stem() {
        let dir = tempfile::tempdir().unwrap();
        let dav = Arc::new(Dav::default());
        let r = hub(Arc::clone(&dav), dir.path());
        let read = |name: &str| r.read(&remote(Path::new(name)).unwrap(), 100);
        let (a, b) = std::thread::scope(|scope| {
            let first = scope.spawn(|| read("davs://example.invalid/photo.jpg"));
            let second = scope.spawn(|| read("davs://example.invalid/photo.txt"));
            (first.join().unwrap(), second.join().unwrap())
        });

        assert_eq!(a.unwrap(), b"jpg");
        assert_eq!(b.unwrap(), b"txt");
    }
    fn hub(dav: Arc<Dav>, cache: &Path) -> Arc<Remotes> {
        Remotes::new(iris_remote::RemotesConfig {
            known_hosts: None,
            cache_dir: cache.to_owned(),
            secrets: Arc::new(iris_remote::creds::NoSecrets),
            transport: dav,
            portable: Arc::new(iris_remote::mtp::NoDevices),
        })
    }

    #[test]
    fn cancelled_batch_skips_all_stats() {
        let dir = tempfile::tempdir().unwrap();
        let dav = Arc::new(Dav::default());
        let shell = RemoteShell::new(
            Arc::new(crate::tests::FakeShell::default()),
            hub(Arc::clone(&dav), dir.path()),
        );
        let op = FileOp::Copy {
            sources: (0..500)
                .map(|i| PathBuf::from(format!("davs://example.invalid/f{i}.txt")))
                .collect(),
            dest: dir.path().to_owned(),
        };
        let progress = Arc::new(OpProgress::default());
        progress.cancel.store(true, Ordering::Relaxed);
        let r = shell.file_op_tracked(&op, None, &progress).0;
        let n = dav.calls.lock().len();

        assert!(matches!(r, Ok(OpOutcome::Cancelled)));
        assert_eq!(n, 0);
    }
    #[test]
    fn moving_changing_folder() {
        let dir = tempfile::tempdir().unwrap();
        let dav = Arc::new(Dav::default());
        let shell = RemoteShell::new(
            Arc::new(crate::tests::FakeShell::default()),
            hub(Arc::clone(&dav), dir.path()),
        );
        let op = FileOp::Move {
            sources: vec![PathBuf::from("davs://example.invalid/docs")],
            dest: dir.path().to_owned(),
        };
        let r = shell
            .file_op_tracked(&op, None, &Arc::new(OpProgress::default()))
            .0;

        assert!(matches!(r, Ok(OpOutcome::Done)));
        assert_eq!(
            std::fs::read(dir.path().join("docs/first.txt")).unwrap(),
            b"one"
        );
        assert!(dav.late.load(Ordering::Relaxed));
        assert!(
            dav.calls
                .lock()
                .iter()
                .any(|c| c.starts_with("DELETE ") && c.ends_with("first.txt"))
        );
        assert!(!dav.deleted_late.load(Ordering::Relaxed));
    }
    #[test]
    fn move_keeps_the_published_copy_when_the_source_version_changes() {
        let dir = tempfile::tempdir().unwrap();
        let dav = Arc::new(Dav::default());
        dav.conflict.store(true, Ordering::Relaxed);
        let shell = RemoteShell::new(
            Arc::new(crate::tests::FakeShell::default()),
            hub(Arc::clone(&dav), dir.path()),
        );
        let op = FileOp::Move {
            sources: vec![PathBuf::from("davs://example.invalid/old.txt")],
            dest: dir.path().to_owned(),
        };
        assert!(
            shell
                .file_op_tracked(&op, None, &Arc::new(OpProgress::default()))
                .0
                .is_err()
        );
        assert_eq!(std::fs::read(dir.path().join("old.txt")).unwrap(), b"one");
        assert_eq!(
            dav.calls
                .lock()
                .iter()
                .filter(|c| c.starts_with("DELETE "))
                .count(),
            1
        );
    }

    #[test]
    fn downloads_must_match_the_listed_length() {
        let dir = tempfile::tempdir().unwrap();
        let r = hub(Arc::new(Dav::default()), dir.path());
        let url = remote(Path::new("davs://example.invalid/old.txt")).unwrap();
        for len in [2, 4] {
            let entry = Entry::new("old.txt", EntryKind::File, len, None, 0);
            let mut out = Vec::new();
            assert!(
                r.download_entry(&url, &entry, &mut out, &NoProgress)
                    .is_err()
            );
            assert!(out.len() as u64 <= len);
        }
    }

    #[test]
    fn cache_with_one_second_edit() {
        let dir = tempfile::tempdir().unwrap();
        let dav = Arc::new(Dav::default());
        let r = hub(Arc::clone(&dav), dir.path());
        let u = remote(Path::new("davs://example.invalid/old.txt")).unwrap();
        assert_eq!(&r.read(&u, 10).unwrap(), b"one");
        dav.tick.store(1, Ordering::Relaxed);
        let got = r.read(&u, 10).unwrap();

        assert_eq!(&got, b"two");
    }
}
