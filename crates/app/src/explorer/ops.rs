//! File operations: copy, cut, paste, delete, rename, new folder.
//!
//! The UI thread only decides what to do and handles the result. The work itself
//! (IFileOperation, system clipboard) always runs on a background thread through `Shell`.
//! The list updates through the directory watcher, and selection is tracked by name, so new
//! items get selected as they appear.

use rust_i18n::t;
use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use gpui::{
    App, AppContext, Context, Entity, Focusable, Global, KeyBinding, ScrollStrategy, Subscription,
    Window, actions,
};
use iris_core::Selection;
use iris_core::new_name::Reservation;
use iris_core::path::NameError;

use super::extract_undo::Made;
use super::{AppEvent, Explorer, spawn_thread};
use crate::platform::types::RemovalSnapshot;
#[cfg(feature = "plugins")]
use crate::plugins::file_operations::Completion;
use crate::shell::WindowRef;
use crate::shell::{
    BinAnswer, ClipboardFiles, FileOp, ItemFailure, Landing, OpOutcome, OpProgress, Placed,
    SettledOp, ShellError, Undo,
};
use crate::text_input::{InputEvent, TextInput};

#[cfg(feature = "plugins")]
fn extension_changes(path: &Path, new_name: &str) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|old| super::confirm::extension_changed(old, new_name))
}

actions!(
    explorer,
    [
        CopyFiles,
        CutFiles,
        PasteFiles,
        DeleteFiles,
        DeletePermanently,
        RenameFile,
        /// Tab in the rename box: commits and renames the next item.
        RenameNext,
        /// Shift+Tab in the rename box: commits and renames the previous item.
        RenamePrev,
        NewFolder,
        UndoFileOp,
        RedoFileOp,
    ]
);

pub(crate) fn bind_keys(cx: &mut App) {
    // Bound at the Explorer level so text inputs (filter, path bar) handle their own Ctrl+C/V and
    // Delete first; deeper contexts take precedence.
    let root = Some("Explorer");
    cx.bind_keys([
        KeyBinding::new("ctrl-c", CopyFiles, root),
        KeyBinding::new("ctrl-insert", CopyFiles, root),
        KeyBinding::new("shift-insert", PasteFiles, root),
        KeyBinding::new("ctrl-x", CutFiles, root),
        KeyBinding::new("ctrl-v", PasteFiles, root),
        KeyBinding::new("delete", DeleteFiles, root),
        KeyBinding::new("ctrl-d", DeleteFiles, root),
        KeyBinding::new("shift-delete", DeletePermanently, root),
        KeyBinding::new("f2", RenameFile, root),
        KeyBinding::new("ctrl-shift-n", NewFolder, root),
        KeyBinding::new("ctrl-z", UndoFileOp, root),
        KeyBinding::new("ctrl-y", RedoFileOp, root),
        KeyBinding::new("ctrl-shift-z", RedoFileOp, root),
        // Ctrl+Z inside a text input undoes the typing (`text_input.rs`), not a file operation; Ctrl+Y
        // redoes nothing there either.
        KeyBinding::new("ctrl-y", gpui::NoAction, Some("TextInput")),
        KeyBinding::new("ctrl-shift-z", gpui::NoAction, Some("TextInput")),
        // In the rename box they go on to the next or previous item as in File Explorer, instead of
        // the list's Tab, which switches panes (#310).
        KeyBinding::new("tab", RenameNext, Some("RenameBox")),
        KeyBinding::new("shift-tab", RenamePrev, Some("RenameBox")),
    ]);
}

/// Undo history for file operations, global across windows and tabs like Explorer. Holds up to
/// `UNDO_MAX`.
#[derive(Default)]
pub(crate) struct UndoHistory {
    entries: Vec<UndoEntry>,
    /// Id for the next entry; ids are never reused, so a stale "Undo" button can't undo
    /// something else.
    next_id: u64,
}

pub(crate) struct UndoEntry {
    /// Lets an "Undo" button (notice, progress center) undo exactly this operation, even after
    /// newer ones were recorded.
    pub(crate) id: u64,
    /// Original operation (locale key, `op.*`).
    pub(crate) verb: &'static str,
    pub(crate) undo: Undo,
    /// What redoes it once undone (see [`crate::shell::redo_of`]); `None` if it can't be redone.
    redo: Option<FileOp>,
    /// An extraction: undone only while what it made is as it left it.
    made: Option<Arc<Made>>,
    created: Option<Arc<RemovalSnapshot>>,
    /// It can't be undone. It stays in the history so that Ctrl+Z says so, instead of undoing
    /// the operation before it.
    blocked: bool,
}

impl UndoEntry {
    const fn blocked(id: u64, verb: &'static str) -> Self {
        Self {
            id,
            verb,
            undo: Undo::Remove(Vec::new()),
            redo: None,
            made: None,
            created: None,
            blocked: true,
        }
    }
}

const UNDO_MAX: usize = 30;

impl Global for UndoHistory {}

impl UndoHistory {
    /// Records an operation for Ctrl+Z and returns its id. A new operation (`fresh`, anything but
    /// a redo) clears what Ctrl+Y could redo, like every editor.
    pub(crate) fn push(
        cx: &mut App,
        verb: &'static str,
        undo: Undo,
        redo: Option<FileOp>,
        fresh: bool,
        created: Option<Arc<RemovalSnapshot>>,
    ) -> u64 {
        if fresh {
            RedoStack::clear(cx);
        }
        Self::add(
            cx,
            UndoEntry {
                id: 0,
                verb,
                undo,
                redo,
                made: None,
                created,
                blocked: false,
            },
        )
    }

    /// [`Self::push`] for an operation undone only while what it `made` is as it left it.
    pub(super) fn push_checked(
        cx: &mut App,
        verb: &'static str,
        undo: Undo,
        made: Arc<Made>,
    ) -> u64 {
        let id = Self::push(cx, verb, undo, None, true, None);
        if let Some(entry) = cx.global_mut::<Self>().entries.last_mut() {
            entry.made = Some(made);
        }
        id
    }

    /// Records an operation that can't be undone: until a newer one is recorded, Ctrl+Z says so
    /// and undoes nothing older.
    pub(super) fn push_blocked(cx: &mut App, verb: &'static str) {
        RedoStack::clear(cx);
        Self::add(cx, UndoEntry::blocked(0, verb));
    }

    /// The operation `id`, taken to be undone, turned out not to be: it is back in its place, as
    /// one that can't be.
    fn block(cx: &mut App, id: u64, verb: &'static str) {
        let entries = &mut cx.default_global::<Self>().entries;
        let at = entries.partition_point(|e| e.id < id);
        entries.insert(at, UndoEntry::blocked(id, verb));
    }

    /// Adds `entry` as the newest, with an id of its own.
    fn add(cx: &mut App, mut entry: UndoEntry) -> u64 {
        let history = cx.default_global::<Self>();
        history.next_id += 1;
        let id = history.next_id;
        entry.id = id;
        history.entries.push(entry);
        if history.entries.len() > UNDO_MAX {
            history.entries.remove(0);
        }
        id
    }

    /// Whether this operation can still be undone (not undone yet, not dropped as too old).
    pub(crate) fn has(cx: &App, id: u64) -> bool {
        cx.try_global::<Self>()
            .is_some_and(|h| h.entries.iter().any(|e| e.id == id && !e.blocked))
    }

    /// Whether this operation is there only to say that it can't be undone.
    fn blocked_verb(cx: &App, id: u64) -> Option<&'static str> {
        cx.try_global::<Self>()?
            .entries
            .iter()
            .find(|e| e.id == id && e.blocked)
            .map(|e| e.verb)
    }

    /// Removes and returns this operation's entry, wherever it is in the history.
    fn take(cx: &mut App, id: u64) -> Option<UndoEntry> {
        let history = cx.try_global::<Self>()?;
        let ix = history.entries.iter().position(|e| e.id == id)?;
        Some(cx.global_mut::<Self>().entries.remove(ix))
    }

    /// The operation the next Ctrl+Z would undo, for the menu.
    pub(crate) fn last(cx: &App) -> Option<&UndoEntry> {
        cx.try_global::<Self>()?.entries.last()
    }
}

/// Undone operations that Ctrl+Y (or Ctrl+Shift+Z) can redo, newest last. Global like
/// [`UndoHistory`]; cleared when a new operation is recorded.
#[derive(Default)]
pub(crate) struct RedoStack {
    entries: Vec<RedoEntry>,
    /// Ids are never reused, so a stale "Redo" button can't redo something else.
    next_id: u64,
}

pub(crate) struct RedoEntry {
    pub(crate) id: u64,
    /// Original operation (locale key, `op.*`).
    pub(crate) verb: &'static str,
    op: FileOp,
}

impl Global for RedoStack {}

impl RedoStack {
    fn push(cx: &mut App, verb: &'static str, op: FileOp) -> u64 {
        let stack = cx.default_global::<Self>();
        stack.next_id += 1;
        let id = stack.next_id;
        stack.entries.push(RedoEntry { id, verb, op });
        if stack.entries.len() > UNDO_MAX {
            stack.entries.remove(0);
        }
        id
    }

    fn clear(cx: &mut App) {
        if cx
            .try_global::<Self>()
            .is_some_and(|s| !s.entries.is_empty())
        {
            cx.global_mut::<Self>().entries.clear();
        }
    }

    /// Whether this undone operation can still be redone.
    pub(crate) fn has(cx: &App, id: u64) -> bool {
        cx.try_global::<Self>()
            .is_some_and(|s| s.entries.iter().any(|e| e.id == id))
    }

    fn take(cx: &mut App, id: u64) -> Option<RedoEntry> {
        let stack = cx.try_global::<Self>()?;
        let ix = stack.entries.iter().position(|e| e.id == id)?;
        Some(cx.global_mut::<Self>().entries.remove(ix))
    }

    /// The operation the next Ctrl+Y would redo, for the menu.
    pub(crate) fn last(cx: &App) -> Option<&RedoEntry> {
        cx.try_global::<Self>()?.entries.last()
    }
}

/// Cut items, shared by all tabs. Invalid once the clipboard sequence number changes (something
/// else was copied, or it was pasted).
pub(crate) struct CutMarks {
    seq: u32,
    parent: PathBuf,
    names: HashSet<Arc<str>>,
}

impl Global for CutMarks {}

/// A rename sent to the copy engine and not finished yet. The list still shows the old name
/// until the watcher reports the new one, so an item opened in that moment (Enter or a double
/// click right after naming a new folder) would open a path that is about to be gone: it opens
/// under its new name once the rename is done instead.
pub(crate) struct RenameInFlight {
    /// The item, by the name it had.
    pub(crate) from: PathBuf,
    /// Where it goes.
    pub(crate) to: PathBuf,
    /// Opened meanwhile: whether it is a folder (entered) or not (opened).
    pub(crate) open: Option<bool>,
}

/// Item being renamed in place in the list.
pub(crate) struct Renaming {
    /// The actual hit at edit start. A new snapshot can move the row.
    pub(super) search_path: Option<PathBuf>,
    is_file: bool,
    pub(crate) name: Arc<str>,
    pub(crate) input: Entity<TextInput>,
    /// Multi-item rename: all selected items in display order, including the one being edited.
    /// Empty for a single item.
    pub(crate) batch: Vec<Arc<str>>,
    /// Why the typed name can't be used, shown right under the box like Explorer's balloon.
    /// Set while typing for problems more typing can't fix, and by Enter for everything else.
    pub(crate) problem: Option<NameError>,
    /// A file just made by "New file…": the whole name is typed over, so a new extension is what
    /// the user asked for and isn't confirmed.
    pub(crate) fresh: bool,
    _subscriptions: [Subscription; 2],
}

/// Problem to show while a name is being typed. Only what further typing can't fix: a name
/// that ends in a period or space is normal halfway through "report.txt", so those wait for
/// Enter (see [`commit_problem`]).
pub(crate) fn typing_problem(text: &str) -> Option<NameError> {
    match iris_core::path::validate_file_name(text.trim()) {
        Err(problem @ (NameError::BadChars | NameError::TooLong)) => Some(problem),
        _ => None,
    }
}

/// Problem that blocks Enter. Leading and trailing spaces are dropped on commit, and an empty
/// name just cancels, so neither counts.
pub(crate) fn commit_problem(text: &str) -> Option<NameError> {
    let name = text.trim();
    if name.is_empty() {
        return None;
    }
    iris_core::path::validate_file_name(name).err()
}

impl OpFollowUp {
    pub(super) fn for_rename_many(dest: PathBuf, select: Vec<Arc<str>>) -> Self {
        Self {
            dest: Some(dest),
            select,
            ..Self::default()
        }
    }
}

#[derive(Default, PartialEq, Eq)]
enum ShellDelete {
    #[default]
    NotSent,
    Sent,
}

/// What to do after an operation finishes.
#[derive(Default)]
pub(crate) struct OpFollowUp {
    /// Shell extensions may finish only part of a selection or send no change notice.
    shell_delete: ShellDelete,
    /// Items of a recycle that don't fit the Recycle Bin, which the user agreed to delete
    /// permanently (#1132): next, by an operation of its own.
    purge: Vec<PathBuf>,
    // Keep cancellation observable while the completion event waits on the UI thread.
    purge_progress: Option<Arc<OpProgress>>,
    /// Held through publication so another pane cannot pick this name meanwhile.
    reservation: Option<Reservation>,
    create_focus: Option<Arc<()>>,
    created: Option<Arc<RemovalSnapshot>>,
    /// This undoes a rename: what it renames back ([`renames_undone`]).
    renamed_back: Vec<(PathBuf, PathBuf)>,
    /// This undoes the operation with this id in [`UndoHistory`], and its verb.
    undoing: Option<(u64, &'static str)>,
    /// This is an undo: the folders items come back to or leave by it, which the sidebar's tree
    /// may list where no pane shows them.
    undone_in: Vec<PathBuf>,

    /// Only apply the actions below if the current folder is still this one.
    dest: Option<PathBuf>,
    /// Names to select (pasted items, the new name after rename).
    select: Vec<Arc<str>>,
    /// Start renaming once this item appears (new folder); `true`: a file from "New file…", whose
    /// whole name is selected.
    rename: Option<(Arc<str>, bool)>,
    /// After delete: deleted names and the old cursor index. Once they leave the list, select the
    /// item at that index.
    deleted: Option<(Vec<Arc<str>>, usize)>,
    /// How to undo this operation (whatever completed, including before a cancel).
    undo: Option<Undo>,
    /// Job id in the progress center, if listed there.
    job: Option<u64>,
    /// Say what happened once it's done, with an Undo button (quiet operations otherwise only
    /// show in the progress center).
    announce: Option<Announce>,
    /// Subject known only later (paste has to read the clipboard first).
    subject: Option<(String, usize)>,
    /// The operation that ran, so its undo knows how to redo it (boxed: events stay small).
    op: Option<Box<FileOp>>,
    /// This is an undo: once it is done, this (original verb, operation) can be redone.
    redo: Option<Box<(&'static str, FileOp)>>,
    /// Original paths restored by undoing a recycle operation.
    restored: Vec<PathBuf>,
    /// This is a redo of that operation (verb): says so, and keeps the rest of the redo stack.
    redone: Option<&'static str>,
    /// Handed to the external copy program instead of running here.
    handed_off: bool,
    /// Folder the operation changed elsewhere (the other pane's): relisted if it is on a server,
    /// which sends no change notifications.
    touched: Option<PathBuf>,
    /// Copied or moved into this folder under these names: once done, they are selected there,
    /// in this pane or in the other one (whichever shows the folder), like a paste.
    arrive: Option<(PathBuf, Vec<Arc<str>>)>,
    /// It ran as administrator (#586): a failure offers neither Retry nor running it as
    /// administrator again.
    elevated: bool,
    /// It was to run as administrator, and the system's permission prompt was answered no: nothing
    /// ran, and the card or the dialog asks again.
    refused: bool,
    /// For a copy or move, the items that failed only because the destination can't keep some
    /// of their properties, placed to run again without them ([`lossy_rerun`]): Iris asks about
    /// them instead of reporting them.
    lossy: Option<Box<SettledOp>>,
    #[cfg(feature = "plugins")]
    plugin: Option<crate::plugins::file_operations::Completion>,
}

impl OpFollowUp {
    #[cfg(feature = "plugins")]
    pub(super) fn cancel_plugin(&self, cx: &App) {
        if let Some(plugin) = &self.plugin {
            plugin.cancelled(cx);
        }
    }

    /// Follow-up for the permanent half of a delete split by [`Explorer::ask_no_recycle_bin`]:
    /// same folder and reselect, no "moved to Recycle Bin" notice.
    pub(crate) fn purge_part(follow: &Self) -> Self {
        Self {
            dest: follow.dest.clone(),
            deleted: follow.deleted.clone(),
            ..Self::default()
        }
    }

    /// This follow-up of the recycle `op` and the part of `op` that went
    /// on after the user was asked about items that don't fit the Recycle Bin (`answered`, #1132):
    /// those are no part of what was recycled, and are deleted next if that was the answer, unless
    /// the recycle was stopped. With nothing asked, or after a no, both as they were.
    fn after_bin_ask(
        mut self,
        op: FileOp,
        answered: Option<super::bin_ask::Answered>,
        progress: &Arc<OpProgress>,
    ) -> (Self, FileOp) {
        if !matches!(op, FileOp::Delete { recycle: true, .. })
            || matches!(answered, Some((BinAnswer::Cancel, _)))
        {
            self.purge.clear();
            return (self, op);
        }
        if !self.purge.is_empty() || answered.is_some() {
            self.purge_progress = Some(Arc::clone(progress));
        }
        let (answer, over, paths) = match (answered, op) {
            (Some((answer, over)), FileOp::Delete { paths, .. }) => (answer, over, paths),
            (_, op) => return (self, op),
        };
        let staying: HashSet<&PathBuf> = over.iter().collect();
        let fitting: Vec<PathBuf> = paths
            .into_iter()
            .filter(|path| !staying.contains(path))
            .collect();
        self.announce = self
            .announce
            .filter(|_| !fitting.is_empty())
            .map(|_| Announce::Recycled(fitting.len()));
        let op = FileOp::Delete {
            paths: fitting,
            recycle: true,
        };
        self.subject = op.subject();
        if answer == BinAnswer::Fitting {
            // What stays, stays selected. Do not dispatch a pending permanent delete.
            self.deleted = None;
            self.purge.clear();
        } else {
            self.purge.extend(over);
        }
        (self, op)
    }

    /// A mixed selection can also include drives with no bin. Wait for the
    /// cancellable recycle job before starting any permanent deletion.
    pub(crate) fn recycled(self, count: usize, purge: Vec<PathBuf>) -> Self {
        Self {
            purge,
            announce: Some(Announce::Recycled(count)),
            ..self
        }
    }

    fn take_purge(
        &mut self,
        result: &Result<OpOutcome, ShellError>,
    ) -> Option<(Vec<PathBuf>, Self)> {
        let progress = self.purge_progress.take()?;
        if self.purge.is_empty()
            || progress.cancel.load(Ordering::Acquire)
            || progress.refused.load(Ordering::Acquire)
            || !matches!(result, Ok(OpOutcome::Done) | Err(ShellError::Items { .. }))
        {
            return None;
        }
        Some((std::mem::take(&mut self.purge), Self::purge_part(self)))
    }

    /// Follow-up after creating a file from Windows' `ShellNew` menu: refresh `dest`, select and
    /// rename the new file, and register Ctrl+Z undo.
    pub(crate) fn for_shell_new(dest: PathBuf, file: crate::platform::types::CreatedFile) -> Self {
        let created = file.path;
        let name = created
            .file_name()
            .map(|n| Arc::<str>::from(n.to_string_lossy().as_ref()));
        let mut follow = Self {
            dest: Some(dest),
            created: file
                .stamp
                .map(|stamp| crate::platform::sys::single_removal(&created, stamp)),
            undo: Some(Undo::Remove(vec![created])),
            ..Self::default()
        };
        if let Some(name) = name {
            follow.select = vec![Arc::clone(&name)];
            follow.rename = Some((name, false));
        }
        follow
    }
}

/// What "New folder" and "New file" make.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NewItem {
    Folder,
    /// "New text document": `New Text Document.txt`, renamed with the stem selected.
    TextFile,
    /// "New file…" on a folder: the same file, renamed with the whole name selected so any name
    /// and extension can be typed.
    File,
}

/// "New folder…" / "New file…" on a folder item, waiting for that folder to be listed.
pub(crate) struct PendingCreate {
    kind: NewItem,
    /// The folder to create in.
    dir: PathBuf,
    /// Its row in the Details tree, when it was expanded in place; `None` when it was opened.
    row: Option<Arc<str>>,
}

/// This tab's file operations running now, and the progress of the latest one. The progress
/// goes when the last one finishes.
#[derive(Default)]
pub(crate) struct Running {
    count: usize,
    /// Progress of the running file operation (drawn by Iris) and which operation it is.
    progress: Option<(Arc<OpProgress>, &'static str)>,
    listed: Vec<(u64, Arc<OpProgress>, &'static str)>,
    submitted: usize,
}

type ToastProgress<'a> = (&'a Arc<OpProgress>, &'static str, Option<(usize, usize)>);

impl Running {
    /// How many are running.
    pub(crate) const fn count(&self) -> usize {
        self.count
    }

    /// One more started.
    const fn start(&mut self) {
        self.count += 1;
    }

    fn track(&mut self, id: Option<u64>, progress: &Arc<OpProgress>, verb: &'static str) {
        if let Some(id) = id {
            self.listed.push((id, Arc::clone(progress), verb));
            self.submitted += 1;
        } else {
            self.progress = Some((Arc::clone(progress), verb));
        }
    }

    /// Prefer work that has already left the queue, in submission order.
    pub(crate) fn toast_progress(&self) -> Option<ToastProgress<'_>> {
        if let Some((_, progress, verb)) = self
            .listed
            .iter()
            .find(|(_, progress, _)| !progress.queued.load(Ordering::Relaxed))
            .or_else(|| self.listed.first())
        {
            let done = self.submitted - self.listed.len();
            return Some((
                progress,
                *verb,
                (self.submitted > 1).then_some((done + 1, self.submitted)),
            ));
        }
        self.progress
            .as_ref()
            .map(|(progress, verb)| (progress, *verb, None))
    }

    fn finish(&mut self, job: Option<u64>) {
        self.count = self.count.saturating_sub(1);
        if let Some(id) = job {
            self.listed.retain(|(current, _, _)| *current != id);
            if self.listed.is_empty() {
                self.submitted = 0;
            }
        } else {
            self.progress = None;
        }
    }
}

/// What file operations wait to see in the listing: an item to rename once it shows up (a new
/// folder or file, a finished archive), a "New folder…" on a folder item waiting for that
/// folder's listing, and deleted items to be gone before the one at their place is selected.
/// Only this module reads it; going to another folder forgets it all, and Compress names its
/// archive.
pub(super) struct Awaited {
    /// After creating an item, start renaming it once it shows up in the list (`true`: whole name
    /// selected, see [`NewItem::File`]).
    rename_when_appears: Option<(Arc<str>, bool)>,
    latest_create: Option<Arc<()>>,
    /// A finished compression's archive: renamed once it is listed, unless the user is typing
    /// somewhere else by then (#409).
    rename_after_compress: Option<Arc<str>>,
    /// "New folder…" / "New file…" on a folder item, waiting for that folder's listing.
    create: Option<PendingCreate>,
    /// After delete, wait for the items to disappear, then select the item at the old position.
    reselect: Option<(Vec<Arc<str>>, usize)>,
}

impl Awaited {
    pub(super) const fn new() -> Self {
        Self {
            rename_when_appears: None,
            latest_create: None,
            rename_after_compress: None,
            create: None,
            reselect: None,
        }
    }

