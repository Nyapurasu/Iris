//! Recording changes: the folder watches, and stat'ing changed paths (from a watch or the
//! journal) into the overlay.

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};
use std::time::Instant;

use super::{
    MOVED_IN_MAX, NEEDLESS_REMOVALS_EVERY, OVERLAY_MAX, RESCAN_MIN_GAP, Rebuild, SETTLE, Shared,
    spawn,
};
use crate::fs::WatchEvent;
use crate::index::{RootFailure, Seen, index_descends, is_indexable};
use crate::journal::Cursor;
use crate::path::{PathMove, path_move, same};

impl Shared {
    /// Watches the roots that don't use the journal.
    pub(super) fn watch_roots(&self, weak: &Weak<Self>) {
        let journaled = self.journaled.lock().clone();
        let which: Vec<usize> = (0..self.opts.roots.len())
            .filter(|&i| !journaled.get(i).copied().unwrap_or(false))
            .collect();
        self.watch_roots_at(weak, &which);
    }

    pub(super) fn watch_roots_at(&self, weak: &Weak<Self>, which: &[usize]) {
        if !self.opts.update.listens() || self.opts.passive {
            return;
        }
        let mut all = true;
        for (i, root) in which
            .iter()
            .filter_map(|&i| self.opts.roots.get(i).map(|root| (i, root)))
        {
            if self.root_failure(i) == Some(RootFailure::Denied) {
                continue;
            }
            if self.stopped.load(Ordering::Acquire) {
                return;
            }
            if self.rules.hide_excluded && self.rules.is_inside_excluded(root) {
                continue;
            }
            let weak = Weak::clone(weak);
            let watched = self.fs.watch_tree(
                root,
                Box::new(move |event| {
                    if let Some(shared) = weak.upgrade() {
                        shared.on_event(event);
                    }
                }),
            );
            match watched {
                Ok(w) => {
                    let mut watchers = self.watchers.lock();
                    if !self.stopped.load(Ordering::Acquire) {
                        watchers.push(w);
                    }
                }
                // The watcher's own error doesn't say so (it calls such a drive not found).
                Err(_) if self.probe_root(i) == Some(RootFailure::Denied) => {
                    self.note_root(i, Some(RootFailure::Denied));
                }
                Err(err) => {
                    all = false;
                    log::warn!("cannot watch {}: {err}", root.display());
                }
            }
        }
        if all {
            self.watch_epoch.fetch_add(1, Ordering::AcqRel);
        }
        self.watch_alive.store(all, Ordering::Release);
    }

    /// Whether the index is known to hold what's on disk now: every journaled root is caught
    /// up, and the others were walked in this run while the folder watcher was working, which
    /// it still is. Not so for a saved index of a share loaded at startup (changes made while
    /// Iris was closed aren't in it), or once the watcher failed or lost events (until a walk
    /// after watching again).
    pub(super) fn is_current(&self) -> bool {
        let journaled = self.journaled.lock().clone();
        let caught_up = self.caught_up.lock().clone();
        let watched = self.has_unjournaled();
        let journals_ok = (0..self.opts.roots.len()).all(|i| {
            !journaled.get(i).copied().unwrap_or(false)
                || caught_up.get(i).copied().unwrap_or(false)
        });
        let epoch = self.watch_epoch.load(Ordering::Acquire);
        journals_ok
            && (!watched
                || (self.watch_alive.load(Ordering::Acquire)
                    && epoch != 0
                    && self.fresh_epoch.load(Ordering::Acquire) == epoch))
    }

    fn on_event(self: &Arc<Self>, event: WatchEvent) {
        if self.stopped.load(Ordering::Relaxed) {
            return;
        }
        if matches!(event, WatchEvent::Rescan) {
            // Events lost, or the watch broke (a share went away): the index can't be trusted to
            // be current until a walk after watching again.
            self.watch_alive.store(false, Ordering::Release);
        }
        match event {
            WatchEvent::Changed(paths) => self.enqueue(paths.into_iter().map(|p| (p, false)), true),
            WatchEvent::Rescan => match self.age() {
                Some(age) if age < RESCAN_MIN_GAP => {
                    let wait = RESCAN_MIN_GAP.saturating_sub(age);
                    log::info!(
                        "global search: folder watch lost events, rebuilding in {} s",
                        wait.as_secs()
                    );
                    self.schedule(Rebuild::WatchOverflow, Instant::now() + wait);
                }
                _ => self.request_build(Rebuild::WatchOverflow),
            },
        }
    }

