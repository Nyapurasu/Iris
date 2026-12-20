//! What the service answers about a folder from the index while it covers the folder live:
//! sizes (with the skipped folders' totals and what changed in them) and the items under it.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::IndexService;
use crate::dirsize::Usage;
use crate::index::{Index, Overlay};

/// The part of one row covered by a synchronized snapshot and the remaining disk work.
#[derive(Default)]
pub struct FolderSizePlan {
    /// Direct child name.
    pub name: String,
    /// Files already accounted for, excluding all paths in `walk`.
    pub size: crate::dirsize::DirSize,
    /// Only these subtrees need a directory listing.
    pub walk: Vec<PathBuf>,
    /// The journal is applying changes here. Retry after it settles without scanning.
    pub pending: bool,
}

/// A count from the index taken apart ([`IndexService::split_count`]).
struct Split {
    /// What the index knows of each child, with its skipped folders' totals that still hold.
    known: Vec<Usage>,
    /// What to walk, each with its group: the children's first, then one per `rewalk`.
    roots: Vec<(PathBuf, usize)>,
    /// Skipped folders that changed since the index counted them, each with its child.
    rewalk: Vec<(PathBuf, usize)>,
}

impl IndexService {
    /// Whether a completed snapshot includes this folder. Run on a background worker.
    pub fn covers_folder(&self, dir: &Path, cancel: &AtomicBool) -> bool {
        let index = self.shared.index.read().clone();
        !cancel.load(Ordering::Relaxed)
            && index.is_some_and(|index| index.resolve(dir, cancel).is_some())
    }

    /// The index snapshot and overlay for `dir`, when the index follows its volume through the
    /// change journal and is caught up (complete and current). `None` otherwise.
    fn live_index_for(
        &self,
        dir: &Path,
        mut skip: Option<&mut HashSet<String>>,
        automatic: bool,
    ) -> Option<(Arc<Index>, Arc<Overlay>)> {
        let shared = &self.shared;
        // A pending edit in e.g. Users must not force a walk of every other folder on C:.
        // Properties needs a complete count; the list can fall back one row at a time.
        let base = crate::path::key(dir);
        let mut uncovered = |path: &Path| {
            let key = crate::path::key(path);
            if crate::path::key_within(&base, &key) {
                if automatic && let Some(skip) = skip.as_deref_mut() {
                    // An empty name cannot be a row. All rows await this ancestor.
                    skip.insert(String::new());
                    return false;
                }
                return true;
            }
            if !crate::path::key_within(&key, &base) {
                return false;
            }
            if let Some(skip) = skip.as_deref_mut()
                && let Some(name) = Path::new(&key)
                    .strip_prefix(&base)
                    .ok()
                    .and_then(|p| p.iter().next())
            {
                skip.insert(name.to_string_lossy().into_owned());
                return false;
            }
            true
        };
        if shared.stopped.load(Ordering::Acquire)
            || !automatic
                && shared.rules.hide_excluded
                && shared.rules.excluded.iter().any(|p| uncovered(p))
        {
            return None;
        }
        let root = shared
            .opts
            .roots
            .iter()
            .position(|r| crate::path::is_within(dir, r))?;
        let live = shared.journaled.lock().get(root).copied().unwrap_or(false)
            && shared.caught_up.lock().get(root).copied().unwrap_or(false)
            && shared.root_failure(root).is_none();
        if !live {
            return None;
        }
        // Take both queue stages and the published revision together. No disk reads or
        // subtree traversal under these locks. A batch cannot disappear between stages.
        let (index, overlay) = {
            let pending = shared.pending.lock();
            let applying = shared.applying.lock();
            if shared.lost_batches.load(Ordering::Acquire) != 0
                || pending.iter().any(|(p, _)| uncovered(p))
                || applying.iter().any(|(p, _)| uncovered(p))
            {
                return None;
            }
            let snapshot = shared.read_snapshot();
            drop(applying);
            drop(pending);
            snapshot
        };
        if dir
            .ancestors()
            .any(|p| overlay.seen(p).is_some_and(crate::index::Seen::incomplete))
        {
            return None;
        }
        let snapshot = (index?, overlay);
        if shared
            .rules
            .max_items
            .is_some_and(|max| snapshot.0.len() >= max)
        {
            return None;
        }
        Some(snapshot)
    }