    fn request_create_focus(&mut self) -> Arc<()> {
        self.rename_when_appears = None;
        let request = Arc::new(());
        self.latest_create = Some(Arc::clone(&request));
        request
    }

    /// Forgets everything: the listing it waited for belongs to a folder no longer shown.
    pub(super) fn forget(&mut self) {
        *self = Self::new();
    }

    /// Renames the archive `name` once it is listed, unless the user is typing elsewhere by then.
    pub(super) fn rename_archive(&mut self, name: Arc<str>) {
        self.rename_after_compress = Some(name);
    }
}

/// Immediate feedback for a recycle or a confirmed store with no safe rename target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Announce {
    /// Moved to the Recycle Bin, with the item count.
    Recycled(usize),
    FtpStored,
}

impl Announce {
    pub(crate) fn text(self) -> String {
        match self {
            Self::FtpStored => t!("ops.ftp_stored").into_owned(),
            Self::Recycled(count) => tn!("notice.recycled", count).into_owned(),
        }
    }
}

/// What a job's background thread needs, read on the UI thread when the job starts.
#[derive(Clone)]
pub(crate) struct JobEnv {
    volumes: crate::global_search::VolumeGuard,
    shell: Arc<dyn crate::shell::Shell>,
    /// Reads the destination of a copy or move for the names taken there.
    fs: Arc<dyn iris_core::Fs>,
    /// Where a copy or move asks the user about those names (`AppEvent::ConflictAsk`).
    asks: flume::Sender<AppEvent>,
    owner: Option<WindowRef>,
    /// Jobs on the same drive run one after another (setting).
    serialize: bool,
    /// Read copies back and compare them with their sources (setting).
    verify: bool,
    /// The external copy program, when copies and moves go to it (setting).
    external_copy: Option<crate::external::Command>,
}

/// Whether `op` would add, rename, move or delete a share itself (`\\server\share`) or put
/// something straight into a server (`\\server`). A server's shares are only listed: deleting a
/// share root would delete everything in it. Copying a share somewhere else is fine.
pub(crate) fn changes_share_list(op: &FileOp) -> bool {
    use iris_core::net::{bare_server, is_share_root};
    let into_server = |dest: &Path| bare_server(dest).is_some();
    let any_share = |paths: &[PathBuf]| paths.iter().any(|p| is_share_root(p));
    match op {
        FileOp::Copy { dest, .. } => into_server(dest),
        FileOp::Move { sources, dest, .. } => into_server(dest) || any_share(sources),
        FileOp::Delete { paths, .. } => any_share(paths),
        FileOp::Rename { path, .. } => is_share_root(path),
        FileOp::RenameMany { items } => items.iter().any(|(p, _)| is_share_root(p)),
        FileOp::NewFolder { parent, .. } | FileOp::NewFile { parent, .. } => into_server(parent),
    }
}

/// The folders `op` would copy or move into themselves, or into a folder inside them, as
/// failures. With any, none of it is done: the same is no drop target at all (`dnd.rs`), and the
/// copy engine would only find out after the items before it are done.
fn into_itself(op: &FileOp) -> Vec<ItemFailure> {
    let (FileOp::Copy { sources, dest } | FileOp::Move { sources, dest }) = op else {
        return Vec::new();
    };
    sources
        .iter()
        .filter(|source| iris_core::path::is_within(dest, source))
        .map(|source| {
            ItemFailure::new(
                source.clone(),
                iris_core::failure::FailReason::Other,
                t!("fail.into_itself").into_owned(),
            )
        })
        .collect()
}

/// How a job ended: result, how to undo what completed, whether the external copy program took
/// it over, for a copy or move the names its items landed under in the destination (Keep both
/// gives some new ones) when known, and the items that failed only because the destination can't
/// keep some of their properties, placed to run again without them ([`lossy_rerun`]).
pub(crate) type JobOutcome = (
    Result<OpOutcome, ShellError>,
    Option<Undo>,
    bool,
    Option<Vec<Arc<str>>>,
    Option<Box<SettledOp>>,
);

/// The names the top-level items of a settled copy or move land under in its destination: their
/// own, a Keep both name, or for a folder that merged, the folder's. Duplicate names come from
/// the engine's actual destination paths.
fn landed(settled: &SettledOp, progress: &OpProgress, undo: Option<&Undo>) -> Vec<Arc<str>> {
    use iris_core::path::key as path_key;
    use iris_platform::types::FileItemOutcome;
    let (FileOp::Copy { sources, dest } | FileOp::Move { sources, dest }) = &settled.op else {
        return Vec::new();
    };
    let home = path_key(dest);
    let tops: std::collections::HashMap<String, &Landing> = settled
        .items
        .iter()
        .filter(|item| path_key(&item.folder) == home)
        .map(|item| (path_key(&item.source), &item.landing))
        .collect();
    let mut duplicates = std::collections::HashMap::new();
    if settled.has_duplicates() {
        if let Some(Undo::Remove(created)) = undo {
            duplicates.extend(
                settled_copies(settled, created)
                    .into_iter()
                    .filter_map(|(source, path)| Some((path_key(&source), path?))),
            );
        }
        if let Some(results) = progress
            .item_results
            .get()
            .or_else(|| progress.duplicate_results.get())
        {
            for item in results.lock().iter() {
                if let FileItemOutcome::Done(Some(path)) = &item.outcome
                    && path.parent().is_some_and(|parent| path_key(parent) == home)
                {
                    duplicates.insert(path_key(&item.source), path.clone());
                }
            }
        }
    }
    sources
        .iter()
        .filter_map(|source| match tops.get(&path_key(source)) {
            Some(Landing::Renamed(name)) => Some(Arc::from(name.as_str())),
            Some(Landing::Duplicate) => duplicates
                .get(&path_key(source))
                .and_then(|path| path.file_name())
                .map(|name| Arc::from(name.to_string_lossy().as_ref())),
            _ => source
                .file_name()
                .map(|n| Arc::from(n.to_string_lossy().as_ref())),
        })
        .collect()
}

/// Which copy belongs to which source in a settled copy: each item's own target, and for the
/// copies beside themselves, which the system named, the copies it reported making that are
/// nobody else's ([`pair_copies`]).
fn settled_copies(settled: &SettledOp, created: &[PathBuf]) -> Vec<(PathBuf, Option<PathBuf>)> {
    use iris_core::path::key as path_key;
    let FileOp::Copy { dest, .. } = &settled.op else {
        return Vec::new();
    };
    let known: HashSet<String> = settled
        .items
        .iter()
        .filter_map(|item| item.target().map(|t| path_key(&t)))
        .collect();
    let others: Vec<PathBuf> = created
        .iter()
        .filter(|c| !known.contains(&path_key(c)))
        .cloned()
        .collect();
    let beside: Vec<PathBuf> = settled
        .items
        .iter()
        .filter(|item| item.landing == Landing::Duplicate)
        .map(|item| item.source.clone())
        .collect();
    let mut named = pair_copies(&beside, dest, &others).into_iter();
    settled
        .items
        .iter()
        .map(|item| match item.target() {
            Some(target) => (item.source.clone(), Some(target)),
            None => named.next().unwrap_or_else(|| (item.source.clone(), None)),
        })
        .collect()
}

/// How a rename asked for outside a pane ended ([`JobEnv::rename`]).
pub(crate) struct RenameEnd {
    pub(crate) result: Result<OpOutcome, ShellError>,
    pub(crate) undo: Option<Undo>,
    /// The system's permission prompt was answered no: nothing ran.
    pub(crate) refused: bool,
}

impl JobEnv {
    /// For a rename asked for outside a pane, in the Properties window: one settles no names with
    /// the user, and neither waits for the drive nor goes to another program.
    pub(crate) fn outside_pane(
        services: &super::Services,
        owner: Option<WindowRef>,
        volumes: crate::global_search::VolumeGuard,
    ) -> Self {
        let (asks, _) = flume::unbounded();
        Self {
            volumes,
            shell: Arc::clone(&services.shell),
            fs: Arc::clone(&services.fs),
            asks,
            owner,
            serialize: false,
            verify: false,
            external_copy: None,
        }
    }

    /// Runs the rename `op` as the list runs its own, or as administrator (#586). Background
    /// thread.
    pub(crate) fn rename(&self, op: &FileOp, as_admin: bool) -> RenameEnd {
        let progress = Arc::new(OpProgress::default());
        let (result, undo) = if as_admin {
            (self.run_elevated(op, &[], &progress, &[]).0, None)
        } else {
            let (result, undo, ..) = self.run(op, &progress);
            (result, undo)
        };
        let refused = progress.refused.load(std::sync::atomic::Ordering::Relaxed);
        RenameEnd {
            result,
            undo,
            refused,
        }
    }

    /// Waits for this job's turn in the queue; `Err` if cancelled while waiting. Background
    /// thread.
    fn turn(
        &self,
        paths: &[PathBuf],
        progress: &OpProgress,
    ) -> Result<crate::op_queue::Turn<'static>, OpOutcome> {
        let keys = crate::op_queue::drive_keys(&*self.shell, paths.iter().map(PathBuf::as_path));
        crate::op_queue::enter(keys, self.serialize, progress).ok_or(OpOutcome::Cancelled)
    }

    /// Runs an operation: hands copies and moves to the external copy program when set, otherwise
    /// waits for its turn on the drive (listed jobs only), runs it, and verifies copies when set.
    /// Background thread.
    fn run(&self, op: &FileOp, progress: &Arc<OpProgress>) -> JobOutcome {
        self.run_using(op, progress, |settled| {
            self.shell.file_op_settled(settled, self.owner, progress)
        })
    }

    /// Retry only a single, confirmed name collision with no completed work.
    fn run_reserved(
        &self,
        op: &mut FileOp,
        progress: &Arc<OpProgress>,
        reservation: Option<&mut Reservation>,
    ) -> JobOutcome {
        let Some(slot) = reservation else {
            return self.run(op, progress);
        };
        if !slot.prepare() {
            return (
                Err(ShellError::Io(std::io::ErrorKind::AlreadyExists.into())),
                None,
                false,
                None,
                None,
            );
        }
        if let FileOp::NewFile { name, .. } | FileOp::NewFolder { name, .. } = op {
            slot.name().clone_into(name);
        }
        // Bound round trips on stale listings or servers that report every failure as Exists.
        let mut attempts_left = 256;
        loop {
            attempts_left -= 1;
            if progress.cancel.load(Ordering::Relaxed) {
                return (Ok(OpOutcome::Cancelled), None, false, None, None);
            }
            let out = self.run(op, progress);
            if let (Ok(OpOutcome::Done), Some(Some(leaf)), FileOp::NewFile { name, .. }) =
                (&out.0, progress.remote_leaf.get(), &mut *op)
            {
                name.clone_from(leaf);
            }
            if out.1.is_some()
                || !matches!(&out.0, Err(error) if name_taken(error))
                || attempts_left == 0
                || !slot.advance()
            {
                return out;
            }
            match op {
                FileOp::NewFile { name, .. } | FileOp::NewFolder { name, .. } => {
                    slot.name().clone_into(name);
                }
                _ => return out,
            }
        }
    }

    fn run_using(
        &self,
        op: &FileOp,
        progress: &Arc<OpProgress>,
        transfer: impl FnOnce(&SettledOp) -> (Result<OpOutcome, ShellError>, Option<Undo>),
    ) -> JobOutcome {
        // A panic in the copy engine wrapper must still end the job (op center, toast, counters)
        // instead of leaving it running forever.
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.run_job(op, progress, transfer)
        }))
        .unwrap_or_else(|_| (Err(job_crashed()), None, false, None, None))
    }

    /// Settles the name conflicts of a copy or move with the user before it runs (see
    /// `conflicts.rs`), as `earlier` answered them when they are the same: `Err` with how the job
    /// ends when it was cancelled or nothing is left to do. Background thread.
    fn settle(
        &self,
        op: &FileOp,
        progress: &Arc<OpProgress>,
        earlier: &[(super::conflicts::Conflict, super::conflicts::Choice)],
    ) -> Result<SettledOp, OpOutcome> {
        super::conflicts::settle_with_user(op, &*self.fs, progress, &self.asks, earlier)?
            .ok_or(OpOutcome::Done)
    }

    fn run_job(
        &self,
        op: &FileOp,
        progress: &Arc<OpProgress>,
        transfer: impl FnOnce(&SettledOp) -> (Result<OpOutcome, ShellError>, Option<Undo>),
    ) -> JobOutcome {
        let _work = crate::uninstall::busy::Work::Files.hold();
        let staged = match op {
            FileOp::Copy { sources, .. } | FileOp::Move { sources, .. } => {
                let root = crate::paths::scratch_dir().join("archive-open");
                sources.iter().any(|p| p.starts_with(&root))
            }
            _ => false,
        };
        let _reader = if staged {
            crate::uninstall::busy::track_archive_work(progress);
            match crate::extensions::Component::ArchiveTools.published_reader() {
                Ok(guard) => guard,
                Err(e) => return (Err(e.into()), None, false, None, None),
            }
        } else {
            None
        };
        let _transfer = staged.then(|| crate::uninstall::busy::Work::Transfer.hold());
        note_transfer(op, progress);
        if changes_share_list(op) {
            let refused = std::io::Error::other(t!("error.share_list").into_owned());
            return (Err(refused.into()), None, false, None, None);
        }
        let failed = into_itself(op);
        if !failed.is_empty() {
            return (Err(ShellError::Items { failed }), None, false, None, None);
        }
        // Servers (SFTP, WebDAV) are Iris's own: the external copy program and verify-after-copy
        // only see local and network-share paths.
        let paths = op_paths(op);
        if let Err(error) = self.volumes.check(&paths) {
            return (Err(error.into()), None, false, None, None);
        }
        let remote = paths.iter().any(|p| iris_core::remote::is_remote(p));
        drop(paths);
        if !staged
            && let Some(program) = &self.external_copy
            && progress.item_results.get().is_none()
            && !remote
            && program.takes(op)
        {
            match program.hand_off(&*self.shell, op) {
                Ok(()) => return (Ok(OpOutcome::Done), None, true, None, None),
                Err(err) => log::warn!(
                    "the external copy program ({}) did not start, copying in Iris: {err}",
                    program.program.display()
                ),
            }
        }
        let turn = if op.listed() || progress.item_results.get().is_some() {
            match self.turn(&op_paths(op), progress) {
                Ok(turn) => Some(turn),
                Err(outcome) => return (Ok(outcome), None, false, None, None),
            }
        } else {
            None
        };
        if !matches!(op, FileOp::Copy { .. } | FileOp::Move { .. }) {
            let (result, undo) = self.run_in_place(op, progress);
            return (result, undo, false, None, None);
        }
        // Once its turn has come, so what it reads is what the destination holds when it runs.
        let settled = match self.settle(op, progress, &[]) {
            Ok(settled) => settled,
            // Nothing is left to do (everything skipped): nothing landed.
            Err(OpOutcome::Done) => {
                #[cfg(feature = "plugins")]
                crate::plugins::file_operations::record_skipped(op, None, progress);
                return (Ok(OpOutcome::Done), None, false, Some(Vec::new()), None);
            }
            Err(outcome) => return (Ok(outcome), None, false, None, None),
        };
        if let Some(turn) = &turn {
            turn.makes(&settled);
        }
        #[cfg(feature = "plugins")]
        crate::plugins::file_operations::record_skipped(op, Some(&settled.op), progress);
        if let FileOp::Copy { sources, .. } | FileOp::Move { sources, .. } = &settled.op {
            progress
                .transfer_selected
                .store(sources.len() as u64, Ordering::Relaxed);
        }
        if settled.has_duplicates() {
            progress.duplicate_results.get_or_init(Default::default);
        }
        // The queue or a conflict dialog can outlive a USB connection.
        if !self.volumes.is_empty()
            && let Err(error) = self.volumes.check(&op_paths(&settled.op))
        {
            return (Err(error.into()), None, false, None, None);
        }
        if progress.cancel.load(Ordering::Acquire) {
            return (Ok(OpOutcome::Cancelled), None, false, None, None);
        }
        let (result, undo) = transfer(&settled);
        let result = self.verified(&settled, remote, result, undo.as_ref(), progress);
        // Looked into only when items failed: nothing more to do otherwise.
        let lossy = match &result {
            Err(ShellError::Items { failed }) => lossy_rerun(&settled, failed).map(Box::new),
            _ => None,
        };
        let names = landed(&settled, progress, undo.as_ref());
        (result, undo, false, Some(names), lossy)
    }

    /// Runs an operation that is neither a copy nor a move. Of a rename, the folders a running
    /// copy or move is still putting items into are left out and reported as still in use
    /// ([`crate::op_queue::is_being_filled`]). Background thread.
    fn run_in_place(
        &self,
        op: &FileOp,
        progress: &Arc<OpProgress>,
    ) -> (Result<OpOutcome, ShellError>, Option<Undo>) {
        let renamed: Vec<&PathBuf> = match op {
            FileOp::Rename { path, .. } => vec![path],
            FileOp::RenameMany { items } => items.iter().map(|(path, _)| path).collect(),
            _ => Vec::new(),
        };
        let busy: Vec<PathBuf> = renamed
            .into_iter()
            .filter(|path| crate::op_queue::is_being_filled(&*self.fs, path))
            .cloned()
            .collect();
        if busy.is_empty() {
            return self.shell.file_op_tracked(op, self.owner, progress);
        }
        log::info!("not renamed, still being copied into: {busy:?}");
        let rest: Vec<(PathBuf, String)> = match op {
            FileOp::RenameMany { items } => items
                .iter()
                .filter(|(path, _)| !busy.contains(path))
                .cloned()
                .collect(),
            _ => Vec::new(),
        };
        let (result, undo) = if rest.is_empty() {
            (Ok(OpOutcome::Done), None)
        } else {
            let rest = FileOp::RenameMany { items: rest };
            self.shell.file_op_tracked(&rest, self.owner, progress)
        };
        let mut failed: Vec<ItemFailure> = busy.into_iter().map(still_busy).collect();
        let result = match result {
            Ok(OpOutcome::Done) => Err(ShellError::Items { failed }),
            Err(ShellError::Items { failed: others }) => {
                failed.extend(others);
                Err(ShellError::Items { failed })
            }
            other => other,
        };
        (result, undo)
    }

    /// `result` of a settled copy, with the copies read back and compared with their sources
    /// when "Verify after copy" is on: what differs is the result. Background thread.
    fn verified(
        &self,
        settled: &SettledOp,
        remote: bool,
        result: Result<OpOutcome, ShellError>,
        undo: Option<&Undo>,
        progress: &Arc<OpProgress>,
    ) -> Result<OpOutcome, ShellError> {
        if self.verify
            && !remote
            && matches!(settled.op, FileOp::Copy { .. })
            && matches!(result, Ok(OpOutcome::Done))
            && let Some(Undo::Remove(created)) = undo
            && let Err(failed) = verify_copies(settled_copies(settled, created), progress)
        {
            return Err(failed);
        }
        result
    }

    /// Runs a copy or move settled before (items kept back and run again as the user agreed,
    /// [`lossy_rerun`]) after waiting for its turn on the drives it touches. Background thread.
    fn run_settled(
        &self,
        settled: &SettledOp,
        progress: &Arc<OpProgress>,
    ) -> (Result<OpOutcome, ShellError>, Option<Undo>) {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            note_transfer(&settled.op, progress);
            let paths = op_paths(&settled.op);
            let turn = match self.turn(&paths, progress) {
                Ok(turn) => turn,
                Err(outcome) => return (Ok(outcome), None),
            };
            turn.makes(settled);
            let remote = paths.iter().any(|p| iris_core::remote::is_remote(p));
            let (result, undo) = self.shell.file_op_settled(settled, self.owner, progress);
            let result = self.verified(settled, remote, result, undo.as_ref(), progress);
            (result, undo)
        }))
        .unwrap_or_else(|_| (Err(job_crashed()), None))
    }

    /// Runs an operation as administrator after waiting for its turn on the drives it touches;
    /// a copy or move settles its name conflicts with the user first, without asking again about
    /// those the user answered when it ran without permission (`earlier`). Also returns, for a
    /// copy or move, the names its items landed under. Background thread.
    fn run_elevated(
        &self,
        op: &FileOp,
        parts: &[FileOp],
        progress: &Arc<OpProgress>,
        earlier: &[(super::conflicts::Conflict, super::conflicts::Choice)],
    ) -> (Result<OpOutcome, ShellError>, Option<Vec<Arc<str>>>) {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut failed = into_itself(op);
            if matches!(op, FileOp::Rename { .. } | FileOp::RenameMany { .. }) {
                failed.extend(
                    op_paths(op)
                        .into_iter()
                        .filter(|path| crate::op_queue::is_being_filled(&*self.fs, path))
                        .map(still_busy),
                );
            }
            if !failed.is_empty() {
                return (Err(ShellError::Items { failed }), None);
            }
            let turn = match self.turn(&op_paths(op), progress) {
                Ok(turn) => turn,
                Err(outcome) => return (Ok(outcome), None),
            };
            let settled = if !parts.is_empty() {
                // Keep one permission prompt and one operation, but settle conflicts
                // at the actual parents of the failed children.
                let mut combined = SettledOp::plain(op.clone());
                for part in parts {
                    match self.settle(part, progress, earlier) {
                        Ok(one) => {
                            combined.items.extend(one.items);
                            combined.replaced.extend(one.replaced);
                            combined.emptied.extend(one.emptied);
                        }
                        Err(outcome) => return (Ok(outcome), None),
                    }
                }
                if combined.items.is_empty() {
                    return (Ok(OpOutcome::Done), None);
                }
                combined
            } else if matches!(op, FileOp::Copy { .. } | FileOp::Move { .. }) {
                match self.settle(op, progress, earlier) {
                    Ok(settled) => settled,
                    Err(outcome) => return (Ok(outcome), None),
                }
            } else {
                SettledOp::plain(op.clone())
            };
            turn.makes(&settled);
            if settled.has_duplicates() {
                progress.duplicate_results.get_or_init(Default::default);
            }
            if !self.volumes.is_empty()
                && let Err(error) = self.volumes.check(&op_paths(&settled.op))
            {
                return (Err(error.into()), None);
            }
            let result = self.shell.file_op_elevated(&settled, self.owner, progress);
            (result, Some(landed(&settled, progress, None)))
        }))
        .unwrap_or_else(|_| (Err(job_crashed()), None))
    }

    /// Runs an undo after waiting for its turn on the drives it touches. Background thread.
    fn undo(&self, entry: &UndoEntry, progress: &Arc<OpProgress>) -> Result<OpOutcome, ShellError> {
        let undo = &entry.undo;
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _turn = match self.turn(&crate::op_queue::undo_paths(undo), progress) {
                Ok(turn) => turn,
                Err(outcome) => return Ok(outcome),
            };
            // A queued undo must recheck the folder after the preceding transfers finish.
            if let Undo::Remove(paths) = undo
                && entry.made.is_none()
            {
                let proof = entry.created.as_ref().ok_or(ShellError::CreationChanged)?;
                // Validate the entire batch before handing even the first item to Windows.
                if paths.is_empty()
                    || !paths.iter().all(|path| {
                        self.shell.has_recycle_bin(path)
                            && crate::platform::sys::creation_unchanged(path, proof)
                    })
                    || progress.undo_creation.set(Arc::clone(proof)).is_err()
                {
                    return Err(ShellError::CreationChanged);
                }
            }
            if let Some(made) = entry.made.as_deref()
                && !made.untouched()
            {
                return Err(ShellError::ChangedSince { name: made.name() });
            }
            if progress.cancel.load(Ordering::Acquire) {
                return Ok(OpOutcome::Cancelled);
            }
            let outcome = self.shell.undo_tracked(undo, self.owner, progress);
            if progress.undo_changed.load(Ordering::Acquire) {
                return Err(ShellError::CreationChanged);
            }
            outcome
        }))
        .unwrap_or_else(|_| Err(job_crashed()))
    }
}