    /// With skip-build-dirs: the `node_modules`, Rust project's `target` and the like the path is
    /// inside (the outermost; the last segment itself is still recorded, so a path that is one
    /// isn't inside it). Project-specific boundaries belong to the installed index.
    fn build_dir_of(&self, path: &Path) -> Option<PathBuf> {
        self.build_dir_in(path.parent()?)
    }

    fn build_dir_in(&self, dir: &Path) -> Option<PathBuf> {
        if !self.opts.skip_build_dirs {
            return None;
        }
        let mut prefix = PathBuf::new();
        for part in dir.components() {
            let name = part.as_os_str().to_string_lossy().to_lowercase();
            prefix.push(part);
            // Use exactly the boundary chosen when this snapshot was built. Rebuilding
            // after a project change automatically replaces the decision.
            let build = crate::index::is_named_build_dir(&name)
                || (matches!(name.as_str(), "target" | "bin" | "obj")
                    && self
                        .index
                        .read()
                        .as_ref()
                        .is_some_and(|i| i.blocked_folder(&prefix)));
            if build {
                return Some(prefix);
            }
        }
        None
    }

    /// The folder the index skips that `path` is inside (a build folder, an exclusion), whose
    /// changes aren't recorded.
    pub(super) fn skipped_folder_of(&self, path: &Path) -> Option<PathBuf> {
        self.build_dir_of(path)
            .or_else(|| self.rules.excluded_folder_of(path).map(Path::to_path_buf))
    }

    /// Takes possibly changed paths and stats them in the background. A change inside a folder
    /// the index skips only marks that folder changed ([`SkippedChanges`]).
    ///
    /// [`SkippedChanges`]: super::SkippedChanges
    pub(super) fn enqueue(
        self: &Arc<Self>,
        paths: impl Iterator<Item = (PathBuf, bool)>,
        live: bool,
    ) {
        if self.stopped.load(Ordering::Acquire) {
            return;
        }
        self.enqueue_batch(paths, live, false);
    }

    pub(super) fn enqueue_batch(
        self: &Arc<Self>,
        paths: impl Iterator<Item = (PathBuf, bool)>,
        live: bool,
        paired: bool,
    ) {
        let queued = self.filter_changes(paths, live);
        if queued.is_empty() {
            return;
        }
        let too_many = {
            let mut pending = self.pending.lock();
            self.pending_pair.store(
                paired && pending.is_empty() && queued.len() == 2,
                Ordering::Relaxed,
            );
            pending.extend(queued);
            if pending.len() > OVERLAY_MAX {
                pending.sort_unstable();
                pending.dedup_by(|a, b| {
                    if a.0 != b.0 {
                        return false;
                    }
                    b.1 |= a.1;
                    true
                });
            }
            // Too many at once (e.g. replaying a long absence): a rebuild is faster.
            let too_many = (pending.len() > OVERLAY_MAX).then_some(pending.len());
            if too_many.is_some() {
                self.lost_batches.fetch_add(1, Ordering::Release);
                pending.clear();
            }
            too_many
        };
        if let Some(count) = too_many {
            self.request_build(Rebuild::TooManyChanges(count));
            return;
        }
        if !self.draining.swap(true, Ordering::AcqRel) {
            let weak = Arc::downgrade(self);
            spawn("index-update", &self.opts.thread_init, move || {
                if let Some(shared) = weak.upgrade() {
                    shared.drain();
                }
            });
        }
    }

    pub(super) fn hidden_change(&self, path: &Path) -> bool {
        if self.hidden_keys.is_empty() {
            return false;
        }
        let path = crate::path::key(path);
        self.hidden_keys
            .iter()
            .any(|p| crate::path::key_within(&path, p))
    }