    fn folder_snapshot(&self, dir: &Path) -> Option<(Arc<Index>, Arc<Overlay>)> {
        let (index, overlay) = self.shared.read_snapshot();
        Some(Self::scope_snapshot(dir, index?, overlay))
    }

    fn scope_snapshot(
        dir: &Path,
        index: Arc<Index>,
        overlay: Arc<Overlay>,
    ) -> (Arc<Index>, Arc<Overlay>) {
        // Avoid copying the whole volume for drive properties. For a small
        // subtree, release the shared revision before any slow size walk.
        let scoped = if index.roots() == [dir] {
            overlay
        } else {
            Arc::new(overlay.under(dir))
        };
        (index, scoped)
    }

    /// Everything below `dir` as [`crate::dirsize::usage`] would walk it (totals, categories,
    /// space on disk for `cluster`-byte clusters, and the size of each folder directly inside),
    /// answered from the index in one pass when it covers `dir` live, as
    /// [`Self::child_dir_sizes`] does. The folders it skips (build folders, exclusions) count
    /// with the totals it took from the listing it was built from, so a whole drive needs no
    /// walk of them; those changed since, and the folders the index has no contents for, are
    /// walked and added, other people's profiles too (`profiles`: the service lists them without
    /// contents). Those walks are one parallel pass ([`crate::dirsize::usage_of_many`]), and
    /// `progress` is called with the running total (the index's part plus what is walked so far)
    /// while that goes on. A walk of a skipped folder that changed is kept for the next count,
    /// until it changes again. `None`: not covered, inside one of those profiles, or cancelled;
    /// walk instead. Background threads only.
    pub fn usage_below(
        &self,
        dir: &Path,
        cluster: u64,
        profiles: Option<&crate::dirsize::Profiles>,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(&crate::dirsize::Space),
    ) -> Option<crate::dirsize::Space> {
        let profiles = profiles.or_else(|| self.service_profiles());
        if profiles.is_some_and(|p| p.hidden(dir)) {
            return None;
        }
        let (index, overlay) = self.live_index_for(dir, None, false)?;
        let (index, overlay) = Self::scope_snapshot(dir, index, overlay);
        // Changes numbered so far: a walk of a skipped folder is kept unless it changes after.
        let since = self.shared.skipped.lock().seq;
        let (mut direct, mut children) = index.usage_below(dir, &overlay, cluster, cancel)?;
        if let Some(profiles) = profiles.filter(|p| p.way_down(dir).is_some()) {
            Self::profile_walks(&index, dir, profiles, &mut children, cancel)?;
            // Properties can check accessibility. Pure size planning must never enumerate.
            direct.partial |= self
                .shared
                .fs
                .read_dir(&profiles.dir)
                .map_or(true, |mut entries| entries.any(|e| e.is_err()));
        }
        let groups = children.len();
        let Split {
            known,
            roots,
            rewalk,
        } = self.split_count(&children, cluster);
        let index_usage = known.iter().fold(direct, |mut all, usage| {
            all += *usage;
            all
        });
        // What was walked for each child: its group and its changed skipped folders'.
        let per_child = |walked: &[Usage]| {
            let mut out = vec![Usage::default(); groups];
            for (slot, more) in out.iter_mut().zip(walked) {
                *slot += *more;
            }
            for (j, (_, i)) in rewalk.iter().enumerate() {
                if let (Some(slot), Some(more)) = (out.get_mut(*i), walked.get(groups + j)) {
                    *slot += *more;
                }
            }
            out
        };
        let mut report = |walked: &[Usage]| {
            let mut so_far = crate::dirsize::Space {
                usage: index_usage,
                children: Vec::with_capacity(groups),
            };
            for ((child, known), more) in children.iter().zip(&known).zip(per_child(walked)) {
                so_far.usage += more;
                so_far
                    .children
                    .push((dir.join(&child.name), known.bytes + more.bytes));
            }
            progress(&so_far);
        };
        // Nothing to walk: no thread, no report (the caller has the whole answer at once).
        let walked = if roots.is_empty() {
            None
        } else {
            let walked = crate::dirsize::usage_of_many(
                self.shared.fs.as_ref(),
                roots,
                groups + rewalk.len(),
                cluster,
                cancel,
                &mut report,
            );
            Some(walked?)
        };
        if let Some(walked) = &walked
            && !rewalk.is_empty()
        {
            let mut skipped = self.shared.skipped.lock();
            for (j, (path, _)) in rewalk.iter().enumerate() {
                if let Some(usage) = walked.get(groups + j).filter(|u| !u.partial) {
                    skipped.walked(path, since, cluster, *usage);
                }
            }
        }
        let more = walked.as_deref().map(&per_child);
        let mut space = crate::dirsize::Space {
            usage: direct,
            children: Vec::with_capacity(groups),
        };
        for (i, (child, known)) in children.into_iter().zip(known).enumerate() {
            let mut usage = known;
            if let Some(more) = more.as_ref().and_then(|m| m.get(i)) {
                usage += *more;
            }
            space.usage += usage;
            space.children.push((dir.join(&child.name), usage.bytes));
        }
        Some(space)
    }

