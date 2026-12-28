//! Folder sizes (the Size column and selection totals).
//!
//! - Computed one by one on a background thread at lowest CPU and I/O priority, only after the
//!   listing completes and only on local disks (network locations are skipped, like thumbnails).
//!   Canceled when the folder changes. At most [`WALKS_AT_ONCE`] walks run at a time across all
//!   windows and tabs.
//! - Only subfolders that are needed are computed: the ones drawn on screen (scrolling computes
//!   more), the selected ones (for the selection total), or all of them when sorting by size. A
//!   home folder whose big subfolders are further down no longer walks them all on opening.
//! - Results go in an app-wide cache ([`SharedSizes`]). A folder computed in the last
//!   [`REUSE_FOR`] whose modified time is unchanged is not walked again: going back to a folder,
//!   or opening the same one in another tab, shows its sizes right away. Older values are shown
//!   while recomputing. F5 recomputes everything.
//! - A walk also records the totals of the folders up to [`SEED_DEPTH`] levels below each
//!   subfolder, so opening one of those finds its subfolders already computed (same amount of
//!   walking).
//! - A change seen in a folder (a tab's watcher) marks the cached sizes of that folder and every
//!   folder above it out of date, so going up recomputes them (showing the old values meanwhile),
//!   and so does a list that shows one of those folders as a row, in this tab or another: its row
//!   is walked again once on screen ([`Explorer::refresh_outdated_sizes`], #1349). Changes deeper
//!   down that no tab watches show after [`REUSE_FOR`] or F5.
//! - New subfolders, or ones whose mtime changed (direct children added or removed), are recomputed
//!   without F5. This only runs when the listing version changes, not on every render.
//! - Request the needed rows together from the live Iris index. Uncovered subtrees use the
//!   same walk slots as ordinary folders, unless the user has selected index-only mode.
//! - Automatic rows skip folders excluded from the search index.
//!   A manual count uses the complete plan. Omitted subtrees yield lower bounds.
//! - Can be turned off with the "Calculate folder sizes" setting.
//! - Folders among search results show what the cache knows; none is walked for them
//!   ([`Explorer::hit_size`]).
//! - Sorting by size uses these values for folders (`Explorer::ensure_sorted`); any change bumps
//!   `rev` so the list re-sorts.

use crate::settings::SizePolicy;
use iris_core::index_service::{FolderSizePlan, IndexService};
use iris_core::path::key;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

use gpui::{App, Context, Global};
use iris_core::EntryKind;
use parking_lot::{Condvar, Mutex};

use super::{AppEvent, Explorer, spawn_thread};

/// How long a computed size is used as is when its folder's modified time hasn't changed.
pub(crate) const REUSE_FOR: Duration = Duration::from_mins(10);
/// Levels below each subfolder whose totals a walk also keeps.
const SEED_DEPTH: usize = 2;
/// Folder walks running at once, app-wide (each is one low-priority thread).
const WALKS_AT_ONCE: usize = 2;
/// Bound the shared cache without evicting every recent result at once.
const CACHE_MAX: usize = 100_000;

/// A computed folder size.
#[derive(Clone, Copy, Debug)]
struct Known {
    bytes: u64,
    /// The folder's modified time when computed, as its parent lists it.
    modified: Option<SystemTime>,
    at: Instant,
    /// Something inside changed since: walk again, but show this meanwhile.
    outdated: bool,
    /// A partial or unavailable result superseded the last exact value.
    unavailable: bool,
}

impl Known {
    fn reusable(&self, modified: Option<SystemTime>) -> bool {
        self.modified == modified && self.recent()
    }

    /// [`Self::reusable`] for a time from the search index, which keeps whole seconds.
    fn reusable_to_the_second(&self, modified: Option<SystemTime>) -> bool {
        let secs = |time: Option<SystemTime>| {
            time.and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
        };
        secs(self.modified) == secs(modified) && self.recent()
    }

    fn recent(&self) -> bool {
        !self.unavailable && !self.outdated && self.at.elapsed() < REUSE_FOR
    }
}

/// Folder sizes shared by all windows, tabs and their background walks.
#[derive(Default)]
pub(crate) struct SharedSizes {
    cache: Mutex<Cache>,
    /// Counts the times a size went out of date, so a list can tell with one load that sizes it
    /// shows may have (#1349).
    outdated_rev: AtomicU64,
    /// Walks running right now.
    walking: Mutex<Vec<String>>,
    journal_dirty: AtomicBool,
    walk_done: Condvar,
}

/// One of the [`WALKS_AT_ONCE`] walk slots; frees it when dropped.
struct WalkSlot<'a>(&'a SharedSizes, String);

impl Drop for WalkSlot<'_> {
    fn drop(&mut self) {
        self.0.walking.lock().retain(|p| p != &self.1);
        self.0.walk_done.notify_all();
    }
}

#[derive(Default)]
struct Cache {
    // None covers a shared index or a path without a drive letter.
    changes: HashMap<Option<char>, u64>,
    ready: HashMap<Option<char>, u64>,
    excluded: Exclusions,
    known: BTreeMap<Arc<str>, Known>,
    // Exactly one queue entry per key. Evict one item per insertion at capacity.
    order: VecDeque<Arc<str>>,
    active: BTreeMap<Arc<str>, Active>,
}

#[derive(Default)]
struct Active {
    users: usize,
    version: u64,
}

impl Cache {
    fn store(&mut self, path: Arc<str>, bytes: Option<u64>, modified: Option<SystemTime>) {
        // Manual counts may include files deliberately omitted by the list.
        // Never publish those totals as reusable automatic results.
        if bytes.is_some() && self.excluded.touches(&path) {
            return;
        }
        if !self.known.contains_key(&path) {
            if self.order.len() >= CACHE_MAX
                && let Some(first) = self.order.pop_front()
            {
                self.known.remove(&first);
            }
            self.order.push_back(Arc::clone(&path));
        }
        self.known.insert(
            path,
            Known {
                bytes: bytes.unwrap_or_default(),
                unavailable: bytes.is_none(),
                modified,
                at: Instant::now(),
                outdated: false,
            },
        );
    }
}

/// Registered before reading the index, retained until delivery. An invalidation also
/// reaches rows that have no previous value. No permanent per-path version table.
pub(crate) struct SizeTicket {
    shared: Arc<SharedSizes>,
    path: Arc<str>,
    version: u64,
    retry: bool,
}

impl SizeTicket {
    fn current(&self, cache: &Cache) -> bool {
        cache
            .active
            .get(&self.path)
            .is_some_and(|a| a.version == self.version)
    }

    fn stale(&self) -> bool {
        self.retry || !self.current(&self.shared.cache.lock())
    }

    // The check and publication must share the same lock as invalidation. Descendant
    // totals seeded by a walk are protected by the ticket for the whole branch.
    fn store(&self, path: Arc<str>, bytes: Option<u64>, modified: Option<SystemTime>) {
        let mut cache = self.shared.cache.lock();
        if self.current(&cache) {
            cache.store(path, bytes, modified);
        }
    }
}

impl Drop for SizeTicket {
    fn drop(&mut self) {
        let mut cache = self.shared.cache.lock();
        if let Some(active) = cache.active.get_mut(&self.path) {
            active.users -= 1;
            if active.users == 0 {
                cache.active.remove(&self.path);
            }
        }
    }
}