    pub(super) fn filter_changes(
        &self,
        paths: impl Iterator<Item = (PathBuf, bool)>,
        live: bool,
    ) -> Vec<(PathBuf, bool)> {
        let roots = &self.opts.roots;
        let activity = self.opts.folder_activity.as_deref().filter(|_| live);
        let mut counts = HashMap::<PathBuf, u64>::new();
        let mut skipped = HashSet::new();
        let index = self.index.read().clone();
        let mut parents = HashMap::new();
        // A hidden exclusion has no indexed subtotal to invalidate. Drop it before
        // building the per-batch ancestry sets, even for journal backlog replay.
        let paths: Vec<_> = paths.filter(|(p, _)| !self.hidden_change(p)).collect();
        if paths.is_empty() {
            return Vec::new();
        }
        let touched: HashSet<_> = paths.iter().map(|(p, _)| p.as_path()).collect();
        let queued: Vec<(PathBuf, bool)> = paths
            .iter()
            .filter(|(p, _)| {
                if !is_indexable(roots, p) {
                    return false;
                }
                let Some(parent) = p.parent() else {
                    return false;
                };
                // Exclusions may match the item itself; never share that result
                // with its siblings when only the parent is the same.
                if !self.rules.hide_excluded
                    && let Some(folder) = self.rules.excluded_folder_of(p)
                {
                    skipped.insert(folder.to_owned());
                    return false;
                }
                let blocked = parents.entry(parent).or_insert_with(|| {
                    if let Some(folder) = self.build_dir_of(p) {
                        skipped.insert(folder);
                        return true;
                    }
                    index.as_ref().is_some_and(|index| {
                        let overlay = self.overlay.lock();
                        parent.ancestors().any(|dir| {
                            !touched.contains(dir)
                                && overlay
                                    .seen(dir)
                                    .map_or_else(|| index.blocked_folder(dir), Seen::blocked)
                        })
                    })
                });
                if !*blocked {
                    if activity.is_some()
                        && let Some(parent) = p.parent()
                    {
                        if let Some(n) = counts.get_mut(parent) {
                            *n += 1;
                        } else {
                            counts.insert(parent.to_owned(), 1);
                        }
                    }
                    return true;
                }
                false
            })
            .cloned()
            .collect();
        if let Some(activity) = activity {
            activity.record(counts);
        }
        if !skipped.is_empty() {
            let mut changes = self.skipped.lock();
            for folder in &skipped {
                changes.mark(folder);
            }
            drop(changes);
            if let Some(invalidate) = self.size_change.get() {
                let mut notify = false;
                for folder in &skipped {
                    notify |= invalidate(folder);
                }
                if notify {
                    (self.on_change)();
                }
            }
        }
        queued
    }

    /// Restoring rules needs a committed snapshot so visible queries refresh and the restored
    /// paths survive a restart. The scope update has already removed the old tombstones.
    pub(super) fn restore_directories(self: &Arc<Self>, paths: Vec<PathBuf>) {
        let mut dirs = Vec::new();
        let mut listed = HashMap::new();
        for path in paths {
            if self.stopped.load(Ordering::Acquire) {
                return;
            }
            if self.opts.roots.iter().any(|root| same(root, &path)) {
                self.request_build(Rebuild::SettingsChanged);
                return;
            }
            let Some((root, parts)) =
                self.opts
                    .roots
                    .iter()
                    .find_map(|root| match path_move(root, &path) {
                        Some(PathMove::Down(parts)) => Some((root, parts)),
                        _ => None,
                    })
            else {
                continue;
            };
            let mut path = root.clone();
            // User-entered spelling can differ from the spelling stored on disk.
            for part in parts {
                path.push(part);
                if let Some(name) = self.fs.listed_name(&path) {
                    path.set_file_name(name);
                }
            }
            if !is_indexable(&self.opts.roots, &path) || self.skipped_folder_of(&path).is_some() {
                continue;
            }
            let Ok(entry) = self.fs.stat(&path) else {
                continue;
            };
            self.overlay
                .lock()
                .record(path.clone(), Some(Seen::of(&entry)));
            if index_descends(&entry) && !self.record_tree(&path, &mut dirs, &mut listed) {
                self.request_build(Rebuild::LargeMoveIn(MOVED_IN_MAX));
                return;
            }
        }
        let recorded = self.overlay.lock().len();
        if recorded > 0 {
            self.request_build(Rebuild::Restored);
        }
    }