    /// Splits the children of a count from the index ([`Index::usage_below`]) into what the
    /// index knows of each, with the totals of its skipped folders that still hold, and what to
    /// walk. All of that is walked together in one pass (the walkers stay busy across folders):
    /// the folders the index has no contents for, each in its child's group, then the skipped
    /// ones that changed since, each in a group of its own (also returned, with its child) so
    /// its total can be kept.
    fn split_count(&self, children: &[crate::index::IndexedDirSize], cluster: u64) -> Split {
        let mut known: Vec<Usage> = Vec::with_capacity(children.len());
        let mut roots: Vec<(PathBuf, usize)> = Vec::new();
        let mut rewalk: Vec<(PathBuf, usize)> = Vec::new();
        let skipped = self.shared.skipped.lock();
        for (i, child) in children.iter().enumerate() {
            let mut usage = child.usage;
            for (path, recorded) in &child.skipped {
                match skipped.usage(path, recorded, Some(cluster)) {
                    Some(counted) => usage += counted,
                    None => rewalk.push((path.clone(), i)),
                }
            }
            known.push(usage);
            roots.extend(child.unindexed.iter().map(|path| (path.clone(), i)));
        }
        drop(skipped);
        let groups = children.len();
        roots.extend(
            rewalk
                .iter()
                .enumerate()
                .map(|(j, (path, _))| (path.clone(), groups + j)),
        );
        Split {
            known,
            roots,
            rewalk,
        }
    }

    fn service_profiles(&self) -> Option<&crate::dirsize::Profiles> {
        self.shared
            .profiles
            .get_or_init(|| self.shared.opts.journal.as_ref()?.profiles())
            .as_ref()
    }

    /// A private profile with no indexed children may contain accessible files. Both
    /// Properties and list rows use the normal walk plan, under the caller's permissions.
    fn profile_walks(
        index: &Index,
        dir: &Path,
        profiles: &crate::dirsize::Profiles,
        children: &mut [crate::index::IndexedDirSize],
        cancel: &AtomicBool,
    ) -> Option<()> {
        let Some(way) = profiles.way_down(dir) else {
            return Some(());
        };
        if way
            .first()
            .is_some_and(|name| !children.iter().any(|c| c.name.to_lowercase() == *name))
        {
            return Some(());
        }
        let mut hidden = Vec::new();
        for (_, entries) in index.children_of(std::slice::from_ref(&profiles.dir), cancel) {
            for (name, is_dir) in entries {
                if is_dir && profiles.hides(&name) {
                    hidden.push(profiles.dir.join(name));
                }
            }
        }
        for (path, contents) in index.children_of(&hidden, cancel) {
            if !contents.is_empty() {
                continue;
            }
            let name = way
                .first()
                .cloned()
                .or_else(|| path.file_name().map(|n| n.to_string_lossy().to_lowercase()))?;
            if let Some(row) = children.iter_mut().find(|c| c.name.to_lowercase() == name)
                && !row
                    .unindexed
                    .iter()
                    .any(|p| crate::path::is_within(&path, p))
                && !row
                    .skipped
                    .iter()
                    .any(|(p, _)| crate::path::is_within(&path, p))
            {
                row.unindexed.push(path);
            }
        }
        (!cancel.load(Ordering::Relaxed)).then_some(())
    }