/// A missing original creation stamp is never replaced with a later
/// observation of whatever now occupies the name.
fn removal_proof(
    op: &FileOp,
    undo: Option<&Undo>,
    progress: &OpProgress,
) -> Option<Arc<RemovalSnapshot>> {
    if !matches!(op, FileOp::NewFile { .. } | FileOp::NewFolder { .. }) {
        return copied_items(undo);
    }
    let Undo::Remove(paths) = undo? else {
        return None;
    };
    let [path] = paths.as_slice() else {
        return None;
    };
    let stamp = *progress.created.get()?;
    (stamp.folder == matches!(op, FileOp::NewFolder { .. }))
        .then(|| crate::platform::sys::single_removal(path, stamp))
}

/// Capture actual destinations on the worker, including numbered duplicates,
/// partial copies, and virtual files moved out of the staging folder.
fn copied_items(undo: Option<&Undo>) -> Option<Arc<RemovalSnapshot>> {
    let Undo::Remove(paths) = undo? else {
        return None;
    };
    crate::platform::sys::capture_removals(paths)
}

/// Reserve the filename atomically, including when two windows paste at once.
fn write_pasted_content(
    dest: &Path,
    ext: &str,
    bytes: &[u8],
) -> std::io::Result<crate::platform::types::CreatedFile> {
    use std::io::{ErrorKind, Write};
    for n in 1..=10000 {
        let name = if n == 1 {
            format!("Clipboard.{ext}")
        } else {
            format!("Clipboard ({n}).{ext}")
        };
        let path = dest.join(name);
        match crate::platform::sys::write_new(&path, |file| file.write_all(bytes)) {
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            result => return result,
        }
    }
    Err(ErrorKind::AlreadyExists.into())
}

#[test]
fn pasted_content_uses_the_chosen_folder_and_preserves_existing_files() {
    let root = tempfile::tempdir().unwrap();
    let dest = root.path().join("sub");
    std::fs::create_dir(&dest).unwrap();
    let first = write_pasted_content(&dest, "txt", b"one").unwrap();
    let next = write_pasted_content(&dest, "txt", b"two").unwrap();
    assert!(first.stamp.is_some());
    assert_eq!(std::fs::read(first.path).unwrap(), b"one");
    assert_eq!(next.path, dest.join("Clipboard (2).txt"));
    assert!(!root.path().join("Clipboard.txt").exists());
}

/// Writes virtual files to a folder of Iris's own, then moves them into `dest`: what a drop and
/// a paste of virtual files (#206, #221) share. Background thread with COM.
fn stage_and_move_virtual(
    drop: crate::platform::VirtualDrop,
    dest: PathBuf,
    env: &JobEnv,
    progress: &Arc<OpProgress>,
    follow: &mut OpFollowUp,
) -> Result<OpOutcome, ShellError> {
    match super::new_drop_folder() {
        Err(e) => Err(e.into()),
        Ok(stage) => {
            let result = move_virtual_drop(drop, &stage, dest, env, progress, follow);
            // What the move left (skipped in a conflict, or cancelled) goes too, unless
            // the external copy program still has to move it.
            if !follow.handed_off {
                let _ = std::fs::remove_dir_all(&stage);
            }
            result
        }
    }
}

/// Writes a drop of virtual files into `stage`, then moves what was written into `dest`.
/// Background thread with COM.
fn move_virtual_drop(
    mut drop: crate::platform::VirtualDrop,
    stage: &Path,
    dest: PathBuf,
    env: &JobEnv,
    progress: &Arc<OpProgress>,
    follow: &mut OpFollowUp,
) -> Result<OpOutcome, ShellError> {
    use std::sync::atomic::Ordering;
    // Told once the items are where they were going, as File Explorer tells it (#1705).
    let feedback = drop.feedback();
    let extracted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        drop.extract(stage, progress)
    }))
    .map_err(|_panic| job_crashed())?;
    if extracted.cancelled {
        return Ok(OpOutcome::Cancelled);
    }
    if extracted.top.is_empty() {
        return extracted
            .failed
            .map_or(Ok(OpOutcome::Done), |e| Err(ShellError::from(e)));
    }
    follow.arrive = Some((
        dest.clone(),
        extracted
            .top
            .iter()
            .filter_map(|p| p.file_name())
            .map(|n| Arc::from(n.to_string_lossy().as_ref()))
            .collect(),
    ));
    // The move reports its own progress. The items are counted once, as the drop wrote them:
    // the move of what was written counts them again (#456).
    progress.work_done.store(0, Ordering::Relaxed);
    progress.work_total.store(0, Ordering::Relaxed);
    progress.work_in_bytes.store(false, Ordering::Relaxed);
    let written = progress.done.swap(0, Ordering::Relaxed);
    let op = FileOp::Move {
        sources: extracted.top,
        dest,
    };
    // On a thread of its own: a drop runs here with multithreaded COM (to read the other
    // program's data), but the copy engine of a move to another drive needs a single-threaded
    // one, and a thread can't change (#461).
    let ran = crate::platform::sys::run_on_file_op_thread(|| env.run(&op, progress));
    // What failed for properties the destination can't keep is reported, not run again: the
    // folder it was written to goes once this is over.
    let (result, undo, handed_off, landed, _) =
        ran.unwrap_or_else(|err| (Err(err.into()), None, false, None, None));
    if matches!(result, Ok(OpOutcome::Done)) {
        progress.done.store(written, Ordering::Relaxed);
        // A skipped conflict also returns Done, but leaves the staged
        // item in place. A handoff cannot confirm the eventual outcome.
        if extracted.failed.is_none()
            && !handed_off
            && !progress.cancel.load(Ordering::Relaxed)
            && let Some(feedback) = feedback
            && std::fs::read_dir(stage).is_ok_and(|mut entries| entries.next().is_none())
        {
            feedback.copied();
        }
    }
    if let (Some(names), Some((_, arrive))) = (landed, follow.arrive.as_mut()) {
        *arrive = names;
    }
    follow.handed_off = handed_off;
    // Undone like a copy: what arrived is removed (to the Recycle Bin), not put back in the
    // temp folder.
    follow.undo = undo.map(|undo| match undo {
        Undo::PutBack(items) => Undo::Remove(
            items
                .into_iter()
                .map(|item| PathBuf::from(item.now))
                .collect(),
        ),
        removed @ Undo::Remove(_) => removed,
    });
    follow.created = copied_items(follow.undo.as_ref());
    match (result, extracted.failed) {
        (Ok(OpOutcome::Done), Some(failed)) => Err(failed.into()),
        (result, _) => result,
    }
}

/// The failure of an item something is still at work on: it can be tried again in a moment.
pub(crate) fn still_busy(path: PathBuf) -> ItemFailure {
    ItemFailure::new(
        path,
        iris_core::failure::FailReason::Other,
        t!("fail.transfer_busy").into_owned(),
    )
}

/// The error a job reports when its thread panicked (logged by the panic hook).
pub(crate) fn job_crashed() -> ShellError {
    std::io::Error::other(t!("ops.crashed").into_owned()).into()
}

/// What to try again after `op` failed on some items: the same operation on the selected items
/// that failed (a folder when something inside it failed). `None` when retrying can't help: the
/// name or the drive is the problem, not a program or a moment.
pub(crate) fn retry_of(op: &FileOp, error: &ShellError) -> Option<FileOp> {
    use iris_core::failure::FailReason;
    let ShellError::Items { failed } = error else {
        return None;
    };
    let FileOp::Delete { paths, recycle } = op else {
        return None;
    };
    let again: Vec<PathBuf> = failed
        .iter()
        .filter(|f| {
            !matches!(
                f.reason,
                FailReason::BadName
                    | FailReason::BadNameInside
                    | FailReason::NoRecycleBin
                    | FailReason::TooBigForBin
                    | FailReason::PathTooLong
                    | FailReason::Gone
            )
        })
        .map(|f| f.path.clone())
        .collect();
    let paths = iris_core::failure::retry_targets(paths, &again);
    (!paths.is_empty()).then_some(FileOp::Delete {
        paths,
        recycle: *recycle,
    })
}

/// An item a recycle kept back because it is too big for the Recycle Bin.
fn too_big(failure: &crate::shell::ItemFailure) -> bool {
    failure.reason == iris_core::failure::FailReason::TooBigForBin
}

/// Whether `failure` is one of the items `rerun` runs again, or inside one of them.
fn reruns(rerun: &SettledOp, failure: &crate::shell::ItemFailure) -> bool {
    failure.reason == iris_core::failure::FailReason::PropertiesLost
        && rerun.items.iter().any(|item| {
            iris_core::path::is_within(&iris_core::path::unverbatim(&failure.path), &item.source)
        })
}

/// The items of the settled copy or move `settled` that failed only because the destination can't
/// keep some of their properties ([`FailReason::PropertiesLost`]: alternate data streams or
/// extended attributes on an exFAT drive, #613), placed where they were going, to run again
/// without those properties once the user agrees. The engine left them out, so nothing of them
/// is at the destination. An item the operation was handed goes as it was placed; one inside a
/// folder it copied or moved goes into that folder's copy, at the same place. A move removes the
/// source folders this leaves empty. `None` when no item failed that way or none can be placed
/// (inside a copy beside itself, which the system named).
///
/// [`FailReason::PropertiesLost`]: iris_core::failure::FailReason::PropertiesLost
pub(crate) fn lossy_rerun(
    settled: &SettledOp,
    failed: &[crate::shell::ItemFailure],
) -> Option<SettledOp> {
    use iris_core::failure::FailReason;
    use iris_core::path::{is_within, key as path_key, unverbatim};
    let (FileOp::Copy { dest, .. } | FileOp::Move { dest, .. }) = &settled.op else {
        return None;
    };
    let lost: Vec<PathBuf> = failed
        .iter()
        .filter(|f| f.reason == FailReason::PropertiesLost)
        .map(|f| unverbatim(&f.path))
        .collect();
    if lost.is_empty() {
        return None;
    }
    let is_move = settled.is_move();
    let mut items: Vec<Placed> = Vec::new();
    let mut emptied: Vec<PathBuf> = Vec::new();
    let mut placed_keys = HashSet::new();
    for path in &lost {
        let key = path_key(path);
        // Reported twice, or inside another item that runs again (which brings it along).
        if !placed_keys.insert(key.clone())
            || lost
                .iter()
                .any(|other| path_key(other) != key && is_within(path, other))
        {
            continue;
        }
        let placed = if let Some(item) = settled
            .items
            .iter()
            .find(|item| path_key(&item.source) == key)
        {
            item.clone()
        } else {
            let Some(item) = settled
                .items
                .iter()
                .find(|item| is_within(path, &item.source))
            else {
                continue;
            };
            let Some(target) = item.target() else {
                continue;
            };
            let depth = item.source.components().count();
            let rel: PathBuf = path.components().skip(depth).collect();
            let Some(folder) = target.join(rel).parent().map(Path::to_path_buf) else {
                continue;
            };
            if is_move {
                // The folders it leaves behind, up to the one the operation was handed.
                emptied.extend(
                    path.ancestors()
                        .skip(1)
                        .take_while(|dir| is_within(dir, &item.source))
                        .map(Path::to_path_buf),
                );
            }
            Placed {
                source: path.clone(),
                folder,
                landing: Landing::Free,
            }
        };
        if is_move {
            // Folders whose items were moved one by one, which still hold this one.
            emptied.extend(
                settled
                    .emptied
                    .iter()
                    .filter(|dir| is_within(path, dir))
                    .cloned(),
            );
        }
        items.push(placed);
    }
    if items.is_empty() {
        return None;
    }
    // Deepest first, each once.
    emptied.sort_by_key(|dir| std::cmp::Reverse(dir.components().count()));
    let mut seen = HashSet::new();
    emptied.retain(|dir| seen.insert(path_key(dir)));
    let sources: Vec<PathBuf> = items.iter().map(|item| item.source.clone()).collect();
    let dest = dest.clone();
    let op = if is_move {
        FileOp::Move { sources, dest }
    } else {
        FileOp::Copy { sources, dest }
    };
    Some(SettledOp {
        op,
        items,
        replaced: settled.replaced.clone(),
        emptied,
        drop_properties: true,
    })
}

/// Items of a copy or move kept back because the destination can't keep some of their
/// properties, waiting to be asked about (the dialog needs a Window; asked during render, once
/// no other dialog is open).
pub(crate) struct PropertiesAsk {
    /// What runs again without those properties if the user agrees ([`lossy_rerun`]).
    pub(crate) rerun: SettledOp,
    /// Their failures, named by a notice if the user skips them.
    pub(crate) failed: Vec<crate::shell::ItemFailure>,
    /// The folder the operation's follow-up applies to.
    dest: Option<PathBuf>,
}

/// How long after an operation of Iris's own changed the folder shown its watch has to report it
/// before the folder is listed again ([`Explorer::expect_change_notice`]).
const CHANGE_NOTICE_WAIT: std::time::Duration = std::time::Duration::from_millis(500);

impl Explorer {
    /// An operation of Iris's own changed the folder shown: unless the list changes within
    /// [`CHANGE_NOTICE_WAIT`] (its watch told of the change), the folder is listed again. On one
    /// PC the watch told of nothing, and what Iris had just made only showed after F5 (#1130).
    /// Where the watch works the list has changed by then, and nothing more is done.
    fn expect_change_notice(&mut self, cx: &mut Context<Self>) {
        let Some(model) = self.model.as_ref() else {
            return;
        };
        let (generation, version) = (model.generation, model.version);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(CHANGE_NOTICE_WAIT).await;
            let _ = this.update(cx, |this, cx| {
                let Some(model) = this.model.as_ref() else {
                    return;
                };
                if model.generation == generation && model.version == version {
                    log::info!(
                        "no change notice for {} after an operation there: listing it again",
                        model.path.display()
                    );
                    this.reload(cx);
                }
            });
        })
        .detach();
    }
}

fn reserve_new_name(
    parent: &Path,
    kind: NewItem,
    entries: &Arc<Vec<iris_core::Entry>>,
) -> Option<Reservation> {
    match kind {
        NewItem::Folder => {
            Reservation::from_listing(parent, &t!("ops.new_folder_name"), "", entries)
        }
        NewItem::TextFile | NewItem::File => {
            Reservation::from_listing(parent, &t!("ops.new_text_file_name"), ".txt", entries)
        }
    }
}

fn name_taken(error: &ShellError) -> bool {
    match error {
        ShellError::Io(e) => e.kind() == std::io::ErrorKind::AlreadyExists,
        ShellError::Remote(iris_remote::RemoteError::Exists) => true,
        ShellError::Items { failed } => {
            matches!(failed.as_slice(), [one] if one.reason == iris_core::failure::FailReason::NameTaken)
        }
        _ => false,
    }
}

/// Windows may pick a different name on collision, e.g. with a hidden folder.
/// The undo record is the shell's actual result. Remote mkdir uses the exact
/// requested name and does not produce an undo record.
fn created_item_leaf<'a>(
    parent: &Path,
    requested: &'a str,
    undo: Option<&'a Undo>,
) -> Option<&'a str> {
    match undo {
        Some(Undo::Remove(paths)) => {
            let [path] = paths.as_slice() else {
                return None;
            };
            if !iris_core::path::same(path.parent()?, parent) {
                return None;
            }
            path.file_name()?.to_str()
        }
        None if iris_core::remote::is_remote(parent) => Some(requested),
        _ => None,
    }
}

/// Folders whose changes never reach the watcher: SFTP/WebDAV servers and WSL's 9P share. After
/// an operation of Iris's own the list is read again (local disks and SMB deliver events).
fn sends_no_changes(path: &Path) -> bool {
    iris_core::remote::is_remote(path) || iris_core::net::is_wsl(path)
}

/// Top-level paths an operation removed from where they were: deleted or moved away, minus those
/// that failed (or hold something that failed). Search results drop these.
pub(crate) fn removed_paths(op: &FileOp, result: &Result<OpOutcome, ShellError>) -> Vec<PathBuf> {
    let (FileOp::Delete { paths, .. } | FileOp::Move { sources: paths, .. }) = op else {
        return Vec::new();
    };
    match result {
        Ok(OpOutcome::Done) => paths.clone(),
        Err(ShellError::Items { failed }) => paths
            .iter()
            .filter(|p| {
                !failed
                    .iter()
                    .any(|f| iris_core::path::is_within(&f.path, p))
            })
            .cloned()
            .collect(),
        // Cancelled or failed as a whole: what was done shows when the search runs again.
        _ => Vec::new(),
    }
}

/// The items a finished rename gave another name: their old paths and the new ones. `undo` has the
/// ones it reached, under the names they got; without it (run as administrator) a rename that is
/// done reached them all.
fn renamed_paths(
    op: &FileOp,
    undo: Option<&Undo>,
    result: &Result<OpOutcome, ShellError>,
) -> Vec<(PathBuf, PathBuf)> {
    let asked = match op {
        FileOp::Rename { path, new_name } => vec![(path.clone(), path.with_file_name(new_name))],
        FileOp::RenameMany { items } => items
            .iter()
            .map(|(path, new_name)| (path.clone(), path.with_file_name(new_name)))
            .collect(),
        _ => return Vec::new(),
    };
    match undo {
        Some(undo) => renames_undone(undo)
            .into_iter()
            .map(|(now, before)| (before, now))
            .collect(),
        None if matches!(result, Ok(OpOutcome::Done)) => asked,
        None => Vec::new(),
    }
}

/// What undoing a rename renames back: where each item is, and where it goes. None for the undo
/// of anything else, whose items come back from another folder.
fn renames_undone(undo: &Undo) -> Vec<(PathBuf, PathBuf)> {
    let Undo::PutBack(items) = undo else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let now = Path::new(&item.now);
            if !super::same_folder(now.parent()?, &item.parent) {
                return None;
            }
            // Its folder as the list has it: the engine may say it in another form.
            let now = item.parent.join(now.file_name()?);
            Some((now, item.parent.join(&item.name)))
        })
        .collect()
}