    /// Stats accumulated paths one by one into the overlay.
    fn drain(self: &Arc<Self>) {
        loop {
            std::thread::sleep(SETTLE);
            let positions = self.positions_before_taking();
            let (paths, paired) = {
                let mut pending = self.pending.lock();
                let batch = Arc::new(std::mem::take(&mut *pending));
                *self.applying.lock() = Arc::clone(&batch);
                let paired = self.pending_pair.swap(false, Ordering::Relaxed);
                drop(pending);
                (batch, paired)
            };
            if paths.is_empty() {
                self.applied_up_to(positions);
                self.draining.store(false, Ordering::Release);
                // New paths arrived just before letting go: run another round.
                if self.pending.lock().is_empty() || self.draining.swap(true, Ordering::AcqRel) {
                    return;
                }
                continue;
            }
            let before = self.overlay.lock().seq();
            let result = self.apply_paths(&paths, paired);
            if let Err(reason) = &result {
                self.lost_batches.fetch_add(1, Ordering::Release);
                self.request_build(*reason);
            }
            *self.applying.lock() = Arc::default();
            let mut changed = false;
            if let Some(invalidate) = self.size_change.get() {
                // A replacement directory may have the same name and timestamp. Invalidate
                // the row itself too, even if the journal never named its children.
                let overlay = self.overlay.snapshot();
                let touched: HashSet<_> = paths
                    .iter()
                    .filter_map(|(p, moved)| {
                        if *moved || overlay.seen(p).is_some_and(|s| s.is_dir) {
                            Some(p.as_path())
                        } else {
                            p.parent()
                        }
                    })
                    .collect();
                drop(overlay);
                for dir in touched {
                    changed |= invalidate(dir);
                }
            }
            drop(paths);
            if result.is_err() {
                if changed {
                    (self.on_change)();
                }
                continue;
            }
            self.applied_up_to(positions);
            if changed || before != self.overlay.lock().seq() {
                (self.on_change)();
            }
            self.request_merge_if_due();
        }
    }

    /// Both endpoints must still describe the journal move. Ambiguous
    /// coverage, rules or outstanding edits take the ordinary walk.
    fn reuse_move(&self, batch: &[(PathBuf, bool)]) -> Option<()> {
        let [(old, false), (new, true)] = batch else {
            return None;
        };
        if self.lost_batches.load(Ordering::Acquire) != 0
            || (self.building.load(Ordering::Acquire) && self.opts.update.listens())
            || self.stopped.load(Ordering::Relaxed)
            || same(old, new)
            || path_move(old, new).is_some()
            || !self
                .opts
                .roots
                .iter()
                .any(|root| old.starts_with(root) && new.starts_with(root))
            || self.build_dir_in(new).is_some()
            || self.rules.excluded.iter().any(|p| {
                [old, new]
                    .iter()
                    .any(|dir| same(dir, p) || path_move(dir, p).is_some())
            })
            || self.fs.stat(old).err()?.kind() != io::ErrorKind::NotFound
            || self.fs.listed_name(new).is_some()
        {
            return None;
        }
        let entry = self.fs.stat(new).ok()?;
        if !index_descends(&entry) {
            return None;
        }
        let (base, overlay) = self.read_snapshot();
        let index = base?;
        if overlay.paths().any(|p| {
            [old, new]
                .iter()
                .any(|dir| same(dir, p) || path_move(dir, p).is_some())
        }) {
            return None;
        }
        // A large directory can take time to stage. Readers continue using
        // the previous snapshot and never observe a half-renamed tree.
        let mut staged = (*overlay).clone();
        staged.record(old.clone(), None);
        staged.record(new.clone(), Some(Seen::of(&entry)));
        index.moved_children(old, new, &self.stopped, &mut staged)?;
        self.publish_move(&index, &overlay, staged)
    }