impl SharedSizes {
    fn invalidate(&self, cache: &mut Cache, volume: Option<char>, ready: bool) {
        let rev = self
            .outdated_rev
            .fetch_add(1, Ordering::Relaxed)
            .wrapping_add(1);
        cache.changes.insert(volume, rev);
        if ready {
            cache.ready.insert(volume, rev);
        }
    }

    fn configure(&self, excluded: &Exclusions) {
        let mut cache = self.cache.lock();
        if cache.excluded.keys == excluded.keys {
            return;
        }
        cache.excluded.clone_from(excluded);
        cache.known.clear();
        cache.order.clear();
        for active in cache.active.values_mut() {
            active.version = active.version.wrapping_add(1);
        }
        self.invalidate(&mut cache, None, true);
        drop(cache);
    }

    fn ticket(self: &Arc<Self>, path: &Path) -> SizeTicket {
        let path: Arc<str> = key(path).into();
        let mut cache = self.cache.lock();
        let active = cache.active.entry(Arc::clone(&path)).or_default();
        active.users += 1;
        let version = active.version;
        drop(cache);
        SizeTicket {
            shared: Arc::clone(self),
            path,
            version,
            retry: false,
        }
    }

    fn lookup(&self, path: &Path) -> Option<Known> {
        let key = key(path);
        self.cache.lock().known.get(key.as_str()).copied()
    }

    fn get(&self, path: &Path) -> Option<Known> {
        self.lookup(path).filter(|k| !k.unavailable)
    }

    fn reusable(&self, path: &Path, modified: Option<SystemTime>) -> Option<u64> {
        self.get(path)
            .filter(|k| k.reusable(modified))
            .map(|k| k.bytes)
    }

    #[cfg(test)]
    fn put(&self, path: &Path, bytes: u64, modified: Option<SystemTime>) {
        self.cache
            .lock()
            .store(key(path).into(), Some(bytes), modified);
    }

    /// Something in `dir` changed: its size and those of the folders above it are out of date.
    /// They stay as the last known values (shown, and sorted by) until walked again, so a folder
    /// keeps its place in a list sorted by size instead of dropping to zero meanwhile (#161).
    /// Whether a size that was up to date is not now.
    fn outdate_with_ancestors(&self, dir: &Path) -> bool {
        let normalized = key(dir);
        let mut cache = self.cache.lock();
        if !cache.excluded.allows_key(&normalized) {
            return false;
        }
        let mut changed = false;
        for path in Path::new(&normalized).ancestors().filter_map(Path::to_str) {
            if let Some(active) = cache.active.get_mut(path) {
                active.version = active.version.wrapping_add(1);
                changed = true;
            }
            if let Some(k) = cache.known.get_mut(path) {
                changed |= !k.outdated;
                k.outdated = true;
            }
        }
        if changed {
            self.invalidate(&mut cache, crate::global_search::drive_of(dir), false);
        }
        changed
    }

    // A replacement can have exactly the same timestamps. Retire the subtree,
    // including any seeded totals and workers that have not delivered their result.
    fn forget_branch(&self, path: &Path) {
        let root = key(path);
        let prefix = format!("{root}{}", std::path::MAIN_SEPARATOR);
        let mut cache = self.cache.lock();
        for ancestor in Path::new(&root).ancestors().filter_map(Path::to_str) {
            if let Some(active) = cache.active.get_mut(ancestor) {
                active.version = active.version.wrapping_add(1);
            }
            if let Some(k) = cache.known.get_mut(ancestor) {
                k.outdated = true;
                k.unavailable |= ancestor == root;
            }
        }
        for (p, active) in cache.active.range_mut(Arc::<str>::from(prefix.as_str())..) {
            if !p.starts_with(&prefix) {
                break;
            }
            active.version = active.version.wrapping_add(1);
        }
        for (p, k) in cache.known.range_mut(Arc::<str>::from(prefix.as_str())..) {
            if !p.starts_with(&prefix) {
                break;
            }
            k.outdated = true;
            k.unavailable = true;
        }
        self.invalidate(&mut cache, crate::global_search::drive_of(path), false);
        drop(cache);
    }

    /// Waits for a walk slot; `None` if cancelled meanwhile.
    fn walk_slot(&self, path: &Path, cancel: &AtomicBool) -> Option<WalkSlot<'_>> {
        let path = key(path);
        let mut walking = self.walking.lock();
        while walking.len() >= WALKS_AT_ONCE || walking.contains(&path) {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            self.walk_done
                .wait_for(&mut walking, Duration::from_millis(250));
        }
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        walking.push(path.clone());
        drop(walking);
        Some(WalkSlot(self, path))
    }
}

#[derive(Default)]
struct SizeCache(Arc<SharedSizes>);

impl Global for SizeCache {}
pub(crate) struct SizesOutdated;
impl Global for SizesOutdated {}
pub(crate) fn outdate(folders: impl Iterator<Item = PathBuf>, cx: &mut App) {
    let cache = shared(cx);
    let mut changed = false;
    for dir in folders {
        changed |= cache.outdate_with_ancestors(&dir);
    }
    if changed {
        cx.set_global(SizesOutdated);
    }
}

pub(crate) fn publish_size_changes(cx: &mut App) {
    if cx
        .try_global::<SizeCache>()
        .is_some_and(|s| s.0.journal_dirty.swap(false, Ordering::AcqRel))
    {
        cx.set_global(SizesOutdated);
    }
}

/// Retry rows requested while the volume's index was starting or catching up.
pub(crate) fn index_ready(volume: Option<char>, cx: &mut App) {
    if let Some(cache) = cx.try_global::<SizeCache>() {
        cache.0.invalidate(&mut cache.0.cache.lock(), volume, true);
        cx.set_global(SizesOutdated);
    }
}

fn shared(cx: &mut App) -> Arc<SharedSizes> {
    Arc::clone(&cx.default_global::<SizeCache>().0)
}

/// Sizes of subfolders in this tab's current folder.
#[derive(Default)]
pub(crate) struct FolderSizes {
    /// Events from a previous listing must not finish a new job at the same path.
    generation: u64,
    manual: bool,
    /// Folder that `sizes` belongs to (computing or done)
    dir: Option<PathBuf>,
    /// Shared as `Arc` so background sorting doesn't copy it
    sizes: Arc<HashMap<Arc<str>, u64>>,
    /// No provisional value ever enters the sort, selection totals or reusable cache.
    provisional: HashMap<Arc<str>, FolderSize>,
    /// Handed to the worker, not computed yet
    pending: HashSet<Arc<str>>,
    /// Not handed to the worker yet: off screen, not selected, not sorting by size
    waiting: HashMap<Arc<str>, Option<SystemTime>>,
    /// The worker's queue for `dir`
    queue: Option<Arc<SizeQueue>>,
    /// Bumped whenever `sizes` changes
    rev: u64,
    // Staleness changes selection totals even when the sort key stays the same.
    freshness: u64,
    /// F5: recompute everything after the listing completes (old values stay visible)
    stale: bool,
    /// Each subfolder's mtime when computed (recompute if it changes)
    seen: HashMap<Arc<str>, Option<SystemTime>>,
    /// Listing version at the last recompute check
    checked_version: u64,
    /// [`SharedSizes::outdated_rev`] when the sizes were last looked at for ones gone out of date
    outdated_seen: u64,
    /// Tree revision and listing version when the expanded folders were last looked at
    /// ([`Explorer::track_expanded_folders`])
    tree_checked: Option<(u64, u64)>,
    /// What the app knows of every folder, while the setting is on: the search results show the
    /// sizes in it ([`Explorer::hit_size`]).
    shared: Option<Arc<SharedSizes>>,
}