/// Of `renames`, what an undo that ended with `result` renamed back: all but the ones that failed.
/// Cancelled, or failed as a whole, it doesn't say.
fn renamed_back(
    renames: Vec<(PathBuf, PathBuf)>,
    result: &Result<OpOutcome, ShellError>,
) -> Vec<(PathBuf, PathBuf)> {
    match result {
        Ok(OpOutcome::Done) => renames,
        Err(ShellError::Items { failed }) => renames
            .into_iter()
            .filter(|(now, before)| {
                let is = |path: &Path| failed.iter().any(|f| super::same_folder(&f.path, path));
                !is(now) && !is(before)
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// Paths an operation reads or writes, for the queue.
fn op_paths(op: &FileOp) -> Vec<PathBuf> {
    match op {
        FileOp::Copy { sources, dest } | FileOp::Move { sources, dest } => sources
            .iter()
            .chain(std::iter::once(dest))
            .cloned()
            .collect(),
        FileOp::Delete { paths, .. } => paths.clone(),
        FileOp::Rename { path, .. } => vec![path.clone()],
        FileOp::RenameMany { items } => items.iter().map(|(p, _)| p.clone()).collect(),
        FileOp::NewFolder { parent, .. } | FileOp::NewFile { parent, .. } => vec![parent.clone()],
    }
}

/// Which copy belongs to which source. The copy engine reports the top-level copies in the order
/// it was given the sources, so when the counts match they pair up in order (this also covers
/// "x - Copy" renames); otherwise by name. `None`: no copy found.
pub(crate) fn pair_copies(
    sources: &[PathBuf],
    dest: &Path,
    created: &[PathBuf],
) -> Vec<(PathBuf, Option<PathBuf>)> {
    let folder = iris_core::path::key;
    let dest = folder(dest);
    let top: Vec<&PathBuf> = created
        .iter()
        .filter(|c| c.parent().is_some_and(|p| folder(p) == dest))
        .collect();
    if top.len() == sources.len() {
        return sources
            .iter()
            .cloned()
            .zip(top.into_iter().cloned().map(Some))
            .collect();
    }
    let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().to_lowercase());
    sources
        .iter()
        .map(|source| {
            let copy = top
                .iter()
                .find(|c| name(c) == name(source))
                .map(|c| (*c).clone());
            (source.clone(), copy)
        })
        .collect()
}

/// "Verify after copy": reads each copy back and compares it with its source, reporting progress
/// as bytes compared. Background thread.
fn verify_copies(
    pairs: Vec<(PathBuf, Option<PathBuf>)>,
    progress: &OpProgress,
) -> Result<(), ShellError> {
    use iris_core::verify::Problem;
    use std::sync::atomic::Ordering;
    progress.verifying.store(true, Ordering::Relaxed);
    progress.work_done.store(0, Ordering::Relaxed);
    progress.work_in_bytes.store(true, Ordering::Relaxed);
    progress.work_total.store(
        progress.bytes_total.load(Ordering::Relaxed),
        Ordering::Relaxed,
    );
    let mut failed = Vec::new();
    let count = pairs.len();
    for (source, copy) in pairs {
        let Some(copy) = copy else {
            let name = source
                .file_name()
                .map_or_default(|n| n.to_string_lossy().into_owned());
            failed.push(t!("verify.reason_missing", name = name).into_owned());
            continue;
        };
        let found = iris_core::verify::compare(&source, &copy, &progress.cancel, &mut |n| {
            progress.work_done.fetch_add(n, Ordering::Relaxed);
        });
        for mismatch in found {
            let name = mismatch.path.display().to_string();
            failed.push(
                match mismatch.problem {
                    Problem::Missing => t!("verify.reason_missing", name = name),
                    Problem::Size => t!("verify.reason_size", name = name),
                    Problem::Content => t!("verify.reason_content", name = name),
                    Problem::Unreadable(why) => {
                        t!("verify.reason_unreadable", name = name, error = why)
                    }
                }
                .into_owned(),
            );
        }
    }
    progress.verifying.store(false, Ordering::Relaxed);
    if failed.is_empty() {
        log::info!("verified {count} copies");
        Ok(())
    } else {
        log::warn!("verify after copy: {} items differ", failed.len());
        Err(ShellError::Verify { failed })
    }
}

/// The external copy program setting, read for one job: `None` when it is off or can't be used
/// (said in the log; Iris then copies by itself).
fn external_copy(line: &str) -> Option<crate::external::Command> {
    match crate::external::Command::parse(line, crate::external::Use::Copy)? {
        Ok(program) => Some(program),
        Err(err) => {
            log::warn!("the external copy program setting can't be used, copying in Iris: {err}");
            None
        }
    }
}

impl Explorer {
    /// Settings for a job thread. `transfer`: a copy or move the user started, which may go to
    /// the external copy program (undo and redo never do).
    fn job_env(&self, transfer: bool, cx: &mut App) -> JobEnv {
        let settings = &crate::settings::SettingsStore::global(cx).read(cx).settings;
        JobEnv {
            volumes: crate::global_search::VolumeGuard::capture(cx),
            shell: Arc::clone(&self.services.shell),
            fs: Arc::clone(&self.services.fs),
            asks: self.events_tx.clone(),
            owner: self.owner,
            serialize: settings.queue_same_drive,
            verify: settings.verify_copies,
            external_copy: transfer
                .then(|| external_copy(&settings.external_copy))
                .flatten(),
        }
    }

    pub(crate) fn owner_from(window: &Window) -> Option<WindowRef> {
        crate::shell::window_ref(window)
    }

    /// Full paths of the selection (only visible items while filtering), with their names. In
    /// search mode, the selected results, which may be in different folders.
    pub(super) fn selected_targets(&self) -> Vec<(PathBuf, Arc<str>)> {
        if self.search.mode {
            return self
                .selected_hits()
                .into_iter()
                .map(|(path, hit)| (path, Arc::clone(&hit.entry.name)))
                .collect();
        }
        let (Some(model), Some(view)) = (self.model.as_ref(), self.view()) else {
            return Vec::new();
        };
        view.iter()
            .filter(|e| self.selection.contains(&e.name))
            .map(|e| (model.path.join(&*e.name), Arc::clone(&e.name)))
            .collect()
    }

    // ───────────────────────── Clipboard ─────────────────────────

    pub(super) fn copy_files(&mut self, _: &CopyFiles, _: &mut Window, cx: &mut Context<Self>) {
        if self.quick_look_text_key("c", cx) {
            return;
        }
        self.put_on_clipboard(false, cx);
    }

    pub(super) fn cut_files(&mut self, _: &CutFiles, _: &mut Window, cx: &mut Context<Self>) {
        if self.quick_look_text_key("x", cx) {
            return;
        }
        self.put_on_clipboard(true, cx);
    }

    fn put_on_clipboard(&mut self, cut: bool, cx: &mut Context<Self>) {
        self.put_targets_on_clipboard(self.selected_targets(), cut, self.search.mode, cx);
    }

    pub(crate) fn put_menu_targets_on_clipboard(
        &mut self,
        paths: &[(PathBuf, bool)],
        cut: bool,
        cx: &mut Context<Self>,
    ) {
        let targets = paths
            .iter()
            .filter_map(|(path, _)| {
                Some((
                    path.clone(),
                    Arc::from(path.file_name()?.to_string_lossy().as_ref()),
                ))
            })
            .collect();
        self.put_targets_on_clipboard(targets, cut, true, cx);
    }

    fn put_targets_on_clipboard(
        &mut self,
        targets: Vec<(PathBuf, Arc<str>)>,
        cut: bool,
        from_search: bool,
        cx: &mut Context<Self>,
    ) {
        if targets.is_empty() {
            return;
        }
        // Marked against the folder shown (where the names come from), so items inside expanded
        // tree folders dim too. Search results may come from several folders: the marks are for
        // the first one's, and only its items are marked.
        let parent = if from_search {
            targets[0].0.parent().map(PathBuf::from)
        } else {
            self.current_path().map(PathBuf::from)
        }
        .unwrap_or_default();
        let names: HashSet<Arc<str>> = targets
            .iter()
            .filter(|(path, _)| !from_search || path.parent() == Some(parent.as_path()))
            .map(|(_, n)| Arc::clone(n))
            .collect();
        let files = ClipboardFiles {
            paths: targets.into_iter().map(|(p, _)| p).collect(),
            cut,
        };
        self.set_clipboard(files, parent, names, cx);
    }

    pub(super) fn handle_clipboard_set(
        &mut self,
        result: Result<u32, crate::shell::ShellError>,
        cut: bool,
        _count: usize,
        parent: PathBuf,
        names: HashSet<Arc<str>>,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(seq) => {
                if cut {
                    cx.set_global(CutMarks { seq, parent, names });
                }
                // No toast: cut items are drawn faded, and copying changes nothing to look at.
            }
            Err(e) => self.error = Some(t!("clip.failed", error = e).into_owned()),
        }
        cx.notify();
    }

    /// Which of these names are currently cut and pending paste (drawn translucent).
    pub(crate) fn cut_flags(&self, names: &[Arc<str>], cx: &App) -> Vec<bool> {
        let marks = cx.try_global::<CutMarks>().filter(|m| {
            m.seq == self.services.shell.clipboard_seq()
                && self.current_path() == Some(m.parent.as_path())
        });
        names
            .iter()
            .map(|n| marks.is_some_and(|m| m.names.contains(n)))
            .collect()
    }

    pub(in crate::explorer) fn can_paste_files(&self, cx: &App) -> bool {
        self.services.shell.clipboard_has_files()
            || self
                .current_path()
                .is_some_and(|path| !iris_core::remote::is_remote(path))
                && (crate::recycle_bin::can_paste_cut_items(self.services.shell.as_ref(), cx)
                    || self.services.shell.clipboard_has_content())
    }

    pub(super) fn paste_files(&mut self, _: &PasteFiles, _: &mut Window, cx: &mut Context<Self>) {
        if self.quick_look_text_key("v", cx) {
            return;
        }
        let Some(dest) = self.current_path().map(PathBuf::from) else {
            return;
        };
        self.paste_into(dest, cx);
    }

    pub(in crate::explorer) fn paste_shortcuts(&mut self, dest: PathBuf, cx: &mut Context<Self>) {
        let (tx, rx) = flume::bounded(1);
        let shell = Arc::clone(&self.services.shell);
        spawn_thread("paste-shortcuts", move || {
            let _ = tx.send(shell.clipboard_files());
        });
        cx.spawn(async move |this, cx| {
            let Ok(result) = rx.recv_async().await else {
                return;
            };
            let _ = this.update(cx, |this, cx| match result {
                Ok(Some((files, _))) if !files.paths.is_empty() => {
                    this.create_shortcuts(files.paths, dest, cx);
                }
                _ => {
                    this.notice.text = Some(t!("shelf.nothing_to_do").into_owned());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Pastes clipboard files or virtual drops into `dest` (current folder or right-clicked subfolder).
    #[expect(
        clippy::too_many_lines,
        reason = "describes the operation and its completion in one place"
    )]
    pub(super) fn paste_into(&mut self, dest: PathBuf, cx: &mut Context<Self>) {
        if Self::paste_after_copying(&dest, cx) {
            return;
        }
        let shell = Arc::clone(&self.services.shell);
        let paste_seq = shell.clipboard_seq();
        let recycled = (!iris_core::remote::is_remote(&dest))
            .then(|| crate::recycle_bin::take_cut_items(shell.as_ref(), cx))
            .flatten();
        let env = self.job_env(true, cx);
        let tx = self.events_tx.clone();
        self.running.start();
        let (job, progress) = self.track_op("op.paste", None, true, cx);
        spawn_thread("paste", move || {
            let _index_yield = crate::global_search::pace::Transfer::begin();
            let mut follow = OpFollowUp {
                dest: Some(dest.clone()),
                job,
                ..OpFollowUp::default()
            };
            let mut verb = "op.paste";
            let result = if let Some((mut items, seq)) = recycled {
                verb = "op.move";
                follow.subject = items.first().map(|item| (item.name.clone(), items.len()));
                follow.select = items
                    .iter()
                    .map(|item| Arc::from(item.name.as_str()))
                    .collect();
                for item in &mut items {
                    item.from.clone_from(&dest);
                }
                let result = shell.recycle_restore(&items, env.owner);
                if matches!(result, Ok(OpOutcome::Done)) {
                    shell.clear_clipboard_if(seq);
                }
                let _ = tx.send(AppEvent::RecycleListChanged);
                result
            } else {
                match shell.clipboard_files() {
                    Err(e) => Err(e),
                    // No files on disk: it may still hold virtual ones (a Remote Desktop copy, an
                    // Outlook attachment), which are saved here like a drop (#221).
                    Ok(None) => {
                        // The clipboard's data object may be a proxy to the program that copied
                        // the files, so OLE stays up on this thread until they are written.
                        let _ole = crate::platform::sys::clipboard_thread();
                        // The program that copied them may describe them and hand over their contents
                        // only as slowly as it fetches them from another computer: Cancel reaches it
                        // meanwhile (#1705). Dropped before OLE is.
                        let read = {
                            let _calls = crate::platform::sys::cancel_source_calls(&progress);
                            shell.clipboard_virtual_files()
                        };
                        match read {
                            // Whatever the cancelled calls left is let go of.
                            _ if progress.cancel.load(std::sync::atomic::Ordering::Relaxed) => {
                                Ok(OpOutcome::Cancelled)
                            }
                            Err(e) => Err(e),
                            Ok(None)
                                if dest.is_absolute() && !iris_core::remote::is_remote(&dest) =>
                            {
                                shell.clipboard_content(paste_seq).and_then(|(ext, data)| {
                                    let created = write_pasted_content(&dest, ext, &data)?;
                                    follow.created = created.stamp.map(|stamp| {
                                        crate::platform::sys::single_removal(&created.path, stamp)
                                    });
                                    let created = created.path;
                                    let name = created
                                        .file_name()
                                        .unwrap_or_default()
                                        .to_string_lossy()
                                        .into_owned();
                                    follow.select = vec![Arc::from(name.as_str())];
                                    follow.subject = Some((name, 1));
                                    follow.undo = Some(Undo::Remove(vec![created]));
                                    Ok(OpOutcome::Done)
                                })
                            }
                            Ok(None) => Err(crate::shell::ShellError::ClipboardEmpty),
                            Ok(Some(drop)) => {
                                verb = "op.copy";
                                follow.subject = drop.subject();
                                stage_and_move_virtual(drop, dest, &env, &progress, &mut follow)
                            }
                        }
                    }
                    Ok(Some((files, seq))) => {
                        follow.select = files
                            .paths
                            .iter()
                            .filter_map(|p| p.file_name())
                            .map(|n| Arc::from(n.to_string_lossy().as_ref()))
                            .collect();
                        let cut = files.cut;
                        follow.subject = files
                            .paths
                            .first()
                            .and_then(|p| p.file_name())
                            .map(|n| (n.to_string_lossy().into_owned(), files.paths.len()));
                        let same_folder = cut
                            && files
                                .paths
                                .iter()
                                .all(|path| path.parent() == Some(dest.as_path()));
                        let late = (!same_folder)
                            .then(|| super::late_files::fetch(&files.paths, &progress.cancel))
                            .flatten();
                        let op = if cut {
                            FileOp::Move {
                                sources: files.paths,
                                dest,
                            }
                        } else {
                            FileOp::Copy {
                                sources: files.paths,
                                dest,
                            }
                        };
                        verb = op.verb();
                        let (result, undo, handed_off, landed, lossy) = if same_folder {
                            note_transfer(&op, &progress);
                            follow.select.clear();
                            (Ok(OpOutcome::Done), None, false, None, None)
                        } else {
                            env.run(&op, &progress)
                        };
                        drop(late);
                        if let Some(names) = landed {
                            follow.select = names;
                        }
                        follow.created = copied_items(undo.as_ref());
                        follow.undo = undo;
                        follow.lossy = lossy;
                        if cut && !same_folder && !handed_off {
                            if matches!(result, Ok(OpOutcome::Done)) {
                                shell.clear_clipboard_if(seq);
                            } else if let FileOp::Move { sources, .. } = &op
                                && sources.len() > 1
                                && !sources.iter().any(|p| iris_core::remote::is_remote(p))
                                && shell.clipboard_seq() == seq
                            {
                                // Partial moves can also leave a half-merged source directory.
                                // Drop only paths known to have disappeared, never an inaccessible one.
                                // Only remove sources positively reported as moved. A temporarily
                                // missing source on an offline share is not proof of success.
                                if let Some(Undo::PutBack(moved)) = &follow.undo {
                                    let done: HashSet<_> = moved
                                        .iter()
                                        .map(|item| {
                                            iris_core::path::key(&item.parent.join(&item.name))
                                        })
                                        .collect();
                                    let paths: Vec<_> = sources
                                        .iter()
                                        .filter(|path| !done.contains(&iris_core::path::key(path)))
                                        .cloned()
                                        .collect();
                                    if paths.is_empty() {
                                        shell.clear_clipboard_if(seq);
                                    } else if paths.len() < sources.len() {
                                        shell
                                            .keep_cut_if(&ClipboardFiles { paths, cut: true }, seq);
                                    }
                                }
                            }
                        }
                        follow.op = Some(Box::new(op));
                        follow.handed_off = handed_off;
                        result
                    }
                }
            };
            let _ = tx.send(AppEvent::OpFinished {
                verb,
                result,
                follow: Box::new(follow),
            });
        });
        cx.notify();
    }

    // ───────────────────────── Dual pane ─────────────────────────

    /// Alt+C: copy to the other pane.
    pub(super) fn copy_to_peer(
        &mut self,
        _: &super::CopyToPeer,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pane.peer.is_some() {
            self.transfer_to_peer(false, cx);
        } else {
            cx.propagate();
        }
    }

    /// Alt+M: move to the other pane.
    pub(super) fn move_to_peer(
        &mut self,
        _: &super::MoveToPeer,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pane.peer.is_some() {
            self.transfer_to_peer(true, cx);
        } else {
            cx.propagate();
        }
    }

    /// Copies or moves the selection to the other pane's folder via IFileOperation.
    pub(crate) fn transfer_to_peer(&mut self, is_move: bool, cx: &mut Context<Self>) {
        let Some(dest) = self.pane.peer.clone() else {
            return;
        };
        let sources: Vec<PathBuf> = self
            .selected_targets()
            .into_iter()
            .map(|(p, _)| p)
            .collect();
        if !sources.is_empty() && sources.iter().all(|p| p.parent() == Some(dest.as_path())) {
            self.notice.text = Some(t!("ops.same_folder").into_owned());
            cx.notify();
            return;
        }
        self.transfer_paths(sources, dest, is_move, cx);
    }

    /// Runs a copy or move through IFileOperation on a background thread and reports the result.
    pub(crate) fn run_transfer(
        &mut self,
        sources: Vec<PathBuf>,
        dest: PathBuf,
        is_move: bool,
        cx: &mut Context<Self>,
    ) {
        self.run_transfer_with_lease(sources, dest, is_move, None, cx);
    }

    pub(crate) fn run_transfer_with_lease(
        &mut self,
        sources: Vec<PathBuf>,
        dest: PathBuf,
        is_move: bool,
        lease: Option<std::fs::File>,
        cx: &mut Context<Self>,
    ) {
        let touched = Some(dest.clone());
        let names: Vec<Arc<str>> = sources
            .iter()
            .filter_map(|p| p.file_name())
            .map(|n| Arc::from(n.to_string_lossy().as_ref()))
            .collect();
        let arrive = Some((dest.clone(), names));
        let op = if is_move {
            FileOp::Move { sources, dest }
        } else {
            FileOp::Copy { sources, dest }
        };
        let env = self.job_env(true, cx);
        let tx = self.events_tx.clone();
        self.running.start();
        let (job, progress) = self.track_op(op.verb(), op.subject(), true, cx);
        let activity = lease
            .as_ref()
            .and_then(|_| crate::uninstall::busy::Work::Transfer.hold());
        spawn_thread("transfer", move || {
            let _index_yield = crate::global_search::pace::Transfer::begin();
            let _hold = (lease, activity);
            let verb = op.verb();
            // Dropped files the program they come from is still writing are waited for first.
            let sources: &[PathBuf] = match &op {
                FileOp::Copy { sources, .. } | FileOp::Move { sources, .. } => sources,
                _ => &[],
            };
            let dropped = super::dnd::settle(sources, &progress);
            let (result, undo, handed_off, landed, lossy) = if dropped.is_some() {
                env.run(&op, &progress)
            } else {
                (Ok(OpOutcome::Cancelled), None, false, None, None)
            };
            let result = match (dropped, &landed, &arrive) {
                (Some(dropped), Some(names), Some((dest, _))) if !handed_off => {
                    dropped.checked(result, sources, dest, names)
                }
                _ => result,
            };
            let arrive = match (landed, arrive) {
                (Some(names), Some((dir, _))) => Some((dir, names)),
                (_, arrive) => arrive,
            };
            let _ = tx.send(AppEvent::OpFinished {
                verb,
                result,
                follow: Box::new(OpFollowUp {
                    created: copied_items(undo.as_ref()),
                    undo,
                    job,
                    op: Some(Box::new(op)),
                    handed_off,
                    touched,
                    arrive,
                    lossy,
                    ..OpFollowUp::default()
                }),
            });
        });
        cx.notify();
    }

    /// Virtual files dropped into `dest` (see `platform/src/windows/virtual_drop.rs`): written to a folder of
    /// Iris's own on a background thread, then moved into `dest` like any drop, so conflicts
    /// ask the same question. Listed in the progress center as a copy, and undone like one.
    pub(crate) fn drop_virtual_files(
        &mut self,
        drop: crate::platform::VirtualDrop,
        dest: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let env = self.job_env(true, cx);
        let tx = self.events_tx.clone();
        self.running.start();
        let (job, progress) = self.track_op("op.copy", drop.subject(), true, cx);
        spawn_thread("virtual drop", move || {
            let _index_yield = crate::global_search::pace::Transfer::begin();
            let _com = crate::platform::sys::drop_thread();
            let mut follow = OpFollowUp {
                job,
                touched: Some(dest.clone()),
                ..OpFollowUp::default()
            };
            let result = stage_and_move_virtual(drop, dest, &env, &progress, &mut follow);
            let _ = tx.send(AppEvent::OpFinished {
                verb: "op.copy",
                result,
                follow: Box::new(follow),
            });
        });
        cx.notify();
    }

    // ───────────────────────── Delete ─────────────────────────

    pub(super) fn delete_files(
        &mut self,
        _: &DeleteFiles,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The menu handles its own Delete command. Don't pass the key to the list.
        if self.context_menu.open.is_none() && !self.delete_quick_look(window, cx) {
            self.delete(true, window, cx);
        }
    }

    pub(super) fn delete_permanently(
        &mut self,
        _: &DeletePermanently,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.delete(false, window, cx);
    }

    fn delete(&mut self, recycle: bool, window: &mut Window, cx: &mut Context<Self>) {
        let targets = self.selected_targets();
        if targets.is_empty() {
            return;
        }
        let cursor = self.current_cursor().unwrap_or(0);
        let (paths, names): (Vec<_>, Vec<_>) = targets.into_iter().unzip();
        let reselect = (!self.search.mode).then_some((names, cursor));
        self.delete_paths(paths, recycle, reselect, window, cx);
    }

    /// Files let go on the Recycle Bin (`dnd.rs`): recycled, or deleted permanently, asking first
    /// as the Delete key does.
    pub(crate) fn delete_dropped(
        &mut self,
        paths: Vec<PathBuf>,
        recycle: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() {
            return;
        }
        self.delete_paths(paths, recycle, None, window, cx);
    }

    /// Recycles or deletes `paths`; `reselect` is the selection's names and the cursor, for the
    /// list to select what takes their place.
    fn delete_paths(
        &mut self,
        paths: Vec<PathBuf>,
        recycle: bool,
        reselect: Option<(Vec<Arc<str>>, usize)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Servers have no Recycle Bin: deleting there is permanent, so it always asks.
        let recycle = recycle && !paths.iter().any(|p| iris_core::remote::is_remote(p));
        let follow = OpFollowUp {
            dest: self.current_path().map(PathBuf::from),
            deleted: reselect,
            announce: recycle.then_some(Announce::Recycled(paths.len())),
            ..OpFollowUp::default()
        };
        // Permanent delete always confirms since it can't be recovered. Recycling doesn't by
        // default
        // (Ctrl+Z undoes it) unless the setting asks to.
        let ask = recycle
            && crate::settings::SettingsStore::global(cx)
                .read(cx)
                .settings
                .confirm_recycle;
        // Network shares, USB sticks and the like have no Recycle Bin: Windows would delete
        // those permanently, so say so and ask first, like a permanent delete.
        let (paths, no_bin): (Vec<PathBuf>, Vec<PathBuf>) = if recycle {
            let shell = Arc::clone(&self.services.shell);
            split_by_recycle_bin(paths, |p| shell.has_recycle_bin(p))
        } else {
            (paths, Vec::new())
        };
        if !no_bin.is_empty() {
            self.ask_no_recycle_bin(
                paths,
                no_bin,
                super::confirm::NoBinWhy::NoBin,
                follow,
                window,
                cx,
            );
        } else if !recycle {
            self.ask_delete_permanently(paths, follow, window, cx);
        } else if ask {
            self.ask_recycle(paths, follow, window, cx);
        } else {
            self.run_op(FileOp::Delete { paths, recycle }, follow, cx);
        }
    }

    /// Deleted items have left the list: select the item at the old position so Delete can be
    /// pressed again.
    pub(super) fn try_reselect_after_delete(&mut self) {
        let Some((names, ix)) = &self.awaited.reselect else {
            return;
        };
        let Some(view) = self.view() else { return };
        if names.iter().any(|n| view.iter().any(|e| e.name == *n)) {
            return; // watcher hasn't caught up yet
        }
        let ix = *ix;
        self.awaited.reselect = None;
        if !view.is_empty() {
            let ix = ix.min(view.len() - 1);
            self.selection.select_only(&view, ix);
            self.cursor = Some(ix);
            self.scroll_to_index(ix, ScrollStrategy::Nearest);
        }
    }

    // ───────────────────────── Rename and new folder ─────────────────────────

    pub(super) fn rename_file(
        &mut self,
        _: &RenameFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.search.mode {
            if self.search_selected_count() == 1
                && !self.similar_focused()
                && let Some(ix) = self.search.results.as_ref().and_then(|r| {
                    r.hits
                        .iter()
                        .enumerate()
                        .position(|(i, h)| self.hit_selected(i, h))
                })
            {
                self.start_hit_rename(ix, window, cx);
            }
            return;
        }
        let name = self.view().and_then(|view| {
            let entry = match self.cursor {
                Some(ix) => view.get(ix),
                // Everything was selected before any item was gone to (#2837).
                None => view.iter().find(|e| self.selection.contains(&e.name)),
            };
            entry.map(|e| Arc::clone(&e.name))
        });
        let Some(name) = name else {
            // Nothing in the list to rename: a mapped drive or network place open here is the
            // one to rename (the workspace checks it can be).
            if let Some(path) = self.current_path() {
                cx.emit(super::ExplorerEvent::RenamePlace(path.to_path_buf()));
            }
            return;
        };
        // Multiple selected with the cursor inside: edit the cursor item, then rename all selected
        // to
        // "name (1)", "name (2)", ...
        let batch: Vec<Arc<str>> = if self.selection.len() > 1 && self.selection.contains(&name) {
            self.view().map_or_default(|v| {
                v.iter()
                    .filter(|e| self.selection.contains(&e.name))
                    .map(|e| Arc::clone(&e.name))
                    .collect()
            })
        } else {
            Vec::new()
        };
        self.start_rename(name, window, cx);
        if let Some(renaming) = self.renaming.as_mut() {
            renaming.batch = batch;
        }
    }

    pub(super) fn start_hit_rename(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.search.mode || self.archive_location.is_some() || self.search_selected_count() != 1
        {
            return;
        }
        let Some(hit) = self.search_hit(Some(ix)) else {
            return;
        };
        let Some((path, _)) = self.path_at(ix) else {
            return;
        };
        if path.file_name().is_none() || iris_core::net::is_share_root(&path) {
            return;
        }
        self.search_select_only(ix);
        self.reveal_search_hit(ix);
        let mut entry = super::search_select::rel_entry(&hit);
        entry.shown = None;
        self.edit_entry_name(entry, Some(path), false, window, cx);
    }

    pub(super) fn start_rename(
        &mut self,
        name: Arc<str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.start_rename_as(name, false, window, cx);
    }

    /// `fresh`: a file just made by "New file…": the whole name is selected, extension and all.
    fn start_rename_as(
        &mut self,
        name: Arc<str>,
        fresh: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self
            .view()
            .and_then(|v| v.iter().find(|e| e.name == name).cloned())
        else {
            return;
        };
        if !self.search.mode {
            self.edit_entry_name(entry, None, fresh, window, cx);
        }
    }

    fn edit_entry_name(
        &mut self,
        entry: iris_core::Entry,
        search_path: Option<PathBuf>,
        fresh: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = Arc::clone(&entry.name);
        // Nested tree rows are named by their relative path; only the file name is edited. A
        // folder named by its desktop.ini is renamed by that name, as in File Explorer (#370).
        let leaf = entry
            .shown
            .as_deref()
            .unwrap_or_else(|| iris_core::tree::leaf(&name));
        let range = if fresh || entry.shown.is_some() {
            0..leaf.len()
        } else {
            iris_core::path::rename_selection(leaf, entry.is_dir_like())
        };
        let text = leaf.to_string();
        let tile_width = (search_path.is_none()
            && self.view_mode == super::ViewMode::Icons
            && !self.columns_active())
        .then(|| self.tile().w - crate::theme::scaled_px(18.));
        let input = cx.new(|cx| {
            let mut input = TextInput::new("", cx);
            // No name can be longer, so typing or pasting stops there, as in File Explorer's
            // rename box (#645).
            input.edit_filename(tile_width);
            input.set_max_len(iris_core::path::NAME_MAX);
            input.set_text(text, cx);
            input.select_range(range, cx);
            input
        });
        let focus = input.read(cx).focus_handle(cx);
        let subscriptions =
            [
                cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
                    match event {
                        InputEvent::Confirm => this.commit_rename(window, cx),
                        InputEvent::Cancel => this.cancel_rename(window, cx),
                        InputEvent::Changed => this.rename_edited(cx),
                    }
                }),
                // Clicking elsewhere commits, like Explorer.
                cx.on_blur(&focus, window, |this, window, cx| {
                    this.commit_rename(window, cx);
                }),
            ];
        // Search has its own selection, independent of the underlying folder.
        if search_path.is_none()
            && let Some(view) = self.view()
            && let Some(ix) = view.iter().position(|e| e.name == name)
        {
            self.selection.select_only(&view, ix);
            self.cursor = Some(ix);
            self.scroll_to_index(ix, ScrollStrategy::Nearest);
        }
        self.renaming = Some(Renaming {
            search_path,
            is_file: !entry.is_dir_like(),
            name,
            input,
            batch: Vec::new(),
            problem: None,
            fresh,
            _subscriptions: subscriptions,
        });
        self.error = None;
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Live check while typing: shows or clears the message under the box.
    fn rename_edited(&mut self, cx: &mut Context<Self>) {
        let Some(renaming) = self.renaming.as_mut() else {
            return;
        };
        let problem = typing_problem(renaming.input.read(cx).text());
        if renaming.problem != problem {
            renaming.problem = problem;
            cx.notify();
        }
    }

    /// Puts `text` in the open rename box with the caret at byte `caret`, as if it had been typed
    /// (one Undo takes it back); Enter still renames. For another program's request (`api.rs`).
    pub(crate) fn set_rename_text(&mut self, text: String, caret: usize, cx: &mut Context<Self>) {
        let Some(renaming) = self.renaming.as_ref() else {
            return;
        };
        renaming.input.update(cx, |input, cx| {
            input.replace_text(text, cx);
            input.select_range(caret..caret, cx);
        });
        self.rename_edited(cx);
    }

    fn cancel_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.renaming.take().is_some() {
            window.focus(&self.list_focus, cx);
            cx.notify();
        }
    }

    /// Tab and Shift+Tab in the rename box: commits this name and starts renaming the item after
    /// (before) it in the list, in the order shown. At the last (first) item it only commits, and
    /// when the name is refused (a problem under the box, or the extension question) it stays
    /// here. A multi-item rename names all its items at once, so it only commits.
    pub(super) fn rename_next(
        &mut self,
        _: &RenameNext,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.rename_step(true, window, cx);
    }

    pub(super) fn rename_prev(
        &mut self,
        _: &RenamePrev,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.rename_step(false, window, cx);
    }

    fn rename_step(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(renaming) = self.renaming.as_ref() else {
            return;
        };
        if renaming.search_path.is_some() {
            let next = self
                .search
                .results
                .as_ref()
                .and_then(|r| {
                    let ix = r.hits.iter().position(|hit| hit.rel == renaming.name)?;
                    if forward {
                        ix.checked_add(1)
                    } else {
                        ix.checked_sub(1)
                    }
                })
                .filter(|&ix| self.search_hit(Some(ix)).is_some());
            if self.commit_rename_inner(next.is_some(), window, cx)
                && let Some(ix) = next
            {
                self.start_hit_rename(ix, window, cx);
            }
            return;
        }
        let next = if renaming.batch.len() > 1 {
            None
        } else {
            self.neighbor_in_view(&renaming.name, forward)
        };
        let committed = self.commit_rename_inner(next.is_some(), window, cx);
        if committed && let Some(next) = next {
            self.start_rename(next, window, cx);
        }
    }

    /// The name of the item next to `name` in the list shown.
    fn neighbor_in_view(&self, name: &str, forward: bool) -> Option<Arc<str>> {
        let view = self.view()?;
        let ix = view.iter().position(|e| &*e.name == name)?;
        let next = if forward { ix + 1 } else { ix.checked_sub(1)? };
        view.get(next).map(|e| Arc::clone(&e.name))
    }

    fn commit_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_rename_inner(false, window, cx);
    }

    /// Commits the rename in progress. `moving_on`: another item is renamed next, so the renamed
    /// one isn't selected afterwards, which would take the selection from it. Returns whether the
    /// name was taken (sent, or left as it was); `false` when the box stays open or waits for
    /// the extension question.
    fn commit_rename_inner(
        &mut self,
        moving_on: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(mut renaming) = self.renaming.take() else {
            return false;
        };
        // A dialog opened over the rename took the focus, which is what ended it: the keyboard
        // stays with the dialog (#565).
        let list_focus = (!self.confirm_dialog.is_open()).then(|| self.list_focus.clone());
        let focus_list = |window: &mut Window, cx: &mut Context<Self>| {
            if let Some(list) = &list_focus {
                window.focus(list, cx);
            }
        };
        let typed = typed_name(&renaming, self.display.show_extensions, cx);
        let new_name = typed.trim().to_owned();
        if renaming.search_path.is_none()
            && renaming.batch.len() <= 1
            && let Some(shown) = self.view().and_then(|v| {
                v.iter()
                    .find(|e| e.name == renaming.name)
                    .and_then(|e| e.shown.clone())
            })
        {
            focus_list(window, cx);
            if !new_name.is_empty() && new_name != *shown {
                self.rename_shown(Arc::clone(&renaming.name), new_name, cx);
            }
            cx.notify();
            return true;
        }
        let old_leaf = iris_core::tree::leaf(&renaming.name);
        if new_name.is_empty() || new_name == old_leaf {
            focus_list(window, cx);
            cx.notify();
            return true;
        }
        if let Some(problem) = commit_problem(&typed) {
            // Invalid name: stay in edit mode so it can be fixed, with the reason next to the box
            // rather than in a toast across the window.
            renaming.problem = Some(problem);
            let focus = renaming.input.read(cx).focus_handle(cx);
            self.renaming = Some(renaming);
            window.focus(&focus, cx);
            cx.notify();
            return false;
        }
        focus_list(window, cx);
        let Some(dir) = renaming
            .search_path
            .as_deref()
            .map_or_else(|| self.current_path(), Path::parent)
            .map(PathBuf::from)
        else {
            return false;
        };
        if renaming.batch.len() > 1 {
            self.commit_batch_rename(&dir, &renaming, &new_name, cx);
            return true;
        }
        // The renamed row keeps its place in the tree.
        let new_name_arc =
            iris_core::tree::join(iris_core::tree::parent(&renaming.name), &new_name);
        // Catch known sibling conflicts without blocking the UI on a stat.
        // The shell still handles unseen names and races, and allows a case-only rename.
        if renaming.search_path.is_none()
            && self.view().is_some_and(|v| {
                v.iter()
                    .any(|e| e.name != renaming.name && e.name.eq_ignore_ascii_case(&new_name_arc))
            })
        {
            renaming.problem = Some(NameError::Occupied);
            let focus = renaming.input.read(cx).focus_handle(cx);
            self.renaming = Some(renaming);
            window.focus(&focus, cx);
            cx.notify();
            return false;
        }
        // Point the selection at the new name first so it gets selected when the watcher reports
        // it.
        let select = if moving_on || renaming.search_path.is_some() {
            Vec::new()
        } else {
            self.selection.select_name(Arc::clone(&new_name_arc));
            self.scroll_to_cursor = Some(ScrollStrategy::Nearest);
            vec![new_name_arc]
        };
        let follow = OpFollowUp {
            dest: Some(dir.clone()),
            select,
            ..OpFollowUp::default()
        };
        let path = renaming
            .search_path
            .unwrap_or_else(|| dir.join(&*renaming.name));
        let is_file = renaming.is_file;
        let warn = crate::settings::SettingsStore::global(cx)
            .read(cx)
            .settings
            .warn_extension_change;
        let asked = renaming.fresh;
        if is_file && warn && !asked && super::confirm::extension_changed(old_leaf, &new_name) {
            self.ask_extension_change(path, new_name, follow, window, cx);
            return false;
        }
        self.rename_in_flight = Some(RenameInFlight {
            from: path.clone(),
            to: dir.join(&new_name),
            open: None,
        });
        self.run_op(FileOp::Rename { path, new_name }, follow, cx);
        true
    }

    /// Opening `path` while it is being renamed: it opens under its new name when the rename is
    /// done (see [`RenameInFlight`]). Returns whether it was held.
    pub(super) fn hold_open_for_rename(&mut self, path: &Path, is_dir: bool) -> bool {
        match self.rename_in_flight.as_mut() {
            Some(rename) if rename.from == path => {
                rename.open = Some(is_dir);
                true
            }
            _ => false,
        }
    }

    /// A rename finished: opens the item under its new name if it was opened meanwhile. A
    /// rename that failed or was cancelled opens nothing; its error says why.
    fn finish_rename_in_flight(&mut self, op: Option<&FileOp>, done: bool, cx: &mut Context<Self>) {
        let Some(FileOp::Rename { path, .. }) = op else {
            return;
        };
        if self
            .rename_in_flight
            .as_ref()
            .is_none_or(|rename| rename.from != *path)
        {
            return;
        }
        let Some(rename) = self.rename_in_flight.take() else {
            return;
        };
        match rename.open.filter(|_| done) {
            Some(true) => self.navigate(rename.to, iris_core::NavKind::New, cx),
            Some(false) => self.open_file(rename.to, cx),
            None => {}
        }
    }

    /// Multi-item rename like Explorer: the typed name minus extension becomes the stem, and the
    /// items keep their own extensions, named as [`batch_names`] says in display order. Runs as
    /// one operation with a single undo.
    fn commit_batch_rename(
        &mut self,
        dir: &Path,
        renaming: &Renaming,
        typed: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(view) = self.view() else { return };
        let edited_is_file = view
            .iter()
            .find(|e| e.name == renaming.name)
            .is_some_and(|e| !e.is_dir_like());
        let stem = if edited_is_file {
            Path::new(typed)
                .file_stem()
                .map_or_else(|| typed.to_owned(), |s| s.to_string_lossy().into_owned())
        } else {
            typed.to_owned()
        };
        let picked: Vec<(&Arc<str>, String)> = renaming
            .batch
            .iter()
            .filter_map(|name| {
                let entry = view.iter().find(|e| e.name == *name)?;
                let ext = (!entry.is_dir_like())
                    .then(|| Path::new(&**name).extension())
                    .flatten()
                    .map_or_default(|e| format!(".{}", e.to_string_lossy()));
                Some((name, ext))
            })
            .collect();
        let exts: Vec<&str> = picked.iter().map(|(_, ext)| ext.as_str()).collect();
        let listed = view
            .iter()
            .map(|e| e.name.to_lowercase())
            .collect::<std::collections::HashSet<_>>();
        let names = available_batch_names(&stem, &exts, |ix, name| {
            let old = picked[ix].0;
            let next = iris_core::tree::join(iris_core::tree::parent(old), name);
            !iris_core::tree::leaf(old).eq_ignore_ascii_case(name)
                && listed.contains(&next.to_lowercase())
        });
        let items: Vec<(PathBuf, String)> = picked
            .iter()
            .zip(names)
            .filter_map(|((name, _), new_name)| {
                (new_name != iris_core::tree::leaf(name)).then(|| (dir.join(&***name), new_name))
            })
            .collect();
        if items.is_empty() {
            return;
        }
        // Select the new names where the old ones were (nested tree rows stay in their folder).
        let select: Vec<Arc<str>> = items
            .iter()
            .map(|(path, n)| {
                let old = path.strip_prefix(dir).ok().and_then(Path::to_str);
                iris_core::tree::join(old.and_then(iris_core::tree::parent), n)
            })
            .collect();
        self.selection.select_names(select.clone());
        let follow = OpFollowUp {
            dest: Some(dir.to_path_buf()),
            select,
            ..OpFollowUp::default()
        };
        self.run_op(FileOp::RenameMany { items }, follow, cx);
    }

    pub(super) fn new_folder(&mut self, _: &NewFolder, _: &mut Window, cx: &mut Context<Self>) {
        self.create_new(NewItem::Folder, None, cx);
    }

    /// Creates a new folder or file in the folder shown (`row: None`) or in the expanded tree
    /// folder `row`, picking a name not taken there, then starts renaming it once it appears.
    fn create_new(&mut self, kind: NewItem, row: Option<&Arc<str>>, cx: &mut Context<Self>) {
        let Some(shown) = self.current_path().map(Path::to_path_buf) else {
            return;
        };
        let listing = match row {
            None => self.model.as_ref(),
            Some(row) => self.tree_folder(row),
        };
        let Some(listing) = listing else { return };
        let parent = listing.path.clone();
        let Some(reservation) = reserve_new_name(&parent, kind, &listing.entries) else {
            self.error = Some(t!("fail.why_name_taken").into_owned());
            cx.notify();
            return;
        };
        self.start_create(kind, parent, shown, row, reservation, cx);
    }

    fn start_create(
        &mut self,
        kind: NewItem,
        parent: PathBuf,
        shown: PathBuf,
        row: Option<&Arc<str>>,
        reservation: Reservation,
        cx: &mut Context<Self>,
    ) {
        let name = reservation.name().to_owned();
        // Nested tree rows are named by their path relative to the folder shown.
        let name_arc = iris_core::tree::join(row.map(|r| &**r), &name);
        let follow = OpFollowUp {
            dest: Some(shown),
            select: vec![Arc::clone(&name_arc)],
            reservation: Some(reservation),
            create_focus: Some(self.awaited.request_create_focus()),
            rename: Some((name_arc, kind == NewItem::File)),
            ..OpFollowUp::default()
        };
        let op = match kind {
            NewItem::Folder => FileOp::NewFolder { parent, name },
            NewItem::TextFile | NewItem::File => FileOp::NewFile { parent, name },
        };
        self.run_op(op, follow, cx);
    }

    /// Empty ShellNew documents use the same Windows job as the keyboard command,
    /// keeping the registered stem and extension instead of the generic text name.
    pub(super) fn new_shell_document(
        &mut self,
        dir: PathBuf,
        item: &crate::shell::ShellNewItem,
        cx: &mut Context<Self>,
    ) {
        let Ok(slot) = crate::platform::sys::reserve_shell_new(&dir, item, &t!("menu.new")) else {
            self.error = Some(t!("fail.why_name_taken").into_owned());
            cx.notify();
            return;
        };
        self.start_create(NewItem::TextFile, dir.clone(), dir, None, slot, cx);
    }

    /// "New folder…" / "New file…" on a folder item: creates it inside that folder. In the tree
    /// the folder opens in place and the new row is renamed there; elsewhere the folder is opened
    /// first, like Explorer's new items. Waits for the folder's listing so the name is free.
    pub(super) fn new_item_in(&mut self, kind: NewItem, dir: &Path, cx: &mut Context<Self>) {
        // A server's shares are only listed (see `changes_share_list`).
        if iris_core::net::bare_server(dir).is_some() {
            return;
        }
        let Some(shown) = self.current_path().map(Path::to_path_buf) else {
            return;
        };
        let row: Option<Arc<str>> = dir
            .strip_prefix(&shown)
            .ok()
            .and_then(Path::to_str)
            .filter(|rel| !rel.is_empty())
            .map(Arc::from);
        if self.tree_active()
            && let Some(row) = row
            && self.tree_open_row(&row, cx)
        {
            self.awaited.create = Some(PendingCreate {
                kind,
                dir: dir.to_path_buf(),
                row: Some(row),
            });
        } else if dir == shown {
            self.create_new(kind, None, cx);
            return;
        } else if self.keeps_folder() {
            // A pinned tab keeps its folder: the item is made in a tab on `dir` instead.
            let dir = iris_core::remote::canonical(dir.to_path_buf());
            cx.emit(super::ExplorerEvent::LockedNewItem { dir, kind });
            return;
        } else {
            let dir = iris_core::remote::canonical(dir.to_path_buf());
            self.navigate(dir.clone(), iris_core::NavKind::New, cx);
            self.awaited.create = Some(PendingCreate {
                kind,
                dir,
                row: None,
            });
        }
        self.poll_pending_create(cx);
    }

    /// Makes a new item in `dir` once this pane shows it listed (a pinned tab asked a tab on
    /// `dir` to make it, see [`super::ExplorerEvent::LockedNewItem`]).
    pub(crate) fn create_on_arrival(
        &mut self,
        kind: NewItem,
        dir: PathBuf,
        cx: &mut Context<Self>,
    ) {
        if !self
            .display_path()
            .is_some_and(|here| super::same_folder(here, &dir))
        {
            return;
        }
        let dir = self.display_path().map_or(dir, Path::to_path_buf);
        self.awaited.create = Some(PendingCreate {
            kind,
            dir,
            row: None,
        });
        self.poll_pending_create(cx);
    }

    /// Runs a [`PendingCreate`] once its folder is listed; drops it if the folder went away
    /// (collapsed, failed to open, navigated elsewhere).
    pub(super) fn poll_pending_create(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.awaited.create.as_ref() else {
            return;
        };
        let ready = match &pending.row {
            Some(row) => self.tree_folder(row).map(|m| m.complete),
            None if self.pending.is_some() => Some(false),
            None => self
                .model
                .as_ref()
                .filter(|m| m.path == pending.dir)
                .map(|m| m.complete),
        };
        match ready {
            Some(false) => {}
            None => self.awaited.create = None,
            Some(true) => {
                if let Some(pending) = self.awaited.create.take() {
                    self.create_new(pending.kind, pending.row.as_ref(), cx);
                }
            }
        }
    }

    /// "Move to new folder": creates a folder here, moves the selection into it, then starts
    /// renaming it.
    /// Both steps run in order on one background thread. Ctrl+Z undoes the move and leaves the
    /// empty folder.
    pub(super) fn move_into_new_folder(&mut self, cx: &mut Context<Self>) {
        if self.search.mode {
            return;
        }
        let Some(model) = &self.model else { return };
        let sources: Vec<PathBuf> = self
            .selected_targets()
            .into_iter()
            .map(|(p, _)| p)
            .collect();
        if sources.is_empty() {
            return;
        }
        let parent = model.path.clone();
        let Some(mut reservation) = reserve_new_name(&parent, NewItem::Folder, &model.entries)
        else {
            self.error = Some(t!("fail.why_name_taken").into_owned());
            cx.notify();
            return;
        };
        let mut create = FileOp::NewFolder {
            parent: parent.clone(),
            name: reservation.name().to_owned(),
        };
        let mut mv = FileOp::Move {
            sources,
            dest: parent.join(reservation.name()),
        };
        let env = self.job_env(false, cx);
        let tx = self.events_tx.clone();
        self.running.start();
        self.notice.text = None;
        let (job, progress) = self.track_op(mv.verb(), mv.subject(), mv.listed(), cx);
        let focus = self.awaited.request_create_focus();
        spawn_thread("move-to-new-folder", move || {
            let _index_yield = crate::global_search::pace::Transfer::begin();
            let (created, record, ..) =
                env.run_reserved(&mut create, &progress, Some(&mut reservation));
            let leaf = created_item_leaf(&parent, reservation.name(), record.as_ref());
            let Some(leaf) = leaf.filter(|_| matches!(created, Ok(OpOutcome::Done))) else {
                let _ = tx.send(AppEvent::OpFinished {
                    verb: create.verb(),
                    result: match created {
                        Ok(OpOutcome::Done) => Err(ShellError::Unsupported),
                        other => other,
                    },
                    follow: Box::new(OpFollowUp {
                        job,
                        ..OpFollowUp::default()
                    }),
                });
                return;
            };
            if let FileOp::Move { dest, .. } = &mut mv {
                *dest = parent.join(leaf);
            }
            let actual: Arc<str> = Arc::from(leaf);
            let follow = OpFollowUp {
                dest: Some(parent),
                select: vec![Arc::clone(&actual)],
                rename: Some((actual, false)),
                create_focus: Some(focus),
                reservation: Some(reservation),
                ..OpFollowUp::default()
            };
            let (result, undo, _, _, lossy) = env.run(&mv, &progress);
            let _ = tx.send(AppEvent::OpFinished {
                verb: mv.verb(),
                result,
                follow: Box::new(OpFollowUp {
                    created: copied_items(undo.as_ref()),
                    undo,
                    job,
                    op: Some(Box::new(mv)),
                    lossy,
                    ..follow
                }),
            });
        });
        cx.notify();
    }

    /// "New text document": picks a unique name like new folder, then renames it with only the stem
    /// selected.
    pub(super) fn new_text_file(&mut self, cx: &mut Context<Self>) {
        self.create_new(NewItem::TextFile, None, cx);
    }

    /// Publish the confirmed item before waiting for the watcher's batch.
    /// The watcher supplies timestamps and attributes by replacing this same
    /// row. Never replace a real entry if its notification arrived first.
    fn show_created_item(&mut self, follow: &mut OpFollowUp, cx: &mut Context<Self>) {
        use iris_core::EntryKind;
        let Some((target, fresh)) = follow.rename.as_ref() else {
            return;
        };
        let (parent, name, kind) = match follow.op.as_deref() {
            Some(FileOp::NewFolder { parent, name }) => (parent, name.as_str(), EntryKind::Dir),
            Some(FileOp::NewFile { parent, name }) => (parent, name.as_str(), EntryKind::File),
            // ShellNew reports the file through for_shell_new, without a FileOp.
            None => {
                let Some(parent) = &follow.dest else { return };
                (parent, target.as_ref(), EntryKind::File)
            }
            _ => return,
        };
        if self
            .pending
            .as_ref()
            .is_some_and(|nav| nav.kind != iris_core::NavKind::Refresh)
        {
            follow.rename = None;
            follow.select.clear();
            return;
        }
        let row = iris_core::tree::parent(target);
        let listing = match row {
            Some(row) => self.tree_folder(row),
            None => self.model.as_ref(),
        };
        let Some(listing) = listing.filter(|m| m.path == *parent) else {
            // The tree row may have been collapsed while Windows was working.
            follow.rename = None;
            follow.select.clear();
            return;
        };
        let Some(leaf) = created_item_leaf(parent, name, follow.undo.as_ref()) else {
            return;
        };
        let actual = iris_core::tree::join(row, leaf);
        if listing.index_of(leaf).is_none() {
            let delta = iris_core::Delta {
                upserts: vec![iris_core::Entry::new(leaf, kind, 0, None, 0)],
                removed: Vec::new(),
            };
            if let Some(row) = row {
                self.apply_created_tree_item(row, delta, cx);
            } else {
                self.apply_folder_delta(listing.generation, delta, cx);
            }
        }
        follow.select = vec![Arc::clone(&actual)];
        follow.rename = Some((actual, *fresh));
    }

    /// Starts renaming the new folder once it appears. Checked during render because moving focus
    /// needs a Window.
    pub(super) fn poll_pending_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.poll_rename_after_compress(window, cx);
        let Some((name, fresh)) = self.awaited.rename_when_appears.clone() else {
            return;
        };
        if self
            .view()
            .is_some_and(|v| v.iter().any(|e| e.name == name))
        {
            self.awaited.rename_when_appears = None;
            self.start_rename_as(name, fresh, window, cx);
        }
    }

    /// A new archive from "Compress" is listed: it is already selected, and is renamed too, but
    /// only while this list still has the keyboard and nothing else was selected meanwhile. Focus
    /// is never taken from a text field, another pane, the sidebar or the tab strip.
    fn poll_rename_after_compress(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.awaited.rename_after_compress.clone() else {
            return;
        };
        if !self
            .view()
            .is_some_and(|v| v.iter().any(|e| e.name == name))
        {
            return;
        }
        self.awaited.rename_after_compress = None;
        if self.selection.len() == 1
            && self.selection.contains(&name)
            && self.list_focus.is_focused(window)
        {
            self.start_rename(name, window, cx);
        }
    }

    // ───────────────────────── Undo ─────────────────────────

    /// Ctrl+Z: undoes the last file operation from any tab. Restored items in the current folder
    /// get selected.
    pub(super) fn undo_file_op(&mut self, _: &UndoFileOp, _: &mut Window, cx: &mut Context<Self>) {
        let last = UndoHistory::last(cx).map(|e| e.id);
        self.undo_by_id(last, cx);
    }

    /// Ctrl+Y / Ctrl+Shift+Z: redoes the last undone file operation.
    pub(super) fn redo_file_op(&mut self, _: &RedoFileOp, _: &mut Window, cx: &mut Context<Self>) {
        let last = RedoStack::last(cx).map(|e| e.id);
        self.redo_by_id(last, cx);
    }

    /// "Redo" in the progress center: redoes that undone operation, the same way Ctrl+Y does.
    pub(crate) fn redo_op(&mut self, id: u64, cx: &mut Context<Self>) {
        self.redo_by_id(Some(id), cx);
    }

    fn redo_by_id(&mut self, id: Option<u64>, cx: &mut Context<Self>) {
        let Some(entry) = id.and_then(|id| RedoStack::take(cx, id)) else {
            self.notice.text = Some(t!("redo.nothing").into_owned());
            cx.notify();
            return;
        };
        // Select what the redo leaves here: the new name of a rename, a new folder.
        let (dest, select): (Option<PathBuf>, Vec<Arc<str>>) = match &entry.op {
            FileOp::Rename { path, new_name } => (
                path.parent().map(Path::to_path_buf),
                vec![Arc::from(new_name.as_str())],
            ),
            FileOp::NewFolder { parent, name } | FileOp::NewFile { parent, name } => {
                (Some(parent.clone()), vec![Arc::from(name.as_str())])
            }
            _ => (None, Vec::new()),
        };
        let follow = OpFollowUp {
            dest,
            select,
            redone: Some(entry.verb),
            ..OpFollowUp::default()
        };
        self.run_op(entry.op, follow, cx);
    }

    /// "Undo" on a notice or in the progress center: undoes that operation (if it still can be),
    /// the same way Ctrl+Z does.
    pub(crate) fn undo_op(&mut self, id: u64, cx: &mut Context<Self>) {
        self.undo_by_id(Some(id), cx);
    }

    fn undo_by_id(&mut self, id: Option<u64>, cx: &mut Context<Self>) {
        if let Some(verb) = id.and_then(|id| UndoHistory::blocked_verb(cx, id)) {
            self.notice.text = Some(if verb == "op.extract" {
                t!("undo.extract_blocked").into_owned()
            } else {
                t!("undo.create_blocked").into_owned()
            });
            cx.notify();
            return;
        }
        let Some(entry) = id.and_then(|id| UndoHistory::take(cx, id)) else {
            self.notice.text = Some(t!("undo.nothing").into_owned());
            cx.notify();
            return;
        };
        let select: Vec<Arc<str>> = match &entry.undo {
            Undo::PutBack(items) => items.iter().map(|i| Arc::from(i.name.as_str())).collect(),
            Undo::Remove(_) => Vec::new(),
        };
        let restored = match &entry.undo {
            Undo::PutBack(items) if entry.verb == "op.recycle" => items
                .iter()
                .map(|item| item.parent.join(&item.name))
                .collect(),
            _ => Vec::new(),
        };
        let follow = OpFollowUp {
            dest: entry.undo.target_dir().map(Path::to_path_buf),
            select,
            restored,
            redo: entry.redo.clone().map(|op| Box::new((entry.verb, op))),
            renamed_back: renames_undone(&entry.undo),
            undoing: Some((entry.id, entry.verb)),
            undone_in: undone_in(&entry.undo),
            ..OpFollowUp::default()
        };
        let env = self.job_env(false, cx);
        let tx = self.events_tx.clone();
        self.running.start();
        self.notice.text = None;
        // Progress center shows "Undo <name> and N more".
        let (job, progress) = self.track_op("op.undo", undo_subject(&entry.undo), true, cx);
        let follow = OpFollowUp { job, ..follow };
        spawn_thread("undo", move || {
            let result = env.undo(&entry, &progress);
            if matches!(entry.undo, Undo::PutBack(_)) {
                let _ = tx.send(AppEvent::RecycleListChanged);
            }
            let _ = tx.send(AppEvent::OpFinished {
                verb: "op.undo",
                result,
                follow: Box::new(follow),
            });
        });
        cx.notify();
    }

    // ───────────────────────── Execution and results ─────────────────────────

    /// Starts tracking an operation's progress (drawn by Iris instead of the Windows progress
    /// dialog).
    /// The background thread writes counts into the returned handle. `listed` adds it to the
    /// progress
    /// center and returns its id; `verb` is a locale key; `subject` is the first name and item
    /// count.
    fn track_op(
        &mut self,
        verb: &'static str,
        subject: Option<(String, usize)>,
        listed: bool,
        cx: &mut Context<Self>,
    ) -> (Option<u64>, Arc<crate::shell::OpProgress>) {
        let (job, progress) = if listed {
            let (id, progress) = crate::op_center::OpCenter::begin(cx, verb, subject);
            (Some(id), progress)
        } else {
            (None, Arc::new(crate::shell::OpProgress::default()))
        };
        // Snapshot the choice before the worker starts, including the mkdir
        // phase of "Move to new folder" and any name-collision retries.
        if !crate::settings::SettingsStore::global(cx)
            .read(cx)
            .settings
            .fast_create
        {
            let _ = progress.windows_create.set(());
        }
        self.running.track(job, &progress, verb);
        (job, progress)
    }

    /// The error toast for a failed operation, with Retry (also in the operation center) when
    /// trying again can help. Items refused for lack of permission, where that permission can be
    /// asked for, are asked about instead (#586): on the operation's card (a copy, move or delete,
    /// listed in the operation center) or in a dialog (a rename or a new item); the toast reports
    /// only what else failed, if anything did.
    fn show_op_failure(
        &mut self,
        verb: &'static str,
        error: &ShellError,
        op: Option<&FileOp>,
        job: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        // Nothing new to show: don't jump to the cursor later, when something else changes.
        self.scroll_to_cursor = None;
        // The toast gives a summary in the user's words; the log keeps every item and the
        // system's text for it.
        if let ShellError::Items { failed } | ShellError::Stopped { failed, .. } = error {
            for f in failed {
                log::warn!(
                    "{verb} failed: {} ({:?}): {}",
                    f.path.display(),
                    f.reason,
                    f.detail
                );
            }
        }
        // The job keeps every item that failed, whatever the toast goes on to report.
        let list = crate::shell::failure_list(error);
        if let (Some(job), Some(list)) = (job, list.clone()) {
            crate::op_center::OpCenter::set_failures(cx, job, list);
        }
        let elevate = op
            .and_then(|op| super::elevate::elevation_of(op, error))
            .filter(|op| self.services.shell.can_elevate(&op_paths(op)));
        let rest;
        let (error, list) = match elevate {
            Some(elevate) => {
                let pane = cx.entity_id();
                match (job, op) {
                    (Some(job), Some(op)) => {
                        let done = crate::op_center::item_count(op)
                            .saturating_sub(super::elevate::failed_items(op, error));
                        let parts = super::elevate::refused_parts(&elevate, error);
                        crate::op_center::OpCenter::ask_admin(cx, job, elevate, done, parts, pane);
                    }
                    _ => self.admin_ask = Some(elevate),
                }
                // Permission is all it lacked: nothing else to report.
                let Some(other) = super::elevate::other_failures(error) else {
                    return;
                };
                rest = other;
                (&rest, crate::shell::failure_list(&rest))
            }
            None => (error, list),
        };
        let retry = op.and_then(|op| retry_of(op, error));
        if let (Some(job), Some(op)) = (job, retry.clone()) {
            crate::op_center::OpCenter::set_retry(cx, job, op);
        }
        let summary = match (error, op) {
            (
                ShellError::Items { failed },
                Some(
                    FileOp::Delete { paths: roots, .. }
                    | FileOp::Copy { sources: roots, .. }
                    | FileOp::Move { sources: roots, .. },
                ),
            ) => crate::shell::items_failed_in(failed, roots),
            _ => error.to_string(),
        };
        let text = t!("ops.failed", op = t!(verb), error = summary).into_owned();
        self.error_failures = list.map(|list| (text.clone(), list));
        self.error = Some(text);
        self.error_action = retry.map(|op| super::ErrorAction::RetryOp(Box::new(op)));
        // The toast takes the keyboard if the list has it (`ErrorKeys`, #795).
        self.error_keys.take();
    }

    /// Runs a failed operation again on the items that failed (the error toast's and the
    /// operation center's Retry). Permanent deletes were confirmed the first time.
    pub(crate) fn retry_op(&mut self, op: FileOp, cx: &mut Context<Self>) {
        self.error = None;
        self.error_action = None;
        let announce = match &op {
            FileOp::Delete {
                paths,
                recycle: true,
            } => Some(Announce::Recycled(paths.len())),
            _ => None,
        };
        let follow = OpFollowUp {
            dest: self.current_path().map(PathBuf::from),
            announce,
            ..OpFollowUp::default()
        };
        self.run_op(op, follow, cx);
    }

    /// Runs an operation as administrator (#586): a copy or move settles its name conflicts with
    /// the user first, on the job's thread (`conflicts.rs`); the system's permission prompt is its
    /// only window, and there is nothing to undo (see `Shell::file_op_elevated`). `job` is the
    /// card's job, which runs again with this progress handle; without one (a rename or a new
    /// item, from its dialog) it isn't listed in the operation center: the dialog shows the wait.
    /// `answers` are the job's answers about names taken, which it doesn't ask about again.
    pub(super) fn run_elevated(
        &mut self,
        op: FileOp,
        job: Option<(u64, Arc<crate::shell::OpProgress>)>,
        answers: super::Answers,
        parts: Vec<FileOp>,
        cx: &mut Context<Self>,
    ) {
        let env = self.job_env(false, cx);
        let tx = self.events_tx.clone();
        self.running.start();
        self.notice.text = None;
        let verb = op.verb();
        let (job, progress) = match job {
            Some((id, progress)) => {
                self.running.track(Some(id), &progress, verb);
                (Some(id), progress)
            }
            None => self.track_op(verb, op.subject(), false, cx),
        };
        let dest = match &op {
            FileOp::Copy { dest, .. } | FileOp::Move { dest, .. } => Some(dest.clone()),
            _ => None,
        };
        // A renamed or new item is selected once it is there, as after any rename.
        let select = match &op {
            FileOp::Rename { new_name, .. } => vec![Arc::from(new_name.as_str())],
            FileOp::NewFolder { name, .. } | FileOp::NewFile { name, .. } => {
                vec![Arc::from(name.as_str())]
            }
            _ => Vec::new(),
        };
        let follow = OpFollowUp {
            dest: self.current_path().map(PathBuf::from),
            select,
            elevated: true,
            ..OpFollowUp::default()
        };
        spawn_thread("file-op-elevated", move || {
            let _index_yield = crate::global_search::pace::Transfer::begin();
            note_transfer(&op, &progress);
            let listening = super::bin_ask::listen(&op, &progress, &tx, &env.fs);
            let (result, landed) = env.run_elevated(&op, &parts, &progress, &answers);
            let (follow, op) = follow.after_bin_ask(op, listening.answered(), &progress);
            let refused = progress.refused.load(std::sync::atomic::Ordering::Relaxed);
            let _ = tx.send(AppEvent::OpFinished {
                verb,
                result,
                follow: Box::new(OpFollowUp {
                    job,
                    arrive: dest.zip(landed),
                    op: Some(Box::new(op)),
                    refused,
                    ..follow
                }),
            });
        });
        cx.notify();
    }

    /// "Copy without them": runs the items kept back for properties the destination can't keep
    /// again, without those properties, into the same places. Recorded for Ctrl+Z like any
    /// operation.
    pub(super) fn run_without_properties(&mut self, ask: PropertiesAsk, cx: &mut Context<Self>) {
        use iris_core::path::key as path_key;
        let PropertiesAsk { rerun, dest, .. } = ask;
        let env = self.job_env(false, cx);
        let tx = self.events_tx.clone();
        self.running.start();
        self.notice.text = None;
        let verb = rerun.op.verb();
        let (job, progress) = self.track_op(verb, rerun.op.subject(), true, cx);
        // What redoes it: the same operation, when every item went straight into the
        // destination under its own name (then it reads as one).
        let plain = match &rerun.op {
            FileOp::Copy { dest: into, .. } | FileOp::Move { dest: into, .. } => {
                let into = path_key(into);
                rerun
                    .items
                    .iter()
                    .all(|i| i.landing == Landing::Free && path_key(&i.folder) == into)
            }
            _ => false,
        };
        let follow = OpFollowUp {
            dest,
            ..OpFollowUp::default()
        };
        spawn_thread("file-op-without-properties", move || {
            let _index_yield = crate::global_search::pace::Transfer::begin();
            let (result, undo) = env.run_settled(&rerun, &progress);
            let _ = tx.send(AppEvent::OpFinished {
                verb,
                result,
                follow: Box::new(OpFollowUp {
                    created: copied_items(undo.as_ref()),
                    undo,
                    job,
                    op: plain.then(|| Box::new(rerun.op)),
                    ..follow
                }),
            });
        });
        cx.notify();
    }

    /// "Skip": the items kept back for properties the destination can't keep stay out, reported
    /// like any other item the operation couldn't do.
    /// Skip: the items kept back are left out, as the user chose. Said by a notice, not reported as
    /// a failure (the operation's other failures were reported when it finished).
    pub(super) fn skip_without_properties(
        &mut self,
        failed: &[crate::shell::ItemFailure],
        cx: &mut Context<Self>,
    ) {
        let names: Vec<String> = failed
            .iter()
            .map(|f| super::confirm::item_name(&f.path))
            .collect();
        let text = match names.as_slice() {
            [] => return,
            [one] => t!("ops.lossy_skipped_one", name = one.as_str()),
            many => t!(
                "ops.lossy_skipped_many",
                count = iris_core::format::format_count(many.len()),
                names = super::confirm::some_names(many)
            ),
        };
        self.notice.text = Some(text.into_owned());
        cx.notify();
    }

    #[cfg(feature = "plugins")]
    pub(crate) fn plugin_files_selected(&self, paths: &[PathBuf]) -> bool {
        if self.search.mode || paths.is_empty() || self.selection.len() != paths.len() {
            return false;
        }
        let mut names = HashSet::with_capacity(paths.len());
        for path in paths {
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                return false;
            };
            if path.parent() != self.current_path()
                || !self.selection.contains(name)
                || !names.insert(name)
            {
                return false;
            }
        }
        self.view().is_some_and(|view| {
            for entry in view
                .iter()
                .filter(|entry| entry.kind == iris_core::EntryKind::File)
            {
                names.remove(entry.name.as_ref());
                if names.is_empty() {
                    return true;
                }
            }
            false
        })
    }

    #[cfg(feature = "plugins")]
    pub(crate) fn run_plugin_file_op(
        &mut self,
        op: FileOp,
        report: crate::plugins::file_operations::Completion,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        if self.confirm_dialog.is_open()
            || crate::plugins::ui::is_open(window.window_handle().window_id(), cx)
        {
            return Err("file_context_changed");
        }
        let follow = OpFollowUp {
            plugin: Some(report),
            ..OpFollowUp::default()
        };
        if crate::settings::SettingsStore::global(cx)
            .read(cx)
            .settings
            .warn_extension_change
        {
            match &op {
                FileOp::Rename { path, new_name } if extension_changes(path, new_name) => {
                    self.ask_extension_change(path.clone(), new_name.clone(), follow, window, cx);
                    return Ok(());
                }
                FileOp::RenameMany { items }
                    if items
                        .iter()
                        .any(|(path, name)| extension_changes(path, name)) =>
                {
                    self.ask(
                        t!("confirm.ext_title").into_owned(),
                        t!("confirm.ext_batch").into_owned(),
                        t!("confirm.ext_ok").into_owned(),
                        false,
                        super::confirm::ConfirmAction::Op(op, follow),
                        window,
                        cx,
                    );
                    return Ok(());
                }
                _ => {}
            }
        }
        self.run_op(op, follow, cx);
        Ok(())
    }

    pub(crate) fn run_op(
        &mut self,
        mut op: FileOp,
        mut follow: OpFollowUp,
        cx: &mut Context<Self>,
    ) {
        #[cfg(feature = "plugins")]
        if let Some(plugin) = &follow.plugin {
            if !plugin.allowed(cx) {
                return;
            }
            let current = match &op {
                FileOp::Rename { path, .. } => {
                    self.plugin_files_selected(std::slice::from_ref(path))
                }
                FileOp::RenameMany { items } => self.plugin_files_selected(
                    &items
                        .iter()
                        .map(|(path, _)| path.clone())
                        .collect::<Vec<_>>(),
                ),
                _ => true,
            };
            if !current {
                plugin.cancelled(cx);
                return;
            }
        }
        if let FileOp::Delete { paths, .. } = &op {
            self.look_delete_started(paths);
        }
        let env = self.job_env(false, cx);
        let tx = self.events_tx.clone();
        self.running.start();
        self.notice.text = None;
        #[cfg(feature = "plugins")]
        let batch = follow
            .plugin
            .as_ref()
            .filter(|report| report.tracks_items());
        #[cfg(feature = "plugins")]
        let subject = op.subject().or_else(|| batch.and_then(Completion::subject));
        #[cfg(not(feature = "plugins"))]
        let subject = op.subject();
        #[cfg(feature = "plugins")]
        let listed = op.listed() || batch.is_some();
        #[cfg(not(feature = "plugins"))]
        let listed = op.listed();
        let (job, progress) = self.track_op(op.verb(), subject, listed, cx);
        #[cfg(feature = "plugins")]
        if follow.plugin.is_some() {
            progress.item_results.get_or_init(Default::default);
        }
        spawn_thread("file-op", move || {
            let listening = super::bin_ask::listen(&op, &progress, &tx, &env.fs);
            let _index_yield = crate::global_search::pace::Transfer::begin();
            #[cfg(feature = "plugins")]
            let (result, undo, _, _, lossy) = if let Some(plugin) = &follow.plugin {
                plugin.execute(&op, &progress, |commit| {
                    env.run_job(&op, &progress, |settled| {
                        commit
                            .transfer(plugin, settled, &progress)
                            .unwrap_or_else(|| {
                                env.shell.file_op_settled(settled, env.owner, &progress)
                            })
                    })
                })
            } else {
                env.run_reserved(&mut op, &progress, follow.reservation.as_mut())
            };
            #[cfg(not(feature = "plugins"))]
            let (result, undo, _, _, lossy) =
                env.run_reserved(&mut op, &progress, follow.reservation.as_mut());
            let (mut follow, op) = follow.after_bin_ask(op, listening.answered(), &progress);
            follow.shell_delete = if progress.shell_delete_sent.load(Ordering::Acquire) {
                ShellDelete::Sent
            } else {
                ShellDelete::NotSent
            };
            if matches!(progress.remote_leaf.get(), Some(None)) {
                follow.select.clear();
                follow.rename = None;
                follow.announce = Some(Announce::FtpStored);
            }
            let _ = tx.send(AppEvent::OpFinished {
                verb: op.verb(),
                result,
                follow: Box::new(OpFollowUp {
                    created: removal_proof(&op, undo.as_ref(), &progress),
                    undo,
                    job,
                    op: Some(Box::new(op)),
                    lossy,
                    announce: follow.announce.filter(|_| {
                        !progress.deleted_for_good.load(Ordering::Relaxed)
                            && follow.shell_delete == ShellDelete::NotSent
                    }),
                    ..follow
                }),
            });
        });
        cx.notify();
    }

    /// Selects items that just arrived in this folder (a copy or move from either pane), like a
    /// paste does, and scrolls to them. Names not listed yet are picked up when they appear.
    pub(crate) fn select_arrived(&mut self, names: Vec<Arc<str>>, cx: &mut Context<Self>) {
        self.selection = Selection::default();
        self.selection.select_names(names);
        self.scroll_to_cursor = Some(ScrollStrategy::Nearest);
        self.resolve_cursor();
        cx.notify();
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one place that settles every finished operation, outcome by outcome"
    )]
    pub(super) fn handle_op_finished(
        &mut self,
        verb: &'static str,
        result: Result<OpOutcome, crate::shell::ShellError>,
        mut follow: OpFollowUp,
        cx: &mut Context<Self>,
    ) {
        let purge = follow.take_purge(&result);
        self.running.finish(follow.job);
        if follow.refused {
            match follow.job {
                Some(id) => crate::op_center::OpCenter::admin_refused(cx, id),
                None => self.admin_dialog_answered(true),
            }
            cx.notify();
            return;
        }
        if follow.elevated && follow.job.is_none() {
            self.admin_dialog_answered(false);
        }
        if matches!(
            follow.op.as_deref(),
            Some(FileOp::Delete { recycle: true, .. })
        ) {
            crate::recycle_bin::RecycleCatalog::refresh_if_present(
                std::sync::Arc::clone(&self.services.shell),
                cx,
            );
            crate::recycle_bin::notify_changed(cx);
        }
        let mut changed = std::collections::HashSet::new();
        if let Some(op) = follow.op.as_deref() {
            match op {
                FileOp::Copy { dest, .. } | FileOp::Move { dest, .. } => {
                    changed.insert(dest.clone());
                }
                FileOp::NewFolder { parent, .. } | FileOp::NewFile { parent, .. } => {
                    changed.insert(parent.clone());
                }
                _ => {}
            }
            if !matches!(op, FileOp::Copy { .. }) {
                changed.extend(
                    op_paths(op)
                        .iter()
                        .filter_map(|p| p.parent().map(Path::to_path_buf)),
                );
            }
        }
        changed.extend(follow.undone_in.iter().cloned());
        // Drops into a closed subfolder do not have a watcher inside the destination.
        // Version only the affected covers, including the source of a move or undo.
        if !changed.is_empty() {
            self.media.update(cx, |media, cx| {
                for path in &changed {
                    media.folder_preview_changed(path, cx);
                }
            });
        }
        super::sizes::outdate(changed.into_iter(), cx);
        // Delete, copy and move change free space, so refresh the sidebar capacity bars.
        self.refresh_disk_space();
        // Shelf items may have been moved or deleted.
        self.recheck_shelf(cx);
        if let Some(id) = follow.job {
            if let Some(subject) = follow.subject.clone() {
                crate::op_center::OpCenter::set_subject(cx, id, subject);
            }
            let nothing_fit = purge.is_some()
                && follow
                    .op
                    .as_deref()
                    .is_some_and(|op| crate::op_center::item_count(op) == 0);
            if nothing_fit {
                // It only asked: the permanent delete has a row of its own.
                crate::op_center::OpCenter::forget(cx, id);
            } else {
                crate::op_center::OpCenter::finish(cx, id, verb, &result);
            }
        }
        let here = follow.dest.is_none() || follow.dest.as_deref() == self.current_path();
        if here && matches!(result, Ok(OpOutcome::Done)) {
            self.show_created_item(&mut follow, cx);
            // Publish every result, but never replace an active edit or let
            // an older request steal the most recent creation's focus.
            if follow.rename.is_some()
                && (self.renaming.is_some()
                    || follow.create_focus.as_ref().is_some_and(|request| {
                        !self
                            .awaited
                            .latest_create
                            .as_ref()
                            .is_some_and(|last| Arc::ptr_eq(last, request))
                    }))
            {
                follow.rename = None;
                follow.select.clear();
            }
        }
        // Record whatever completed, even on cancel, so Ctrl+Z can undo it.
        let redo = follow
            .op
            .as_ref()
            .zip(follow.undo.as_ref())
            .and_then(|(op, undo)| crate::shell::redo_of(op, undo));
        let undo_id = follow.undo.clone().map(|undo| {
            UndoHistory::push(
                cx,
                verb,
                undo,
                redo,
                follow.redone.is_none(),
                follow.created.take(),
            )
        });
        if let (Some(job), Some(undo)) = (follow.job, undo_id) {
            crate::op_center::OpCenter::set_undo(cx, job, undo);
        }
        #[cfg(feature = "plugins")]
        if let Some(plugin) = &follow.plugin {
            plugin.finish(undo_id.is_some(), cx);
        }
        if let (
            Some((id, verb)),
            Err(ShellError::ChangedSince { .. } | ShellError::CreationChanged),
        ) = (follow.undoing, &result)
        {
            UndoHistory::block(cx, id, verb);
        }
        // Undone completely: Ctrl+Y can redo it.
        if let (Some(redo), Ok(OpOutcome::Done)) = (follow.redo.clone(), &result) {
            let (original, op) = *redo;
            let redo_id = RedoStack::push(cx, original, op);
            if let Some(job) = follow.job {
                crate::op_center::OpCenter::set_redo(cx, job, redo_id);
            }
        }
        if let (Some(announce), Ok(OpOutcome::Done)) = (follow.announce, &result) {
            let text = announce.text();
            self.notice.undo = undo_id.map(|id| (text.clone(), id));
            self.notice.text = Some(text);
        }
        self.finish_rename_in_flight(
            follow.op.as_deref(),
            matches!(result, Ok(OpOutcome::Done)),
            cx,
        );
        // Tabs on a renamed folder, in any window, and the favorites go on to its new path.
        let renamed = match follow.op.as_deref() {
            Some(op) => renamed_paths(op, follow.undo.as_ref(), &result),
            None => renamed_back(follow.renamed_back, &result),
        };
        if let [(from, to)] = renamed.as_slice() {
            self.rename_search_hit(from, to, cx);
            crate::global_search::GlobalSearch::note_rename(from, to, cx);
        }
        if !renamed.is_empty() {
            // Later: this pane is one of those that may follow.
            cx.defer(move |cx| crate::workspace::follow_own_renames(&renamed, cx));
        }
        let missing_restored =
            if matches!(result, Ok(OpOutcome::Done)) && !follow.restored.is_empty() {
                self.look_paths_restored(&follow.restored);
                self.model.as_ref().is_some_and(|model| {
                    follow.restored.iter().any(|path| {
                        path.parent() == Some(model.path.as_path())
                            && path
                                .file_name()
                                .and_then(|name| name.to_str())
                                .is_some_and(|name| model.index_of(name).is_none())
                    })
                })
            } else {
                false
            };
        // Servers and WSL folders send no change notifications (#804): relist to show what the
        // operation changed. An undo may also finish before a restored name reaches this list.
        if let Some(folder) = self
            .current_path()
            .filter(|p| sends_no_changes(p))
            .map(Path::to_path_buf)
        {
            self.reload(cx);
            cx.emit(super::ExplorerEvent::RemoteChanged(folder));
        } else if missing_restored
            || (follow.shell_delete == ShellDelete::Sent && here && !self.search.mode)
        {
            self.reload(cx);
        } else if follow.dest.is_some() && here && matches!(result, Ok(OpOutcome::Done)) {
            self.expect_change_notice(cx);
        }
        if let Some(other) = follow
            .touched
            .clone()
            .filter(|p| sends_no_changes(p) && Some(p.as_path()) != self.current_path())
        {
            cx.emit(super::ExplorerEvent::RemoteChanged(other));
        }
        // The sidebar's tree shows folders that arrived or came back, where no pane's watcher
        // would tell it; also when only some did.
        let arrived_in = follow.arrive.iter().map(|(dir, _)| dir);
        for dir in follow.undone_in.iter().chain(arrived_in) {
            cx.emit(super::ExplorerEvent::FolderRescanned(dir.clone()));
        }
        // Copied or moved items: select them where they landed.
        if let (Ok(OpOutcome::Done), false, Some((dir, names))) =
            (&result, follow.handed_off, follow.arrive)
            && !names.is_empty()
        {
            if self.current_path() == Some(dir.as_path()) {
                self.select_arrived(names, cx);
            } else {
                cx.emit(super::ExplorerEvent::Arrived { dir, names });
            }
        }
        if let Some(op) = follow.op.as_deref() {
            let removed = removed_paths(op, &result);
            if let FileOp::Delete { paths, .. } = op {
                self.look_delete_finished(paths, &removed, cx);
            }
            self.forget_search_hits(&removed, cx);
        }
        let recycled = matches!(
            follow.op.as_deref(),
            Some(FileOp::Delete { recycle: true, .. })
        );
        // What a failure offers to try again: nothing after running as administrator.
        let failed_op = follow.op.as_deref().filter(|_| !follow.elevated);
        #[cfg(feature = "plugins")]
        let failed_op = failed_op.filter(|_| follow.plugin.is_none());
        // A drive can lose its bin after the preflight. Offer only the exact
        // selected paths Windows refused, never a descendant or an access denial.
        let result = match (failed_op, result) {
            (
                Some(FileOp::Delete {
                    paths,
                    recycle: true,
                }),
                Err(ShellError::Items { failed }),
            ) if failed.iter().any(|f| {
                f.reason == iris_core::failure::FailReason::NoRecycleBin && paths.contains(&f.path)
            }) =>
            {
                let (held, rest): (Vec<_>, Vec<_>) = failed.into_iter().partition(|f| {
                    f.reason == iris_core::failure::FailReason::NoRecycleBin
                        && paths.contains(&f.path)
                });
                self.no_bin_asks.push_back((
                    held.into_iter().map(|f| f.path).collect(),
                    OpFollowUp {
                        dest: follow.dest.clone(),
                        deleted: follow.deleted.clone(),
                        ..OpFollowUp::default()
                    },
                ));
                if rest.is_empty() {
                    self.scroll_to_cursor = None;
                    cx.notify();
                    return;
                }
                Err(ShellError::Items { failed: rest })
            }
            (_, other) => other,
        };
        match result {
            // Too big for the Recycle Bin: kept, and Iris asks about deleting them permanently
            // (instead of the error toast); other failures still show theirs.
            Err(ShellError::Items { failed }) if recycled && failed.iter().any(too_big) => {
                let (big, rest): (Vec<_>, Vec<_>) = failed.into_iter().partition(too_big);
                let purge_follow = OpFollowUp {
                    dest: follow.dest.clone(),
                    deleted: follow.deleted.clone(),
                    ..OpFollowUp::default()
                };
                let big = big.into_iter().map(|f| f.path);
                match &mut self.too_big_ask {
                    // Another recycle's are still waiting: ask about all of them at once.
                    Some((waiting, _)) => waiting.extend(big),
                    None => self.too_big_ask = Some((big.collect(), purge_follow)),
                }
                if rest.is_empty() {
                    self.scroll_to_cursor = None;
                } else {
                    let rest = ShellError::Items { failed: rest };
                    self.show_op_failure(verb, &rest, failed_op, follow.job, cx);
                }
            }
            // Properties the destination can't keep: kept back, and Iris asks about going on
            // without them, as File Explorer does (instead of the error toast); other failures
            // still show theirs.
            Err(ShellError::Items { failed })
                if follow
                    .lossy
                    .as_deref()
                    .is_some_and(|rerun| failed.iter().any(|f| reruns(rerun, f))) =>
            {
                let (lost, rest): (Vec<_>, Vec<_>) = failed.into_iter().partition(|f| {
                    follow
                        .lossy
                        .as_deref()
                        .is_some_and(|rerun| reruns(rerun, f))
                });
                if let Some(rerun) = follow.lossy {
                    self.properties_ask.push(PropertiesAsk {
                        rerun: *rerun,
                        failed: lost,
                        dest: follow.dest.clone(),
                    });
                }
                if rest.is_empty() {
                    self.scroll_to_cursor = None;
                } else {
                    let rest = ShellError::Items { failed: rest };
                    self.show_op_failure(verb, &rest, failed_op, follow.job, cx);
                }
            }
            Err(e) => self.show_op_failure(verb, &e, failed_op, follow.job, cx),
            Ok(OpOutcome::Cancelled) => {
                self.scroll_to_cursor = None;
                self.notice.text = Some(t!("ops.cancelled", op = t!(verb)).into_owned());
            }
            Ok(OpOutcome::Done) if here => {
                if !follow.select.is_empty() {
                    self.selection = Selection::default();
                    self.selection.select_names(follow.select);
                    self.scroll_to_cursor = Some(ScrollStrategy::Nearest);
                }
                if let Some(rename) = follow.rename {
                    self.awaited.rename_when_appears = Some(rename);
                }
                if let Some(deleted) = follow.deleted {
                    self.selection.clear();
                    self.awaited.reselect = Some(deleted);
                    self.try_reselect_after_delete();
                }
                self.resolve_cursor();
            }
            Ok(OpOutcome::Done) => {}
        }
        if let Some((paths, follow)) = purge {
            // What was recycled keeps its notice, with Undo.
            let notice = self.notice.text.take();
            let op = FileOp::Delete {
                paths,
                recycle: false,
            };
            self.run_op(op, follow, cx);
            self.notice.text = notice;
        }
        cx.notify();
    }
}