    // A one-shot replay uses the same rename, deletion and moved-tree handling as live
    // notifications, but commits its cursor only after the whole batch has been applied.
    pub(super) fn apply_paths(
        &self,
        batch: &[(PathBuf, bool)],
        paired: bool,
    ) -> Result<(), Rebuild> {
        if paired && self.reuse_move(batch).is_some() {
            return Ok(());
        }
        // Sort references, keeping the paths shared with size queries throughout the batch.
        let mut paths: Vec<_> = batch.iter().map(|(p, moved)| (p, *moved)).collect();
        paths.sort_unstable();
        // One record per path; if any was a move-in it counts as one (after sorting, true comes
        // last).
        paths.dedup_by(|later, earlier| {
            let same = later.0 == earlier.0;
            if same {
                earlier.1 |= later.1;
            }
            same
        });
        // Folders that changed: the old contents of a folder replaced at the same path aren't
        // reported (their records name a parent that's gone), so these are compared with the
        // index once the batch is in.
        let mut dirs: Vec<PathBuf> = Vec::new();
        // What the folders walked just now hold (lowercase names), so they aren't listed again.
        let mut listed: HashMap<PathBuf, HashSet<String>> = HashMap::new();
        let mut closed = HashSet::new();
        let index = self.index.read().clone();
        for (path, moved_in) in paths {
            // A parent may have changed into a junction in this very batch.
            if !closed.is_empty() && path.ancestors().skip(1).any(|p| closed.contains(p)) {
                continue;
            }
            if self.stopped.load(Ordering::Relaxed) {
                return Err(Rebuild::JournalGap);
            }
            let entry = match self.fs.stat(path) {
                Ok(entry) => entry,
                Err(err) if err.kind() == io::ErrorKind::NotFound => {
                    self.overlay.lock().record(path.clone(), None);
                    continue;
                }
                // Access denied etc.: unknown, don't record.
                Err(_) => continue,
            };
            // Found under another spelling (the case changed, or a short 8.3 name): nothing is
            // left under this one, and the item is recorded under the name it has (#310).
            let renamed;
            let path = match self.fs.listed_name(path) {
                Some(listed) => {
                    self.overlay.lock().record(path.clone(), None);
                    renamed = path.with_file_name(listed);
                    &renamed
                }
                None => path,
            };
            if entry.is_dir_like() && !index_descends(&entry) {
                closed.insert(path.clone());
            }
            let walk = index_descends(&entry)
                && (moved_in
                    || self.overlay.lock().seen(path).map_or_else(
                        || index.as_ref().is_some_and(|i| i.blocked_folder(path)),
                        Seen::blocked,
                    ));
            self.overlay
                .lock()
                .record(path.clone(), Some(Seen::of(&entry)));
            if index_descends(&entry) {
                if self.build_dir_in(path).is_some() || self.rules.excludes(path) {
                    self.overlay.lock().mark_incomplete(path);
                    continue;
                }
                dirs.push(path.clone());
            }
            if walk && !self.record_tree(path, &mut dirs, &mut listed) {
                return Err(Rebuild::LargeMoveIn(MOVED_IN_MAX));
            }
        }
        self.forget_what_is_gone(&dirs, &listed);
        self.drop_needless_removals();
        Ok(())
    }

    /// The journal positions just before the drain takes the queue, with the
    /// [`Shared::follow_all`] call they belong to. `on_journal` queues a batch before it records
    /// the batch's position, so every change these cover is in the queue taken next, or in an
    /// earlier one.
    fn positions_before_taking(&self) -> (u64, Vec<Option<Cursor>>) {
        let follow = self.applied.lock().0;
        (follow, self.latest.lock().clone())
    }

    /// The changes up to `positions` (from [`Self::positions_before_taking`]) are all in the
    /// overlay now, so checkpoints may save them; not if following started over since.
    fn applied_up_to(&self, (follow, positions): (u64, Vec<Option<Cursor>>)) {
        let mut applied = self.applied.lock();
        if applied.0 == follow {
            applied.1 = positions;
        }
    }