/// Subfolders for one tab's worker thread to compute, in order. The thread runs while there is
/// work and quits when the queue is empty; adding more starts it again.
struct SizeQueue {
    job: u64,
    policy: SizePolicy,
    manual: bool,
    excluded: Exclusions,
    dir: PathBuf,
    /// Take sizes another tab computed meanwhile (not after F5)
    reuse: bool,
    cancel: AtomicBool,
    /// The queue, and whether a thread is working on it.
    todo: Mutex<(Todo, bool)>,
}

#[derive(Clone, Default)]
struct Exclusions {
    paths: Vec<PathBuf>,
    keys: Vec<String>,
}

impl Exclusions {
    fn new(cx: &App) -> Self {
        let paths: Vec<_> = exclusions(cx).cloned().collect();
        Self {
            keys: paths.iter().map(|p| key(p)).collect(),
            paths,
        }
    }

    fn allows(&self, path: &Path) -> bool {
        if self.keys.is_empty() {
            return true;
        }
        self.allows_key(&key(path))
    }

    fn allows_key(&self, path: &str) -> bool {
        !self
            .keys
            .iter()
            .any(|p| iris_core::path::key_within(path, p))
    }

    fn touches(&self, path: &str) -> bool {
        self.keys
            .iter()
            .any(|p| iris_core::path::key_within(path, p) || iris_core::path::key_within(p, path))
    }

    fn allows_row(&self, parent: &Path, name: &str) -> bool {
        self.keys.is_empty() || self.allows(&parent.join(name))
    }
}

fn exclusions(cx: &App) -> impl Iterator<Item = &PathBuf> {
    cx.try_global::<crate::settings::GlobalSettings>()
        .into_iter()
        .flat_map(|g| &g.0.read(cx).settings.search_excluded)
}

type Todo = VecDeque<(Arc<str>, Option<SystemTime>)>;

/// A tab's size worker. If it stops without finishing its queue, the list must not wait for
/// those folders forever before sorting by size: a folder it panicked on is reported unknown
/// and the rest are left for a new worker ([`Explorer::handle_folder_size`] starts one); if its
/// thread couldn't start at all, they are all reported unknown.
struct SizeWorker {
    slow_root: Option<PathBuf>,
    queue: Arc<SizeQueue>,
    tx: flume::Sender<AppEvent>,
    /// The thread started.
    started: bool,
    /// The folder being computed.
    current: Option<Arc<str>>,
    /// Stopped as it should: the queue ran out or the folder was left.
    finished: bool,
}

impl SizeWorker {
    fn send(&self, name: Arc<str>, size: FolderSize, ticket: Option<SizeTicket>) {
        let _ = self.tx.send(AppEvent::FolderSize {
            job: self.queue.job,
            name,
            size,
            ticket,
        });
    }

    /// Ask for just the visible/selected rows, grouped by their real parent in tree view.
    fn plans<'a>(
        &self,
        svc: &IndexService,
        shared: &Arc<SharedSizes>,
        names: impl Iterator<Item = &'a Arc<str>>,
    ) -> HashMap<Arc<str>, FolderSizePlan> {
        let cache = Arc::downgrade(shared);
        svc.observe_sizes(move |path| {
            if let Some(cache) = cache.upgrade()
                && cache.outdate_with_ancestors(path)
            {
                cache.journal_dirty.store(true, Ordering::Release);
                return true;
            }
            false
        });
        let mut groups = HashMap::<Option<String>, HashMap<String, Arc<str>>>::new();
        for name in names {
            groups
                .entry(iris_core::tree::parent(name).map(str::to_owned))
                .or_default()
                .insert(iris_core::tree::leaf(name).to_lowercase(), Arc::clone(name));
        }
        let mut plans = HashMap::new();
        for (parent, mut wanted) in groups {
            let dir = parent
                .as_deref()
                .map_or_else(|| self.queue.dir.clone(), |p| self.queue.dir.join(p));
            let rows = if self.queue.manual {
                svc.folder_size_plans(&dir, &self.queue.cancel, &|name| {
                    wanted.contains_key(&name.to_lowercase())
                })
            } else {
                let names = wanted.keys().map(String::as_str).collect::<Vec<_>>();
                svc.automatic_folder_size_plans(
                    &dir,
                    &self.queue.cancel,
                    &names,
                    &self.queue.excluded.paths,
                )
            };
            if let Some(rows) = rows {
                for plan in rows {
                    if let Some(name) = wanted.remove(&plan.name.to_lowercase()) {
                        plans.insert(name, plan);
                    }
                }
            }
        }
        plans
    }

    fn measure(
        &self,
        fs: &dyn iris_core::fs::Fs,
        ticket: &SizeTicket,
        name: &Arc<str>,
        modified: Option<SystemTime>,
        plan: Option<FolderSizePlan>,
    ) -> FolderSize {
        let queue = &self.queue;
        let cancel = &queue.cancel;
        let shared = &ticket.shared;
        if ticket.stale() {
            return FolderSize::Unknown;
        }
        let full = queue.dir.join(&**name);
        let mut plan = plan.unwrap_or_else(|| FolderSizePlan {
            walk: vec![full.clone()],
            ..FolderSizePlan::default()
        });
        let mut slot = None;
        if !plan.walk.is_empty() {
            if queue.policy == SizePolicy::IndexOnly {
                if !cancel.load(Ordering::Relaxed) {
                    ticket.store(Arc::clone(&ticket.path), None, modified);
                }
                return FolderSize::Unknown;
            }
            // Serialize walks per slow volume. An SSD keeps the existing per-path parallelism.
            slot = shared.walk_slot(self.slow_root.as_deref().unwrap_or(&full), cancel);
            if slot.is_none() || ticket.stale() {
                return FolderSize::Unknown;
            }
            if queue.reuse
                && let Some(bytes) = shared.reusable(&full, modified)
            {
                return FolderSize::Known { bytes, fresh: true };
            }
            let mut last = Instant::now();
            for path in &plan.walk {
                if cancel.load(Ordering::Relaxed) {
                    return FolderSize::Unknown;
                }
                let size = iris_core::dirsize::dir_size_filtered(
                    fs,
                    path,
                    SEED_DEPTH,
                    cancel,
                    &mut |sub| {
                        if !cancel.load(Ordering::Relaxed) {
                            ticket.store(
                                key(&sub.path).into(),
                                (!sub.size.partial).then_some(sub.size.bytes),
                                sub.modified,
                            );
                        }
                    },
                    &mut |bytes| {
                        if last.elapsed() >= Duration::from_millis(200)
                            && !cancel.load(Ordering::Relaxed)
                        {
                            self.send(
                                Arc::clone(name),
                                FolderSize::Progress(plan.size.bytes + bytes),
                                None,
                            );
                            last = Instant::now();
                        }
                    },
                    &|path| queue.excluded.allows(path),
                );
                match size {
                    Some(size) => plan.size += size,
                    None if path == &full => {
                        if !cancel.load(Ordering::Relaxed) {
                            ticket.store(Arc::clone(&ticket.path), None, modified);
                        }
                        return FolderSize::Unknown;
                    }
                    None => plan.size.partial = true,
                }
            }
        }
        let bytes = plan.size.bytes;
        if !cancel.load(Ordering::Relaxed) {
            ticket.store(
                Arc::clone(&ticket.path),
                (!plan.size.partial).then_some(bytes),
                modified,
            );
        }
        drop(slot);
        if plan.size.partial && bytes == 0 && plan.size.files == 0 {
            FolderSize::Unknown
        } else if plan.size.partial {
            FolderSize::Partial(bytes)
        } else {
            FolderSize::Known { bytes, fresh: true }
        }
    }

    fn run(
        &mut self,
        fs: &dyn iris_core::fs::Fs,
        index: Option<&IndexService>,
        shared: &Arc<SharedSizes>,
    ) {
        let queue = Arc::clone(&self.queue);
        loop {
            let names: Vec<_> = {
                let mut todo = queue.todo.lock();
                if todo.0.is_empty() {
                    todo.1 = false;
                    break;
                }
                todo.0.iter().map(|(name, _)| Arc::clone(name)).collect()
            };
            if queue.cancel.load(Ordering::Relaxed) {
                break;
            }
            let count = names.len();
            let mut tickets = HashMap::with_capacity(count);
            for name in names {
                if queue.cancel.load(Ordering::Relaxed) {
                    return self.finish();
                }
                tickets.insert(Arc::clone(&name), shared.ticket(&queue.dir.join(&*name)));
            }
            let mut plans = index.map_or_default(|svc| self.plans(svc, shared, tickets.keys()));
            if !plans.is_empty() {
                // Return complete index hits before a slow fallback holds up the list.
                let mut todo = queue.todo.lock();
                let batch = &mut todo.0.make_contiguous()[..count];
                batch.sort_by_key(|(name, _)| plans.get(name).is_none_or(|p| !p.walk.is_empty()));
                drop(todo);
            }
            #[cfg(not(test))]
            let started = Instant::now();
            for _ in 0..count {
                if queue.cancel.load(Ordering::Relaxed) {
                    break;
                }
                let Some((name, modified)) = queue.todo.lock().0.pop_front() else {
                    break;
                };
                let Some(mut ticket) = tickets.remove(&name) else {
                    // A duplicate request for the same row is covered by its first result.
                    continue;
                };
                self.current = Some(Arc::clone(&name));
                let plan = plans.remove(&name);
                ticket.retry = plan.as_ref().is_some_and(|p| p.pending);
                // Give navigation a chance to cancel before touching disk. Never race two
                // scans for the same folder. One short delay per batch, not per row.
                #[cfg(not(test))]
                if queue.policy != SizePolicy::IndexOnly
                    && queue.reuse
                    && plan.as_ref().is_none_or(|p| !p.walk.is_empty())
                    && let Some(wait) = Duration::from_millis(45).checked_sub(started.elapsed())
                {
                    std::thread::sleep(wait);
                }
                let result = self.measure(fs, &ticket, &name, modified, plan);
                self.current = None;
                if !queue.cancel.load(Ordering::Relaxed) {
                    self.send(name, result, Some(ticket));
                }
            }
        }
        self.finish();
    }

    const fn finish(&mut self) {
        self.finished = true;
    }
}