/// Splits `paths` into those whose deletion can go to the Recycle Bin and those Windows would
/// delete permanently, asking `has_bin` once per drive or share instead of once per item. The
/// answer depends only on the path's root, and asking reads drive info and the registry on the
/// UI thread, which for a few thousand selected items was a noticeable wait after Delete. Paths
/// without a root (relative ones) are asked one by one.
fn split_by_recycle_bin(
    paths: Vec<PathBuf>,
    has_bin: impl Fn(&Path) -> bool,
) -> (Vec<PathBuf>, Vec<PathBuf>) {
    // A few drives at most: a list beats hashing.
    let mut roots: Vec<(OsString, bool)> = Vec::new();
    paths.into_iter().partition(|path| {
        let Some(Component::Prefix(prefix)) = path.components().next() else {
            return has_bin(path.as_path());
        };
        let root = prefix.as_os_str();
        if let Some(&(_, bin)) = roots.iter().find(|(r, _)| r.as_os_str() == root) {
            return bin;
        }
        let bin = has_bin(path.as_path());
        roots.push((root.to_os_string(), bin));
        bin
    })
}

/// The folders `undo` puts items back in or takes them out of, each once.
fn undone_in(undo: &Undo) -> Vec<PathBuf> {
    let parent = |path: &Path| path.parent().map(Path::to_path_buf);
    let folders: HashSet<PathBuf> = match undo {
        Undo::PutBack(items) => items
            .iter()
            .flat_map(|i| [Some(i.parent.clone()), parent(Path::new(&i.now))])
            .flatten()
            .collect(),
        Undo::Remove(paths) => paths.iter().filter_map(|p| parent(p)).collect(),
    };
    folders.into_iter().collect()
}