    /// Each temporary file made and deleted since the index was built leaves a removal record that
    /// changes nothing, and they pile up until the next merge (tens of thousands, over 10 MB). Once
    /// [`NEEDLESS_REMOVALS_EVERY`] more are in, drops those whose path the index doesn't have, in
    /// one pass over the index. Not while a walk or a merge is making a new index: that one may
    /// still have them.
    fn drop_needless_removals(&self) {
        let count = self.overlay.lock().removed_count();
        let looked_at = self.removals_looked_at.load(Ordering::Relaxed);
        if count < looked_at {
            // A merge or build took records away since.
            self.removals_looked_at.store(count, Ordering::Relaxed);
            return;
        }
        if count < looked_at + NEEDLESS_REMOVALS_EVERY {
            return;
        }
        let state = || {
            (
                self.building.load(Ordering::Acquire) || self.merging.load(Ordering::Acquire),
                self.rebuilds.load(Ordering::Acquire),
                self.merges.load(Ordering::Acquire),
            )
        };
        let before = state();
        if before.0 {
            return;
        }
        let Some(index) = self.index.read().clone() else {
            return;
        };
        let candidates = self.overlay.lock().removed_hiding_nothing_added();
        let mut parents: Vec<PathBuf> = candidates
            .iter()
            .filter_map(|p| p.parent().map(Path::to_path_buf))
            .collect();
        parents.sort_unstable();
        parents.dedup();
        let indexed: HashMap<PathBuf, HashSet<String>> = index
            .children_of(&parents, &self.stopped)
            .into_iter()
            .map(|(dir, names)| {
                (
                    dir,
                    names.into_iter().map(|(n, _)| n.to_lowercase()).collect(),
                )
            })
            .collect();
        if self.stopped.load(Ordering::Relaxed) {
            return;
        }
        let needless: Vec<PathBuf> = candidates
            .into_iter()
            .filter(|path| {
                let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
                    return false;
                };
                !indexed
                    .get(dir)
                    .is_some_and(|names| names.contains(&name.to_string_lossy().to_lowercase()))
            })
            .collect();
        let mut overlay = self.overlay.lock();
        // A new index came, or is being made, meanwhile: it was looked at for the old one.
        if state() == before {
            overlay.forget_removed(&needless);
        }
        self.removals_looked_at
            .store(overlay.removed_count(), Ordering::Relaxed);
    }

    /// Moved-in (or renamed) folder: record its contents in the overlay too (the index has the old
    /// paths), add the folders inside to `dirs` and what each folder holds to `listed`. Returns
    /// `false` if there are too many (left to a rebuild).
    fn record_tree(
        &self,
        dir: &Path,
        dirs: &mut Vec<PathBuf>,
        listed: &mut HashMap<PathBuf, HashSet<String>>,
    ) -> bool {
        let mut stack = vec![dir.to_path_buf()];
        let mut count = 0usize;
        while let Some(dir) = stack.pop() {
            if self.build_dir_in(&dir).is_some() || self.rules.excludes(&dir) {
                self.overlay.lock().mark_incomplete(&dir);
                continue;
            }
            let Ok(iter) = self.fs.read_dir(&dir) else {
                self.overlay.lock().mark_incomplete(&dir);
                continue;
            };
            let names = listed.entry(dir.clone()).or_default();
            for entry in iter {
                let Ok(entry) = entry else {
                    self.overlay.lock().mark_incomplete(&dir);
                    break;
                };
                names.insert(entry.name.to_lowercase());
                if self.stopped.load(Ordering::Relaxed) {
                    return true;
                }
                count += 1;
                if count > MOVED_IN_MAX {
                    return false;
                }
                let path = dir.join(&*entry.name);
                if self.hidden_change(&path) {
                    continue;
                }
                if !is_indexable(&self.opts.roots, &path) || self.skipped_folder_of(&path).is_some()
                {
                    if !matches!(entry.kind, crate::EntryKind::Link { .. }) {
                        self.overlay.lock().mark_incomplete(&dir);
                    }
                    continue;
                }
                if index_descends(&entry) {
                    stack.push(path.clone());
                    dirs.push(path.clone());
                }
                self.overlay.lock().record(path, Some(Seen::of(&entry)));
            }
        }
        true
    }

    /// For folders that changed: whatever the index or the overlay still has inside one of them
    /// that's no longer there is recorded as removed. A folder deleted and made again (or replaced
    /// by one moved in) is reported only as the folder itself, so this is where its old contents
    /// go. Folders that can't be listed are left as they are.
    fn forget_what_is_gone(&self, dirs: &[PathBuf], listed: &HashMap<PathBuf, HashSet<String>>) {
        if dirs.is_empty() {
            return;
        }
        let Some(index) = self.index.read().clone() else {
            return;
        };
        // The same folder can come in many times (once per change inside it).
        let mut seen: HashSet<&Path> = HashSet::with_capacity(dirs.len());
        let dirs: Vec<PathBuf> = dirs
            .iter()
            .map(PathBuf::as_path)
            .filter(|d| seen.insert(*d))
            .map(Path::to_path_buf)
            .collect();
        let indexed = index.children_of(&dirs, &self.stopped);
        let mut known: HashMap<&Path, Vec<String>> = HashMap::new();
        for (dir, children) in &indexed {
            known
                .entry(dir.as_path())
                .or_default()
                .extend(children.iter().map(|(name, _)| name.clone()));
        }
        // One lock and one pass over the overlay for all folders, not one per folder.
        let added = self.overlay.lock().added_names_in(&dirs);
        for (dir, names) in added {
            known.entry(dir).or_default().extend(names);
        }
        for (dir, names) in known {
            if names.is_empty() || self.stopped.load(Ordering::Relaxed) {
                continue;
            }
            if self.overlay.lock().seen(dir).is_some_and(Seen::incomplete) {
                continue;
            }
            let here: HashSet<String> = if let Some(here) = listed.get(dir) {
                here.clone()
            } else {
                let Ok(iter) = self.fs.read_dir(dir) else {
                    self.overlay.lock().mark_incomplete(dir);
                    continue;
                };
                let Ok(names) = iter
                    .map(|e| e.map(|e| e.name.to_lowercase()))
                    .collect::<io::Result<_>>()
                else {
                    self.overlay.lock().mark_incomplete(dir);
                    continue;
                };
                names
            };
            let mut overlay = self.overlay.lock();
            for name in names {
                if !here.contains(&name.to_lowercase()) {
                    overlay.record(dir.join(name), None);
                }
            }
        }
    }
}