impl Drop for SizeWorker {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        let lost: Vec<Arc<str>> = {
            let mut todo = self.queue.todo.lock();
            // No thread works on the queue anymore: the next request starts one.
            todo.1 = false;
            match self.current.take() {
                Some(name) if self.started => vec![name],
                current => current
                    .into_iter()
                    .chain(todo.0.drain(..).map(|(name, _)| name))
                    .collect(),
            }
        };
        log::warn!(
            "folder sizes stopped in {}: {} left unknown",
            self.queue.dir.display(),
            lost.len()
        );
        for name in lost {
            self.send(name, FolderSize::Unknown, None);
        }
    }
}

impl FolderSizes {
    fn stop(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        if let Some(queue) = self.queue.take() {
            queue.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// Recompute after the listing reloads (F5).
    pub(crate) fn invalidate(&mut self) {
        self.stop();
        self.stale = true;
    }

    /// Drop everything (folder changed or setting turned off).
    fn clear(&mut self) {
        self.stop();
        self.manual = false;
        self.dir = None;
        self.stale = false;
        self.pending.clear();
        self.provisional.clear();
        self.waiting.clear();
        self.seen.clear();
        self.tree_checked = None;
        if !self.sizes.is_empty() {
            self.sizes = Arc::default();
            self.rev += 1;
        }
    }

    /// Whether the sizes are of `dir`'s subfolders.
    pub(crate) fn of(&self, dir: &Path) -> bool {
        self.dir.as_deref() == Some(dir)
    }

    /// Some folders are still being computed.
    pub(crate) fn computing(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Revision of the computed sizes, if any (sorting uses it to decide whether to re-sort).
    pub(crate) fn revision(&self) -> Option<u64> {
        (!self.sizes.is_empty()).then_some(self.rev)
    }

    pub(super) const fn totals_revision(&self) -> (u64, u64) {
        (self.rev, self.freshness)
    }

    /// Current sizes (name -> bytes) for sorting.
    pub(crate) fn snapshot(&self) -> Arc<HashMap<Arc<str>, u64>> {
        Arc::clone(&self.sizes)
    }
}

impl Drop for FolderSizes {
    fn drop(&mut self) {
        self.stop();
    }
}

/// What the Size column shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FolderSize {
    /// Not computed (setting off, network location)
    Unknown,
    /// Done; `fresh` means computed this time (or recently enough to reuse) rather than an old
    /// cached value
    Known {
        bytes: u64,
        fresh: bool,
    },
    /// Still computing (or waiting to be shown) with no old value
    Computing,
    Progress(u64),
    Partial(u64),
}

/// Subfolder names with their modified times, as listed.
type Subfolders = Vec<(Arc<str>, Option<SystemTime>)>;

impl Explorer {
    pub(super) fn offers_size_calculation(&self, cx: &App) -> bool {
        self.size_policy(cx).is_none()
            && !self.search.mode
            && self.model.as_ref().is_some_and(|m| m.complete)
            && self.selection_totals().is_some_and(|t| t.unmeasured > 0)
            && (self.folder_sizes.pending.is_empty()
                || self
                    .selection
                    .names()
                    .any(|name| self.folder_size(name) == FolderSize::Unknown))
    }

    pub(crate) fn calculate_selected_sizes(&mut self, cx: &mut Context<Self>) {
        if !self.offers_size_calculation(cx) {
            return;
        }
        let (Some(model), Some(list)) = (self.model.as_ref(), self.view()) else {
            return;
        };
        let todo: Subfolders = list
            .iter()
            .filter(|e| e.kind == EntryKind::Dir && self.selection.contains(&e.name))
            .filter(|e| self.folder_size(&e.name) == FolderSize::Unknown)
            .map(|e| (Arc::clone(&e.name), e.modified))
            .collect();
        if todo.is_empty() {
            return;
        }
        if !self.folder_sizes.manual || !self.folder_sizes.of(&model.path) {
            self.folder_sizes.clear();
            self.folder_sizes.manual = true;
            self.folder_sizes.checked_version = model.version;
            self.folder_sizes.dir = Some(model.path.clone());
            self.folder_sizes.queue = Some(Arc::new(SizeQueue {
                dir: model.path.clone(),
                reuse: false,
                cancel: AtomicBool::new(false),
                todo: Mutex::default(),
                job: self.folder_sizes.generation,
                policy: SizePolicy::Smart,
                manual: true,
                excluded: Exclusions::default(),
            }));
        }
        self.folder_sizes
            .pending
            .extend(todo.iter().map(|(name, _)| Arc::clone(name)));
        self.enqueue_sizes(todo, cx);
        cx.notify();
    }

    fn size_policy(&self, cx: &App) -> Option<SizePolicy> {
        let s = &cx
            .try_global::<crate::settings::GlobalSettings>()?
            .0
            .read(cx)
            .settings;
        (s.folder_sizes
            && !self.model.as_ref().is_some_and(|m| {
                s.search_excluded
                    .iter()
                    .any(|p| iris_core::path::is_within(&m.path, p))
            }))
        .then_some(s.folder_size_policy)
    }

    /// Before each render: once the current folder is listed, look up what is known and hand
    /// what isn't to the worker (the ones on screen, selected, or all when sorting by size).
    pub(super) fn sync_folder_sizes(&mut self, cx: &mut Context<Self>) {
        let mode = self.size_policy(cx);
        let calculate = mode.is_some();
        let policy = mode.unwrap_or_default();
        if calculate != self.folder_sizes.shared.is_some() {
            self.folder_sizes.shared = calculate.then(|| shared(cx));
        }
        let on = calculate && !self.search.mode;
        if self.folder_sizes.manual {
            if !on
                && !self.search.mode
                && !self.folder_sizes.stale
                && self.folder_sizes.dir.as_deref() == self.model.as_ref().map(|m| m.path.as_path())
                && self
                    .model
                    .as_ref()
                    .is_some_and(|m| m.version == self.folder_sizes.checked_version)
            {
                return;
            }
            self.folder_sizes.clear();
            self.ensure_sorted(cx);
        }
        let shown = self.model.as_ref().map(|m| m.path.as_path());
        // Folder changed (or turned off): drop the previous folder's sizes, or same-named
        // subfolders would show wrong values.
        if self.folder_sizes.dir.is_some() && (!on || self.folder_sizes.dir.as_deref() != shown) {
            self.folder_sizes.clear();
            self.ensure_sorted(cx);
        }
        if !on {
            return;
        }
        let Some(model) = self.model.as_ref().filter(|m| m.complete) else {
            return;
        };
        if self.folder_sizes.dir.as_deref() == Some(model.path.as_path())
            && !self.folder_sizes.stale
            && self
                .folder_sizes
                .queue
                .as_ref()
                .is_some_and(|q| q.policy == policy && q.excluded.paths.iter().eq(exclusions(cx)))
        {
            self.refresh_changed_sizes();
            self.refresh_outdated_sizes(cx);
            self.track_expanded_folders(cx);
            self.request_needed_sizes(cx);
            return;
        }
        let path = model.path.clone();
        // Skip network locations; while the local check is still running, wait (it redraws when
        // done).
        if !self.media.update(cx, |m, _| m.media_allowed(&path)) {
            return;
        }
        let excluded = Exclusions::new(cx);
        let dirs: Subfolders = model
            .entries
            .iter()
            .filter(|e| e.kind == EntryKind::Dir)
            .filter(|e| excluded.allows_row(&path, &e.name))
            .map(|e| (Arc::clone(&e.name), e.modified))
            .collect();
        self.folder_sizes.checked_version = model.version;
        self.folder_sizes.stop();
        // F5 walks everything again; otherwise recent sizes are used as they are.
        let reuse = !std::mem::take(&mut self.folder_sizes.stale);
        let shared = shared(cx);
        shared.configure(&excluded);
        // Read before the sizes are, so one marked meanwhile is seen at the next look.
        self.folder_sizes.outdated_seen = shared.outdated_rev.load(Ordering::Relaxed);
        let mut sizes = HashMap::new();
        let mut waiting = HashMap::new();
        for (name, modified) in &dirs {
            let known = shared.get(&path.join(&**name));
            if let Some(known) = known {
                sizes.insert(Arc::clone(name), known.bytes);
            }
            if !(reuse && known.is_some_and(|k| k.reusable(*modified))) {
                waiting.insert(Arc::clone(name), *modified);
            }
        }
        self.folder_sizes.sizes = Arc::new(sizes);
        self.folder_sizes.rev += 1;
        self.folder_sizes.pending.clear();
        self.folder_sizes.provisional.clear();
        self.folder_sizes.waiting = waiting;
        self.folder_sizes.seen = dirs.into_iter().collect();
        self.folder_sizes.tree_checked = None;
        self.folder_sizes.dir = Some(path.clone());
        self.folder_sizes.queue = Some(Arc::new(SizeQueue {
            dir: path,
            reuse,
            cancel: AtomicBool::new(false),
            todo: Mutex::default(),
            job: self.folder_sizes.generation,
            policy,
            manual: false,
            excluded,
        }));
        self.track_expanded_folders(cx);
        // With previous values, sort by them first when sorting by size.
        self.ensure_sorted(cx);
        self.request_needed_sizes(cx);
    }

    /// Hands waiting subfolders to the worker when something needs them: sorting by size (all),
    /// or a selection total (the selected ones). Those on screen are asked for by the list itself
    /// ([`Self::folder_sizes_shown`]).
    fn request_needed_sizes(&mut self, cx: &mut Context<Self>) {
        if self.folder_sizes.waiting.is_empty() {
            return;
        }
        let names: Vec<Arc<str>> = if self.sort.uses(iris_core::SortColumn::Size) {
            // In the list's order (the worker takes one at a time): a map's order was random, so
            // a slow folder could come first and hold up the rest at random.
            let in_list: Vec<Arc<str>> = self.model.as_ref().map_or_default(|m| {
                m.entries
                    .iter()
                    .filter(|e| self.folder_sizes.waiting.contains_key(&e.name))
                    .map(|e| Arc::clone(&e.name))
                    .collect()
            });
            // Anything waiting that the listing no longer has goes last. Not the rows of expanded
            // folders: the sort doesn't use them, so they are computed once on screen.
            let listed: std::collections::HashSet<&Arc<str>> = in_list.iter().collect();
            let rest: Vec<Arc<str>> = self
                .folder_sizes
                .waiting
                .keys()
                .filter(|n| !listed.contains(n) && iris_core::tree::parent(n).is_none())
                .cloned()
                .collect();
            drop(listed);
            let mut names = in_list;
            names.extend(rest);
            names
        } else {
            // Through what is waiting, which gets shorter, not the selection, which can be
            // every file of a big folder.
            let waiting = self.folder_sizes.waiting.keys();
            waiting
                .filter(|n| self.selection.contains(n))
                .cloned()
                .collect()
        };
        self.request_sizes(names, cx);
    }

    /// The list is drawing rows `range` of `entries`: subfolders among them that are still
    /// waiting get computed next.
    pub(super) fn folder_sizes_shown(
        &mut self,
        entries: &[iris_core::Entry],
        range: std::ops::Range<usize>,
        cx: &mut Context<Self>,
    ) {
        if self.folder_sizes.waiting.is_empty() {
            return;
        }
        // The list may ask for rows past the end.
        let end = range.end.min(entries.len());
        let shown: Vec<Arc<str>> = entries
            .get(range.start.min(end)..end)
            .unwrap_or_default()
            .iter()
            .filter(|e| self.folder_sizes.waiting.contains_key(&e.name))
            .map(|e| Arc::clone(&e.name))
            .collect();
        if shown.is_empty() {
            return;
        }
        // Not while drawing: the worker's results come back as events anyway.
        let this = cx.entity().downgrade();
        cx.defer(move |cx| {
            let _ = this.update(cx, |this, cx| this.request_sizes(shown, cx));
        });
    }

    /// Moves `names` from waiting to the worker's queue, starting the worker if it is idle.
    fn request_sizes(&mut self, names: Vec<Arc<str>>, cx: &mut Context<Self>) {
        let mut todo: Subfolders = Vec::new();
        for name in names {
            if self
                .folder_sizes
                .dir
                .as_ref()
                .is_some_and(|d| iris_core::watches::held(&d.join(&*name)))
            {
                continue;
            }
            let Some(modified) = self.folder_sizes.waiting.remove(&name) else {
                continue;
            };
            self.folder_sizes.pending.insert(Arc::clone(&name));
            todo.push((name, modified));
        }
        if todo.is_empty() {
            return;
        }
        self.enqueue_sizes(todo, cx);
    }

    fn enqueue_sizes(&mut self, todo: Subfolders, cx: &mut App) {
        let Some(queue) = self.folder_sizes.queue.clone() else {
            return;
        };
        let start = {
            let mut guard = queue.todo.lock();
            guard.0.extend(todo);
            !std::mem::replace(&mut guard.1, true)
        };
        if start {
            self.start_size_worker(queue, cx);
        }
    }

    pub(super) fn forget_removed_sizes(&mut self, delta: &iris_core::Delta, cx: &mut App) {
        let sizes = &mut self.folder_sizes;
        let Some(dir) = sizes.dir.as_ref() else {
            return;
        };
        let mut reset = false;
        let mut changed = false;
        let cache = shared(cx);
        for name in &delta.removed {
            if sizes.seen.contains_key(name)
                || (sizes.manual
                    && (sizes.pending.contains(name) || sizes.sizes.contains_key(name)))
            {
                cache.forget_branch(&dir.join(&**name));
                reset = true;
            }
        }
        // A watcher can coalesce deletion and recreation into a single upsert.
        // A busy directory must not restart every other row's worker on each update.
        for entry in &delta.upserts {
            let name = &entry.name;
            if !sizes.seen.contains_key(name) {
                continue;
            }
            cache.forget_branch(&dir.join(&**name));
            if entry.kind != EntryKind::Dir {
                reset = true;
                continue;
            }
            sizes.seen.insert(Arc::clone(name), entry.modified);
            if !sizes.pending.contains(name) {
                sizes.waiting.insert(Arc::clone(name), entry.modified);
            }
            changed = true;
        }
        if reset {
            sizes.clear();
        } else if changed {
            sizes.freshness += 1;
        }
        if reset || changed {
            cx.set_global(SizesOutdated);
        }
    }

    /// Listing changed (watcher saw adds or edits): recompute new subfolders and ones whose mtime
    /// changed.
    fn refresh_changed_sizes(&mut self) {
        let Some(model) = self.model.as_ref() else {
            return;
        };
        if model.version == self.folder_sizes.checked_version {
            return;
        }
        self.folder_sizes.checked_version = model.version;
        let Some(queue) = &self.folder_sizes.queue else {
            return;
        };
        let changed: Subfolders = model
            .entries
            .iter()
            .filter(|e| e.kind == EntryKind::Dir)
            .filter(|e| self.folder_sizes.seen.get(&e.name) != Some(&e.modified))
            .filter(|e| queue.excluded.allows_row(&model.path, &e.name))
            .map(|e| (Arc::clone(&e.name), e.modified))
            .collect();
        if changed.is_empty() {
            return;
        }
        self.folder_sizes.freshness += 1;
        self.folder_sizes.seen.extend(changed.iter().cloned());
        // Like the rest: computed once on screen (or needed by the sort or the selection).
        self.folder_sizes.waiting.extend(
            changed
                .into_iter()
                .filter(|(name, _)| !self.folder_sizes.pending.contains(name)),
        );
    }

    /// Sizes shown that went out of date since the last look (#1349): something changed deep
    /// inside a subfolder, which no change in this listing shows, and another tab's watcher, or an
    /// operation, marked its cached size. They are walked again like any other size that waits:
    /// once on screen, or needed by the sort or the selection, and show the old value meanwhile.
    /// A load per frame when nothing changed.
    fn refresh_outdated_sizes(&mut self, cx: &mut App) {
        let Some(dir) = self.folder_sizes.dir.clone() else {
            return;
        };
        let shared = shared(cx);
        let rev = shared.outdated_rev.load(Ordering::Relaxed);
        if rev == self.folder_sizes.outdated_seen {
            return;
        }
        let previous = std::mem::replace(&mut self.folder_sizes.outdated_seen, rev);
        let volume = crate::global_search::drive_of(&dir);
        let changed = |revs: &HashMap<Option<char>, u64>| {
            [None, volume]
                .iter()
                .any(|v| revs.get(v).is_some_and(|r| *r > previous))
        };
        let ready = {
            let cache = shared.cache.lock();
            if !changed(&cache.changes) {
                return;
            }
            changed(&cache.ready)
        };
        let index_only = self
            .folder_sizes
            .queue
            .as_ref()
            .is_some_and(|q| q.policy == SizePolicy::IndexOnly);
        let mut stale = Vec::new();
        {
            for (name, modified) in &self.folder_sizes.seen {
                // Already being worked out, or waiting to be.
                if self.folder_sizes.pending.contains(name)
                    || self.folder_sizes.waiting.contains_key(name)
                {
                    continue;
                }
                let old = self.folder_sizes.sizes.get(name);
                if (ready && index_only && old.is_none())
                    || shared.lookup(&dir.join(&**name)).is_some_and(|k| {
                        k.outdated
                            || (k.unavailable && old.is_some())
                            || (k.reusable(*modified) && old.is_some_and(|v| *v != k.bytes))
                    })
                {
                    stale.push((Arc::clone(name), *modified));
                }
            }
        }
        if !stale.is_empty() {
            self.folder_sizes.freshness += 1;
            self.folder_sizes.waiting.extend(stale);
        }
    }

    /// The folders inside expanded folders (the Details view's tree, #1193) get sizes too, like
    /// the folder's own subfolders: their rows are named by their path from the folder shown, so
    /// they go in the same tables without meeting a subfolder's name. What the cache knows is shown
    /// at once (a walk of the subfolder above already kept the levels below it); the rest is
    /// computed once on screen or selected. Looked at only when an expansion or a listing changes,
    /// not on every render.
    fn track_expanded_folders(&mut self, cx: &mut App) {
        let Some(version) = self.model.as_ref().map(|m| m.version) else {
            return;
        };
        let mark = (self.tree_revision(), version);
        if self.folder_sizes.tree_checked == Some(mark) {
            return;
        }
        self.folder_sizes.tree_checked = Some(mark);
        let (Some(dir), Some(queue)) = (
            self.folder_sizes.dir.clone(),
            self.folder_sizes.queue.clone(),
        ) else {
            return;
        };
        let Some(entries) = self.tree_view() else {
            return;
        };
        let shared = shared(cx);
        let mut changed = false;
        for entry in entries
            .iter()
            .filter(|e| e.kind == EntryKind::Dir && iris_core::tree::parent(&e.name).is_some())
        {
            if self.folder_sizes.seen.get(&entry.name) == Some(&entry.modified)
                || !queue.excluded.allows_row(&dir, &entry.name)
            {
                continue;
            }
            let name = Arc::clone(&entry.name);
            self.folder_sizes
                .seen
                .insert(Arc::clone(&name), entry.modified);
            let known = shared.get(&dir.join(&*name));
            if let Some(known) = known {
                Arc::make_mut(&mut self.folder_sizes.sizes).insert(Arc::clone(&name), known.bytes);
                changed = true;
            }
            if !(queue.reuse && known.is_some_and(|k| k.reusable(entry.modified))) {
                self.folder_sizes.waiting.insert(name, entry.modified);
            }
        }
        if changed {
            self.folder_sizes.rev += 1;
        }
    }

    /// Computes the queued subfolders on a background thread, from the index when it covers the
    /// folder, otherwise one by one by walking. Quits when the queue is empty.
    fn start_size_worker(&self, queue: Arc<SizeQueue>, cx: &mut App) {
        let fs = Arc::clone(&self.services.fs);
        let index = crate::global_search::GlobalSearch::local_service(cx, &queue.dir);
        let shared = shared(cx);
        // Made out here so that a thread that can't start reports its folders too.
        let shell = std::sync::Arc::clone(&self.services.shell);
        let mut worker = SizeWorker {
            slow_root: None,
            queue,
            tx: self.events_tx.clone(),
            started: false,
            current: None,
            finished: false,
        };
        spawn_thread("folder-sizes", move || {
            worker.started = true;
            // Not in tests: a lowest-priority thread can starve for many seconds while the whole
            // suite saturates the CPU, and the tests wait on it with a wall-clock deadline.
            #[cfg(not(test))]
            crate::platform::sys::lower_io_priority();
            let dir = &worker.queue.dir;
            if !iris_core::remote::is_remote(dir)
                && !iris_core::fs::is_network_path(dir)
                && !shell.solid_state(dir)
            {
                // Partitions on one physical disk share a walk slot.
                let device = shell.drive_key(dir);
                worker.slow_root = if device.is_empty() {
                    dir.ancestors().last().map(Path::to_path_buf)
                } else {
                    Some(PathBuf::from(device))
                };
            }
            worker.run(fs.as_ref(), index.as_deref(), &shared);
        });
    }

    // Wait for a quiet period without holding a worker thread or a walk slot.
    // Keep a ticket live during the delay so further changes coalesce, even
    // before this row has ever had a cache entry.
    fn retry_size(&self, name: Arc<str>, cx: &mut Context<Self>) {
        let Some(queue) = self.folder_sizes.queue.clone() else {
            return;
        };
        let shared = shared(cx);
        let path = queue.dir.join(&*name);
        let mut watch = shared.ticket(&path);
        cx.spawn(async move |this, cx| {
            let mut delay = Duration::from_millis(500);
            loop {
                cx.background_executor().timer(delay).await;
                if queue.cancel.load(Ordering::Relaxed) {
                    return;
                }
                if !watch.stale() {
                    break;
                }
                watch = shared.ticket(&path);
                delay = (delay * 2).min(Duration::from_secs(4));
            }
            let _ = this.update(cx, |this, cx| {
                if this.folder_sizes.generation == queue.job
                    && this.folder_sizes.pending.contains(&name)
                {
                    let modified = this.folder_sizes.seen.get(&name).copied().flatten();
                    this.enqueue_sizes(vec![(name, modified)], cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn handle_folder_size(
        &mut self,
        job: u64,
        name: Arc<str>,
        size: FolderSize,
        ticket: Option<&SizeTicket>,
        cx: &mut Context<Self>,
    ) {
        if self
            .folder_sizes
            .queue
            .as_ref()
            .is_none_or(|q| q.job != job)
        {
            return;
        }
        if ticket.is_some_and(SizeTicket::stale) {
            // A change arrived while planning, walking, or waiting in the UI channel.
            // Keep the row pending until a new snapshot answers it.
            self.folder_sizes.provisional.remove(&name);
            self.retry_size(name, cx);
            cx.notify();
            return;
        }
        if matches!(size, FolderSize::Progress(_)) {
            self.folder_sizes.provisional.insert(name, size);
            cx.notify();
            return;
        }
        let stamp = self.folder_sizes.totals_revision();
        let old_size = self.folder_size(&name);
        self.folder_sizes.pending.remove(&name);
        self.folder_sizes.freshness += 1;
        self.folder_sizes.provisional.remove(&name);
        let bytes = match size {
            FolderSize::Known { bytes, .. } => Some(bytes),
            FolderSize::Partial(_) => {
                self.folder_sizes
                    .provisional
                    .insert(Arc::clone(&name), size);
                None
            }
            _ => None,
        };
        let before = self.folder_sizes.sizes.get(&name).copied();
        if before != bytes {
            // Same as the last value: leave it so no re-sort is needed.
            let sizes = Arc::make_mut(&mut self.folder_sizes.sizes);
            match bytes {
                Some(bytes) => sizes.insert(Arc::clone(&name), bytes),
                None => sizes.remove(&name),
            };
            self.folder_sizes.rev += 1;
        }
        self.selected_size_changed(&name, stamp, old_size);
        // A worker that stopped on a folder (see `SizeWorker`) left the rest queued: go on.
        if let Some(queue) = self.folder_sizes.queue.clone() {
            let restart = {
                let mut todo = queue.todo.lock();
                let idle = !todo.0.is_empty() && !todo.1;
                todo.1 |= idle;
                idle
            };
            if restart {
                self.start_size_worker(queue, cx);
            }
        }
        // Re-sort when sorting by size (always once when everything is done).
        self.ensure_sorted(cx);
        cx.notify();
    }

    /// The watcher saw a change in the folder shown: cached sizes of it and the folders above it
    /// are out of date.
    pub(super) fn folder_contents_changed(&self, cx: &mut App) {
        if let Some(path) = self.model.as_ref().map(|m| m.path.as_path()) {
            outdate(std::iter::once(path.to_owned()), cx);
            self.media
                .update(cx, |media, cx| media.folder_preview_changed(path, cx));
        }
    }

    #[cfg(test)]
    pub(crate) fn folder_sizes_computing(&self) -> bool {
        self.folder_sizes.computing()
    }

    /// How many subfolders were handed to the worker and are not computed yet.
    #[cfg(test)]
    pub(crate) fn folder_sizes_pending(&self) -> usize {
        self.folder_sizes.pending.len()
    }

    /// The folder sizes' bookkeeping, for a test that timed out waiting on them.
    #[cfg(test)]
    pub(crate) fn folder_sizes_state(&self) -> String {
        let f = &self.folder_sizes;
        let queue = f.queue.as_ref().map(|q| {
            let (todo, running) = {
                let t = q.todo.lock();
                (
                    t.0.iter().map(|x| Arc::clone(&x.0)).collect::<Vec<_>>(),
                    t.1,
                )
            };
            let cancel = q.cancel.load(Ordering::Relaxed);
            format!("todo={todo:?} running={running} cancel={cancel}")
        });
        format!(
            "dir={:?} sizes={:?} pending={:?} waiting={:?} stale={} queue={queue:?} rev={}",
            f.dir,
            f.sizes,
            f.pending,
            f.waiting.keys().collect::<Vec<_>>(),
            f.stale,
            f.rev
        )
    }

    /// What the Size column shows for subfolder `name`.
    pub(crate) fn folder_size(&self, name: &str) -> FolderSize {
        if self.folder_sizes.dir.is_none() {
            return FolderSize::Unknown;
        }
        let pending = self.folder_sizes.pending.contains(name)
            || self.folder_sizes.waiting.contains_key(name);
        if let Some(&size) = self.folder_sizes.provisional.get(name) {
            return size;
        }
        match self.folder_sizes.sizes.get(name) {
            Some(&bytes) => FolderSize::Known {
                bytes,
                fresh: !pending,
            },
            None if pending => FolderSize::Computing,
            None => FolderSize::Unknown,
        }
    }

    /// What the Size column shows for a search hit that is a folder: the size the app knows from
    /// a list that worked it out, in this tab or another. Nothing is walked for a hit, as a
    /// search can find folders all over the disks, anew with every character typed.
    pub(super) fn hit_size(&self, hit: &iris_core::SearchHit) -> FolderSize {
        let Some(shared) = &self.folder_sizes.shared else {
            return FolderSize::Unknown;
        };
        let is_folder = hit.entry.kind == EntryKind::Dir;
        let Some(results) = self.search.results.as_ref().filter(|_| is_folder) else {
            return FolderSize::Unknown;
        };
        let known = shared.get(&results.root.join(&*hit.rel));
        known.map_or(FolderSize::Unknown, |known| FolderSize::Known {
            bytes: known.bytes,
            // Nothing works it out again here, so one a list would is shown as out of date.
            fresh: known.reusable_to_the_second(hit.entry.modified),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn removing_a_branch_retires_seeded_totals_and_pending_descendants() {
        let shared = Arc::new(SharedSizes::default());
        let root = Path::new(r"C:\Folder");
        let sub = root.join("sub");
        let sibling = Path::new(r"C:\Folder2");
        for path in [root, &sub, sibling] {
            shared.put(path, 10, None);
        }
        let stale = shared.ticket(&sub);
        shared.forget_branch(root);
        stale.store(Arc::clone(&stale.path), Some(10), None);
        assert!(shared.get(root).is_none());
        assert!(shared.get(&sub).is_none());
        assert_eq!(shared.reusable(sibling, None), Some(10));
    }

    #[test]
    fn stale_plan_cannot_replace_a_newer_total_or_seed_descendants() {
        let shared = Arc::new(SharedSizes::default());
        let path = Path::new(r"C:\Folder");
        let sub = path.join("sub");
        shared.put(path, 10, None);
        let previous = shared.ticket(path);
        assert!(shared.outdate_with_ancestors(Path::new(r"c:\FOLDER\sub")));
        assert!(previous.stale());
        assert_eq!(shared.reusable(path, None), None);
        let next = shared.ticket(path);
        next.store(Arc::clone(&next.path), Some(99), None);
        previous.store(Arc::clone(&previous.path), Some(10), None);
        previous.store(key(&sub).into(), Some(1), None);
        assert_eq!(shared.reusable(Path::new(r"c:\folder"), None), Some(99));
        assert!(shared.get(&sub).is_none());
        drop(previous);
        assert!(!next.stale());
        drop(next);
        assert!(shared.cache.lock().active.is_empty());
    }

    #[test]
    fn partial_and_unknown_results_retire_an_old_exact_value() {
        let fs = iris_core::fake::FakeFs::new();
        let shared = Arc::new(SharedSizes::default());
        let path = Path::new(r"C:\Folder");
        let worker = SizeWorker {
            slow_root: None,
            queue: Arc::new(SizeQueue {
                job: 1,
                policy: SizePolicy::Smart,
                manual: false,
                excluded: Exclusions::default(),
                dir: PathBuf::from(r"C:\"),
                reuse: false,
                cancel: AtomicBool::new(false),
                todo: Mutex::default(),
            }),
            tx: flume::unbounded().0,
            started: true,
            current: None,
            finished: true,
        };
        let ticket = shared.ticket(path);
        let name = Arc::from("Folder");
        shared.put(path, 10, None);
        let mut partial = FolderSizePlan::default();
        partial.size.bytes = 5;
        partial.size.partial = true;
        assert_eq!(
            worker.measure(&*fs, &ticket, &name, None, Some(partial)),
            FolderSize::Partial(5)
        );
        assert!(shared.get(path).is_none());
        shared.put(path, 10, None);
        assert_eq!(
            worker.measure(&*fs, &ticket, &name, None, None),
            FolderSize::Unknown
        );
        assert!(shared.get(path).is_none());
        assert_eq!(shared.cache.lock().order.len(), 1);
    }

    #[test]
    fn cache_evicts_one_old_key_without_duplicating_updates() {
        let mut cache = Cache::default();
        for i in 0..=CACHE_MAX {
            let key: Arc<str> = i.to_string().into();
            cache.store(Arc::clone(&key), Some(1), None);
            cache.store(key, Some(2), None);
        }
        assert_eq!(cache.order.len(), CACHE_MAX);
        assert_eq!(cache.known.len(), CACHE_MAX);
        assert!(!cache.known.contains_key("0"));
        assert_eq!(cache.known["1"].bytes, 2);
    }

    #[test]
    fn walks_are_limited_app_wide() {
        let shared = Arc::new(SharedSizes::default());
        let running = Arc::new(AtomicUsize::new(0));
        let most = Arc::new(AtomicUsize::new(0));
        let threads: Vec<_> = (0..6)
            .map(|i| {
                let (shared, running, most) =
                    (Arc::clone(&shared), Arc::clone(&running), Arc::clone(&most));
                std::thread::spawn(move || {
                    let never = AtomicBool::new(false);
                    let path = PathBuf::from(i.to_string());
                    let _slot = shared.walk_slot(&path, &never).unwrap();
                    let now = running.fetch_add(1, Ordering::SeqCst) + 1;
                    most.fetch_max(now, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(50));
                    running.fetch_sub(1, Ordering::SeqCst);
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        assert_eq!(most.load(Ordering::SeqCst), WALKS_AT_ONCE);

        // A waiting walk gives up once its folder is left.
        let paths = [Path::new("a"), Path::new("b")];
        let held: Vec<_> = paths
            .iter()
            .map(|p| shared.walk_slot(p, &AtomicBool::new(false)).unwrap())
            .collect();
        assert!(
            shared
                .walk_slot(Path::new("c"), &AtomicBool::new(true))
                .is_none()
        );
        drop(held);
    }

    #[test]
    fn concurrent_tabs_share_the_same_walk() {
        let shared = SharedSizes::default();
        let reads = AtomicUsize::new(0);
        let path = Path::new(r"C:\folder");
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    let _slot = shared.walk_slot(path, &AtomicBool::new(false)).unwrap();
                    if shared.reusable(path, None).is_none() {
                        reads.fetch_add(1, Ordering::Relaxed);
                        std::thread::sleep(Duration::from_millis(15));
                        shared.put(path, 10, None);
                    }
                });
            }
        });
        assert_eq!(reads.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn changes_outdate_the_folder_and_its_ancestors() {
        let shared = SharedSizes::default();
        for p in [r"C:\u", r"C:\u\a", r"C:\u\a\b", r"C:\u\c"] {
            shared.put(Path::new(p), 1, None);
        }
        shared.outdate_with_ancestors(Path::new(r"C:\u\a\b"));
        // Walked again, but the last value is still there to show.
        assert_eq!(shared.get(Path::new(r"C:\u\a")).map(|k| k.bytes), Some(1));
        let left: Vec<bool> = [r"C:\u", r"C:\u\a", r"C:\u\a\b", r"C:\u\c"]
            .iter()
            .map(|p| shared.reusable(Path::new(p), None).is_some())
            .collect();
        assert_eq!(left, [false, false, false, true]);
        // A changed modified time means changed direct contents.
        let at = Some(SystemTime::now());
        assert_eq!(shared.reusable(Path::new(r"C:\u\c"), at), None);
    }
}