/// First name and item count of an undo, for the progress center title.
/// Publishes the clipboard or command's filenames before a transfer waits on a drive.
fn note_transfer(op: &FileOp, progress: &OpProgress) {
    let (FileOp::Copy { sources, .. } | FileOp::Move { sources, .. }) = op else {
        return;
    };
    progress.transfer_items.get_or_init(|| {
        sources
            .iter()
            .map(|path| {
                path.file_name()
                    .unwrap_or(path.as_os_str())
                    .to_string_lossy()
                    .into_owned()
            })
            .collect()
    });
}

fn undo_subject(undo: &Undo) -> Option<(String, usize)> {
    let first = match undo {
        Undo::PutBack(items) => items.first().map(|i| i.name.clone()),
        Undo::Remove(paths) => paths
            .first()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned()),
    }?;
    Some((first, undo.len()))
}

fn typed_name(renaming: &Renaming, show_extensions: bool, cx: &gpui::App) -> String {
    let mut typed = renaming.input.read(cx).text().to_owned();
    if !show_extensions
        && !renaming.fresh
        && renaming.batch.len() <= 1
        && let Some((stem, ext)) = typed.rsplit_once('.')
        && Path::new(iris_core::tree::leaf(&renaming.name))
            .extension()
            .is_some_and(|old| old.eq_ignore_ascii_case(ext))
        && renaming.is_file
    {
        let end = stem.len();
        typed.replace_range(stem.trim_end_matches(' ').len()..end, "");
    }
    typed
}