    /// Sizes of the subfolders of `dir` (name, size), when the index follows `dir`'s volume
    /// through the change journal and is caught up, so it is complete and current. Folders the
    /// index has no contents for (hidden system folders; build folders and exclusions unless
    /// counted from the listing and unchanged since, see [`Self::usage_below`]) are walked
    /// through `fs` and added, so totals match [`crate::dirsize::dir_size`]. `None`: not covered
    /// (no journal, not caught up, folder not indexed) or cancelled; walk instead. Background
    /// threads only.
    pub fn child_dir_sizes(
        &self,
        dir: &Path,
        cancel: &AtomicBool,
    ) -> Option<Vec<(String, crate::dirsize::DirSize)>> {
        let plans = self.size_plans(dir, cancel, &|_| true, true)?;
        let mut out = Vec::with_capacity(plans.len());
        for plan in plans {
            let mut size = plan.size;
            for path in plan.walk {
                match crate::dirsize::dir_size(self.shared.fs.as_ref(), &path, cancel) {
                    Some(walked) => size += walked,
                    None if cancel.load(Ordering::Relaxed) => return None,
                    None => size.partial = true,
                }
            }
            out.push((plan.name, size));
        }
        Some(out)
    }

    /// Computes only requested rows without doing any disk work. Callers can defer or
    /// decline the remaining walks, and share their usual disk concurrency limit.
    pub fn folder_size_plans(
        &self,
        dir: &Path,
        cancel: &AtomicBool,
        wanted: &dyn Fn(&str) -> bool,
    ) -> Option<Vec<FolderSizePlan>> {
        self.size_plans(dir, cancel, wanted, false)
    }

    fn size_plans(
        &self,
        dir: &Path,
        cancel: &AtomicBool,
        wanted: &dyn Fn(&str) -> bool,
        complete: bool,
    ) -> Option<Vec<FolderSizePlan>> {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let mut skip = HashSet::new();
        let (index, overlay) = self.live_index_for(dir, (!complete).then_some(&mut skip), false)?;
        let (index, overlay) = Self::scope_snapshot(dir, index, overlay);
        let profiles = self.service_profiles();
        if profiles.is_some_and(|p| p.hidden(dir)) {
            return None;
        }
        let mut sizes = index.requested_sizes(dir, &overlay, cancel, &|name| {
            wanted(name) && (skip.is_empty() || !skip.contains(&name.to_lowercase()))
        })?;
        if let Some(profiles) = profiles {
            Self::profile_walks(&index, dir, profiles, &mut sizes, cancel)?;
        }
        Some(self.finish_plans(dir, sizes, &[]))
    }

    /// Automatic list rows only. Names are folded once by the caller. Explicit
    /// omissions never force a disk fallback for their ancestors. Manual counts and
    /// Properties still use the complete-count path.
    pub fn automatic_folder_size_plans(
        &self,
        dir: &Path,
        cancel: &AtomicBool,
        names: &[&str],
        exclusions: &[PathBuf],
    ) -> Option<Vec<FolderSizePlan>> {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let profiles = self.service_profiles();
        if profiles.is_some_and(|p| p.hidden(dir)) {
            return None;
        }
        let mut pending = HashSet::new();
        let (index, overlay) = self.live_index_for(dir, Some(&mut pending), true)?;
        let rules = &self.shared.rules;
        let mut excluded: Vec<_> = exclusions
            .iter()
            .map(|p| crate::path::unverbatim(p))
            .collect();
        if rules.hide_excluded {
            for path in &rules.excluded {
                if !excluded.contains(path) {
                    excluded.push(path.clone());
                }
            }
        }
        let mut out = Vec::with_capacity(names.len());
        let mut missing = HashSet::new();
        let cached = overlay.rolling_sizes(&index, &excluded, cancel)?;
        for &name in names {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            let path = dir.join(name);
            if excluded.iter().any(|p| crate::path::is_within(&path, p)) {
                continue;
            }
            let mut row = FolderSizePlan {
                name: name.to_owned(),
                ..FolderSizePlan::default()
            };
            if pending.contains("") || pending.contains(name) {
                row.pending = true;
            } else if let Some(size) = cached.get(&path) {
                row.size = size;
                row.size.partial |= excluded.iter().any(|p| crate::path::is_within(p, &path));
            } else {
                missing.insert(name);
                continue;
            }
            out.push(row);
        }
        drop(cached);
        if missing.is_empty() {
            return Some(out);
        }
        let (_, scoped) = Self::scope_snapshot(dir, Arc::clone(&index), Arc::clone(&overlay));
        let mut sizes = index.filtered_sizes(
            dir,
            &scoped,
            cancel,
            &|name| missing.contains(name.to_lowercase().as_str()),
            &excluded,
        )?;
        if let Some(profiles) = profiles {
            Self::profile_walks(&index, dir, profiles, &mut sizes, cancel)?;
        }
        // Only pure index rows can be advanced with file deltas. A skipped subtotal
        // has its own lifetime; filesystem walks must never enter the journal cache.
        let mut cache = overlay.rolling_sizes(&index, &excluded, cancel)?;
        for child in &sizes {
            if child.skipped.is_empty() && child.unindexed.is_empty() && !child.size.partial {
                cache.insert(&dir.join(&child.name), child.size);
            }
        }
        drop(cache);
        out.extend(self.finish_plans(dir, sizes, &excluded));
        Some(out)
    }

    fn finish_plans(
        &self,
        dir: &Path,
        sizes: Vec<crate::index::IndexedDirSize>,
        excluded: &[PathBuf],
    ) -> Vec<FolderSizePlan> {
        let mut out = Vec::with_capacity(sizes.len());
        for child in sizes {
            let mut size = child.size;
            // Skipped folders: their totals from the listing, or a walk's since they changed.
            let mut walk = child.unindexed;
            if !excluded.is_empty() {
                let row = dir.join(&child.name);
                size.partial |= excluded.iter().any(|p| crate::path::is_within(p, &row));
                walk.retain(|path| !excluded.iter().any(|p| crate::path::is_within(path, p)));
            }
            if !child.skipped.is_empty() {
                let skipped = self.shared.skipped.lock();
                for (path, recorded) in child.skipped {
                    if excluded.iter().any(|p| crate::path::is_within(&path, p)) {
                        continue;
                    }
                    if excluded.iter().any(|p| crate::path::is_within(p, &path)) {
                        walk.push(path);
                        continue;
                    }
                    match skipped.usage(&path, &recorded, None) {
                        Some(counted) => {
                            size.bytes += counted.bytes;
                            size.files += counted.files;
                            size.partial |= counted.partial;
                        }
                        None => walk.push(path),
                    }
                }
            }
            out.push(FolderSizePlan {
                name: child.name,
                size,
                walk,
                pending: false,
            });
        }
        out
    }

    /// Every item below `dir` this index has, with the changes seen since its build, handed to
    /// `found` as the pass finds them (see [`Index::items_under`]): a search below `dir` can take
    /// these instead of walking it. `None` when the index can't stand in for a walk, before
    /// anything is handed over: not known to be current (only the saved index so far, the watcher
    /// broke or lost events, a rewalk to catch up still running), cut off at the item limit, no
    /// index yet, or `dir` not covered or on a root the build couldn't list. Also `None` when cancelled or when `found` breaks. Visits
    /// just `dir`'s subtree (the index's children table), so a small folder costs little.
    pub fn items_under(
        &self,
        dir: &Path,
        show_hidden: bool,
        cancel: &AtomicBool,
        found: &mut crate::index::ItemSink<'_>,
    ) -> Option<crate::index::IndexedTree> {
        let shared = &self.shared;
        if shared.opts.passive || !shared.is_current() || shared.is_left_out(dir) {
            return None;
        }
        self.indexed_items_under(dir, show_hidden, cancel, found)
    }

    /// Reads a completed filename index and its overlay, even while live updates catch up.
    pub fn indexed_items_under(
        &self,
        dir: &Path,
        show_hidden: bool,
        cancel: &AtomicBool,
        found: &mut crate::index::ItemSink<'_>,
    ) -> Option<crate::index::IndexedTree> {
        let shared = &self.shared;
        if shared.stopped.load(Ordering::Acquire) {
            return None;
        }
        let (index, overlay) = self.folder_snapshot(dir)?;
        // Folders past the limit were never listed: they'd look empty. Without its children
        // table, going over the whole index could take longer than walking a small folder.
        if shared.rules.max_items.is_some_and(|max| index.len() >= max) || !index.has_children() {
            return None;
        }
        index.items_under(dir, &overlay, show_hidden, cancel, found)
    }
}