/// The names a rename of several items gives them, for `stem` and their extensions (with the
/// dot; none for a folder), as File Explorer names them (#1173): all `stem` when no two share an
/// extension, since they can't clash; else every one numbered, from 1 within each extension.
/// Extensions are told apart as the file system does, ignoring case; folders and files without
/// one are together, as their names would clash.
#[cfg(test)]
fn batch_names(stem: &str, exts: &[&str]) -> Vec<String> {
    available_batch_names(stem, exts, |_, _| false)
}

fn available_batch_names(
    stem: &str,
    exts: &[&str],
    occupied: impl Fn(usize, &str) -> bool,
) -> Vec<String> {
    let keys: Vec<String> = exts.iter().map(|ext| ext.to_lowercase()).collect();
    let mut counts: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for key in &keys {
        *counts.entry(key).or_default() += 1;
    }
    let numbered = counts.values().any(|&n| n > 1);
    let mut taken: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    exts.iter()
        .zip(&keys)
        .enumerate()
        .map(|(i, (ext, key))| {
            if !numbered {
                return format!("{stem}{ext}");
            }
            let n = taken.entry(key).or_default();
            loop {
                *n += 1;
                let name = format!("{stem} ({n}){ext}");
                if !occupied(i, &name) {
                    return name;
                }
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn occupied_numbers_are_skipped() {
        assert_eq!(
            available_batch_names("x", &[".txt", ".TXT"], |_, s| s == "x (1).txt"),
            ["x (2).txt", "x (3).TXT"]
        );
    }

    #[test]
    fn permanent_follow_up_requires_consent_and_an_uninterrupted_recycle() {
        let over = PathBuf::from(r"C:\big.iso");
        let external = PathBuf::from(r"D:\no-bin.txt");
        let busy = PathBuf::from(r"C:\busy.txt");
        let first = FileOp::Delete {
            paths: vec![over.clone(), busy.clone()],
            recycle: true,
        };
        let partial = Err(ShellError::Items {
            failed: vec![ItemFailure::new(
                busy,
                iris_core::failure::FailReason::InUse,
                String::new(),
            )],
        });
        let plan = |answer: Option<BinAnswer>, progress: &Arc<OpProgress>| {
            let follow = OpFollowUp::default().recycled(2, vec![external.clone()]);
            let answered = answer.map(|a| (a, vec![over.clone()]));
            follow.after_bin_ask(first.clone(), answered, progress).0
        };
        let progress = Arc::new(OpProgress::default());
        let all = Some(BinAnswer::All);
        let mut follow = plan(all, &progress);
        assert_eq!(
            follow.take_purge(&partial).unwrap().0,
            [external.clone(), over.clone()]
        );
        assert!(follow.take_purge(&partial).is_none());
        assert_eq!(
            plan(None, &progress)
                .take_purge(&Ok(OpOutcome::Done))
                .unwrap()
                .0,
            std::slice::from_ref(&external)
        );
        for choice in [Some(BinAnswer::Cancel), Some(BinAnswer::Fitting)] {
            assert!(plan(choice, &progress).take_purge(&partial).is_none());
        }
        assert!(
            plan(all, &progress)
                .take_purge(&Ok(OpOutcome::Cancelled))
                .is_none()
        );
        assert!(
            plan(all, &progress)
                .take_purge(&Err(job_crashed()))
                .is_none()
        );
        let mut pending = plan(all, &progress);
        progress.cancel.store(true, Ordering::Release);
        assert!(pending.take_purge(&partial).is_none());
        assert!(plan(None, &progress).take_purge(&partial).is_none());
    }

    #[test]
    fn new_folder_uses_the_reported_leaf_only_in_the_expected_parent() {
        let parent = Path::new(r"C:\work");
        let made = Undo::Remove(vec![parent.join("New folder (2)")]);
        assert_eq!(
            created_item_leaf(parent, "New folder", Some(&made)),
            Some("New folder (2)")
        );
        assert_eq!(
            created_item_leaf(Path::new(r"C:\other"), "New folder", Some(&made)),
            None
        );
    }

    #[test]
    fn new_folder_skips_numbered_files_and_folders_ignoring_case() {
        let base = t!("ops.new_folder_name");
        let entries = [
            iris_core::Entry::new(base.to_uppercase(), iris_core::EntryKind::File, 0, None, 0),
            iris_core::Entry::new(format!("{base} (2)"), iris_core::EntryKind::Dir, 0, None, 0),
            iris_core::Entry::new(format!("{base} (4)"), iris_core::EntryKind::Dir, 0, None, 0),
        ];
        assert_eq!(
            reserve_new_name(
                Path::new("numbered"),
                NewItem::Folder,
                &Arc::new(entries.into())
            )
            .unwrap()
            .name(),
            format!("{base} (3)")
        );
    }

    /// Checked against File Explorer on Windows 11 (#1173): a.txt, b.docx and c.png renamed to
    /// "x" become x.txt, x.docx and x.png; a.txt, b.docx, c.txt and d.png become x (1).txt,
    /// x (1).docx, x (2).txt and x (1).png.
    #[test]
    fn several_items_are_named_as_file_explorer_names_them() {
        assert_eq!(
            batch_names("x", &[".txt", ".docx", ".png"]),
            ["x.txt", "x.docx", "x.png"]
        );
        assert_eq!(
            batch_names("x", &[".txt", ".docx", ".txt", ".png"]),
            ["x (1).txt", "x (1).docx", "x (2).txt", "x (1).png"]
        );
        // The same extension in another case, and a folder with a file without one, would clash.
        assert_eq!(
            batch_names("x", &[".TXT", ".txt"]),
            ["x (1).TXT", "x (2).txt"]
        );
        assert_eq!(batch_names("x", &["", ""]), ["x (1)", "x (2)"]);
        assert_eq!(batch_names("x", &["", ".jpg"]), ["x", "x.jpg"]);
    }

    #[test]
    fn regression_arke_duplicate_selection_uses_the_path_reported_by_windows() {
        use iris_platform::types::{FileItemOutcome, FileItemResult};
        let source = PathBuf::from(r"C:\docs\plan.txt");
        let dest = PathBuf::from(r"C:\docs");
        let settled = SettledOp::unchecked(FileOp::Copy {
            sources: vec![source.clone()],
            dest: dest.clone(),
        });
        let progress = OpProgress::default();
        progress
            .duplicate_results
            .get_or_init(Default::default)
            .lock()
            .push(FileItemResult {
                source,
                outcome: FileItemOutcome::Done(Some(dest.join("plan - 副本.txt"))),
            });
        assert_eq!(
            landed(&settled, &progress, None),
            [Arc::<str>::from("plan - 副本.txt")]
        );
    }

    #[test]
    fn the_recycle_bin_is_asked_about_once_per_drive() {
        let asked = std::cell::RefCell::new(Vec::new());
        let has_bin = |p: &Path| {
            asked.borrow_mut().push(p.to_path_buf());
            !p.starts_with(r"D:\") && !p.starts_with(r"\\server\share")
        };
        let paths: Vec<PathBuf> = [
            r"C:\a\1",
            r"D:\x",
            r"C:\a\2",
            r"\\server\share\y",
            r"D:\z",
            r"C:\b\3",
            "relative",
            r"\\server\share\w",
        ]
        .map(PathBuf::from)
        .into();
        let (bin, no_bin) = split_by_recycle_bin(paths, has_bin);
        assert_eq!(
            bin,
            [r"C:\a\1", r"C:\a\2", r"C:\b\3", "relative"].map(PathBuf::from)
        );
        assert_eq!(
            no_bin,
            [r"D:\x", r"\\server\share\y", r"D:\z", r"\\server\share\w"].map(PathBuf::from)
        );
        assert_eq!(
            asked.into_inner(),
            [r"C:\a\1", r"D:\x", r"\\server\share\y", "relative"].map(PathBuf::from),
            "once per drive or share, and for each path without one"
        );
    }

    #[test]
    fn copies_pair_with_their_sources_in_order_or_by_name() {
        let sources = [PathBuf::from(r"C:\a\x.txt"), PathBuf::from(r"C:\a\y")];
        // Renamed on collision: order decides.
        let renamed = [
            PathBuf::from(r"C:\a\x - Copy.txt"),
            PathBuf::from(r"C:\a\y - Copy"),
        ];
        assert_eq!(
            pair_copies(&sources, Path::new(r"C:\a"), &renamed),
            [
                (sources[0].clone(), Some(renamed[0].clone())),
                (sources[1].clone(), Some(renamed[1].clone())),
            ]
        );
        // Cancelled after the first, with a nested item reported too: by name.
        let partial = [
            PathBuf::from(r"D:\b\X.TXT"),
            PathBuf::from(r"D:\b\X.TXT\inner"),
        ];
        assert_eq!(
            pair_copies(&sources, Path::new(r"D:\b\"), &partial),
            [
                (sources[0].clone(), Some(partial[0].clone())),
                (sources[1].clone(), None),
            ]
        );
    }

    fn failure(path: &str, reason: iris_core::failure::FailReason) -> crate::shell::ItemFailure {
        crate::shell::ItemFailure::new(PathBuf::from(path), reason, "Some reason".into())
    }

    /// Retry takes the selected items that failed (a folder for a failure inside it), and only
    /// when retrying can help; search results drop everything else that went.
    #[test]
    fn retry_and_removed_items_after_a_partial_delete() {
        use iris_core::failure::FailReason;
        let paths: Vec<PathBuf> = [r"C:\t\a.txt", r"C:\t\dir", r"C:\t\ok.txt", r"C:\t\x."]
            .into_iter()
            .map(PathBuf::from)
            .collect();
        let op = FileOp::Delete {
            paths: paths.clone(),
            recycle: true,
        };
        let partial = || ShellError::Items {
            failed: vec![
                failure(r"C:\t\a.txt", FailReason::InUse),
                failure(r"C:\t\dir\inner\held.txt", FailReason::AccessDenied),
                failure(r"C:\t\x.", FailReason::BadName),
            ],
        };
        assert_eq!(
            retry_of(&op, &partial()),
            Some(FileOp::Delete {
                paths: vec![PathBuf::from(r"C:\t\a.txt"), PathBuf::from(r"C:\t\dir")],
                recycle: true,
            })
        );
        // A name the Recycle Bin can't take fails the same way every time.
        let names_only = ShellError::Items {
            failed: vec![failure(r"C:\t\x.", FailReason::BadName)],
        };
        assert_eq!(retry_of(&op, &names_only), None);
        assert_eq!(retry_of(&op, &ShellError::Unsupported), None);

        assert_eq!(
            removed_paths(&op, &Err(partial())),
            [PathBuf::from(r"C:\t\ok.txt")]
        );
        assert_eq!(removed_paths(&op, &Ok(OpOutcome::Done)), paths);
        assert!(removed_paths(&op, &Ok(OpOutcome::Cancelled)).is_empty());
    }

    /// One failure reads as one sentence naming the file; several are counted and listed (the
    /// first three); in-use failures say what to do.
    #[test]
    fn failure_reports_name_the_items_and_say_what_to_do() {
        use crate::shell::{Holder, items_failed};
        use iris_core::failure::FailReason;
        let mut held = failure(r"C:\t\report.docx", FailReason::InUse);
        held.holders = vec![
            Holder {
                app: "Microsoft Word".into(),
                pid: 1234,
            },
            Holder {
                app: "Backup".into(),
                pid: 99,
            },
            Holder {
                app: "Indexer".into(),
                pid: 7,
            },
        ];
        let apps = format!(
            "{}{}{}{}",
            t!("fail.app_pid", app = "Microsoft Word", pid = 1234),
            t!("ops.list_separator"),
            t!("fail.app_pid", app = "Backup", pid = 99),
            t!("fail.more_apps", count = 1)
        );
        let held_text = t!("fail.in_use_by", name = "report.docx", apps = apps).into_owned();
        assert_eq!(crate::shell::failure_text(&held), held_text);
        assert_eq!(
            items_failed(std::slice::from_ref(&held)),
            format!(
                "{held_text}{}{}",
                t!("fail.sentence_gap"),
                t!("fail.hint_close")
            )
        );

        let denied = failure(r"C:\t\secret.txt", FailReason::AccessDenied);
        assert_eq!(
            crate::shell::failure_text(&denied),
            t!("fail.access_denied", name = "secret.txt")
        );
        let other = failure(r"C:\t\odd.bin", FailReason::Other);
        assert_eq!(
            crate::shell::failure_text(&other),
            t!("error.path", path = "odd.bin", error = "Some reason")
        );
        let many = [
            denied,
            other,
            failure(r"C:\t\long", FailReason::PathTooLong),
            failure(r"C:\t\fourth", FailReason::DiskFull),
        ];
        let text = items_failed(&many);
        assert!(text.contains("secret.txt") && text.contains("odd.bin") && text.contains("long"));
        assert!(!text.contains("fourth"), "only the first three: {text}");
        assert!(text.contains(&*t!("fail.more_items", count = 1)), "{text}");
        assert!(!text.contains(&*t!("fail.hint_close")), "{text}");

        let bin = [failure(r"\\server\share\x.txt", FailReason::NoRecycleBin)];
        assert!(items_failed(&bin).ends_with(&*t!("fail.hint_permanent")));
    }

    /// Hundreds of failures inside one picked folder read as one line naming that folder and
    /// the usual reason, never the hashed names of the files inside it (#575).
    #[test]
    fn failures_inside_a_folder_read_as_a_summary() {
        use crate::shell::{failures_summary, items_failed_in};
        use iris_core::failure::FailReason;
        let hashed = |i: usize| {
            failure(
                &format!(r"C:\u\.cache\models\{i:04}a1b2c3d4e5f60718.bin"),
                FailReason::AccessDenied,
            )
        };
        let mut failed: Vec<_> = (0..40).map(hashed).collect();
        failed.push(failure(r"C:\u\.cache\x.txt", FailReason::InUse));
        let roots = [PathBuf::from(r"C:\u\.cache"), PathBuf::from(r"C:\u\other")];
        let summary = failures_summary(&failed, &roots);
        assert_eq!(summary.count, 41);
        assert_eq!(summary.reason, FailReason::AccessDenied);
        assert_eq!(summary.names, [".cache"]);
        assert_eq!(summary.more, 0);
        let text = items_failed_in(&failed, &roots);
        assert!(text.contains(".cache") && text.contains("41"), "{text}");
        assert!(text.contains(&*t!("fail.why_denied")), "{text}");
        assert!(!text.contains("a1b2c3d4"), "{text}");
        // Without roots the hashed names are still left out, and the count says how many.
        let text = items_failed_in(&failed, &[]);
        assert!(
            !text.contains("a1b2c3d4") && text.contains("x.txt"),
            "{text}"
        );
    }

    /// The names shown are the ones the user knows: at most three, then "and N more"; internal
    /// names count as failures but are never listed; a tie goes to the reason seen first.
    #[test]
    fn failure_summary_names_and_reason() {
        use crate::shell::{failures_summary, is_internal_name};
        use iris_core::failure::FailReason;
        for internal in [
            "$RABC123.txt",
            "$I9X8Y7Z.docx",
            "~$report.docx",
            "download.tmp",
            "0f3a9c1d2b4e5678",
            "9b74c9897bac770ffc029102a200c5de.json",
        ] {
            assert!(is_internal_name(internal), "{internal}");
        }
        for plain in [
            "report.docx",
            "photo 2024.jpg",
            "20240101.log",
            "cafe.txt",
            ".cache",
        ] {
            assert!(!is_internal_name(plain), "{plain}");
        }
        let failed = [
            failure(r"C:\t\$R1A2B3C.txt", FailReason::InUse),
            failure(r"C:\t\a.txt", FailReason::AccessDenied),
            failure(r"C:\t\b.txt", FailReason::AccessDenied),
            failure(r"C:\t\a.txt", FailReason::AccessDenied),
            failure(r"C:\t\c.txt", FailReason::InUse),
            failure(r"C:\t\d.txt", FailReason::Gone),
            failure(r"C:\t\e.txt", FailReason::Gone),
        ];
        let summary = failures_summary(&failed, &[]);
        assert_eq!(summary.count, 7);
        // Three denied, two in use, two gone.
        assert_eq!(summary.reason, FailReason::AccessDenied);
        let tie = [
            failure(r"C:\t\p.txt", FailReason::InUse),
            failure(r"C:\t\q.txt", FailReason::Gone),
        ];
        assert_eq!(failures_summary(&tie, &[]).reason, FailReason::InUse);
        assert_eq!(summary.names, ["a.txt", "b.txt", "c.txt"]);
        assert_eq!(summary.more, 2);
        let none = failures_summary(&[], &[]);
        assert_eq!((none.count, none.more), (0, 0));
    }

    fn placed(source: &str, folder: &str, landing: Landing) -> Placed {
        Placed {
            source: PathBuf::from(source),
            folder: PathBuf::from(folder),
            landing,
        }
    }

    /// Items that failed only for properties the destination can't keep (#613) run again where
    /// they were going, without those properties: one the operation was handed as it was placed
    /// (under its Keep both name), one inside a folder it moved into that folder's place at the
    /// destination, once even if reported twice, and not again inside a folder that runs again
    /// itself. The source folders the move leaves empty go, deepest first. Other failures, and
    /// items whose place the system named (inside a copy beside itself), are not run again.
    #[test]
    fn items_that_lost_properties_run_again_where_they_were_going() {
        use iris_core::failure::FailReason;
        let moved = SettledOp {
            items: vec![
                placed(r"C:\s\Docs", r"E:\", Landing::Free),
                placed(r"C:\s\x.txt", r"E:\", Landing::Renamed("x (2).txt".into())),
                placed(r"C:\s\Pics", r"E:\", Landing::Free),
                placed(r"C:\s\ok.txt", r"E:\", Landing::Free),
            ],
            ..SettledOp::plain(FileOp::Move {
                sources: [r"C:\s\Docs", r"C:\s\x.txt", r"C:\s\Pics", r"C:\s\ok.txt"]
                    .map(PathBuf::from)
                    .to_vec(),
                dest: PathBuf::from(r"E:\"),
            })
        };
        let failed = [
            failure(r"C:\s\Docs\sub\deep.txt", FailReason::PropertiesLost),
            failure(r"C:\s\x.txt", FailReason::PropertiesLost),
            failure(r"C:\s\Docs\sub\deep.txt", FailReason::PropertiesLost),
            failure(r"C:\s\Pics\album", FailReason::PropertiesLost),
            failure(r"C:\s\Pics\album\cover.jpg", FailReason::PropertiesLost),
            failure(r"C:\s\locked.txt", FailReason::InUse),
        ];
        let rerun = lossy_rerun(&moved, &failed).expect("runs again");
        assert!(rerun.drop_properties);
        assert_eq!(
            rerun.items,
            [
                placed(r"C:\s\Docs\sub\deep.txt", r"E:\Docs\sub", Landing::Free),
                placed(r"C:\s\x.txt", r"E:\", Landing::Renamed("x (2).txt".into())),
                placed(r"C:\s\Pics\album", r"E:\Pics", Landing::Free),
            ]
        );
        assert_eq!(
            rerun.op,
            FileOp::Move {
                sources: [r"C:\s\Docs\sub\deep.txt", r"C:\s\x.txt", r"C:\s\Pics\album"]
                    .map(PathBuf::from)
                    .to_vec(),
                dest: PathBuf::from(r"E:\"),
            }
        );
        assert_eq!(
            rerun.emptied,
            [r"C:\s\Docs\sub", r"C:\s\Docs", r"C:\s\Pics"].map(PathBuf::from),
            "deepest first"
        );

        // A copy leaves its sources where they are; a folder copied beside itself was named by
        // the system, so nothing inside it can be placed.
        let copied = SettledOp {
            items: vec![
                placed(r"C:\s\Docs", r"E:\", Landing::Free),
                placed(r"C:\s\Same", r"C:\s", Landing::Duplicate),
            ],
            ..SettledOp::plain(FileOp::Copy {
                sources: [r"C:\s\Docs", r"C:\s\Same"].map(PathBuf::from).to_vec(),
                dest: PathBuf::from(r"E:\"),
            })
        };
        let rerun = lossy_rerun(
            &copied,
            &[
                failure(r"C:\s\Docs\a.txt", FailReason::PropertiesLost),
                failure(r"C:\s\Same\b.txt", FailReason::PropertiesLost),
            ],
        )
        .expect("runs again");
        assert_eq!(
            rerun.items,
            [placed(r"C:\s\Docs\a.txt", r"E:\Docs", Landing::Free)]
        );
        assert!(rerun.emptied.is_empty());
        assert!(matches!(rerun.op, FileOp::Copy { .. }));
        assert_eq!(
            lossy_rerun(
                &copied,
                &[failure(r"C:\s\Same\b.txt", FailReason::PropertiesLost)]
            ),
            None
        );
        assert_eq!(
            lossy_rerun(&copied, &[failure(r"C:\s\Docs\a.txt", FailReason::InUse)]),
            None,
            "only failures for properties run again"
        );
    }
}
