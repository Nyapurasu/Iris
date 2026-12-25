//! Global search is enabled by default. A disabled service must never start from a query.
//!
//! - Local volumes have separate caches under the directory next to
//!   `%LOCALAPPDATA%\Iris\index.bin`.
//! - The walk runs on a background thread at lowest I/O priority (`THREAD_MODE_BACKGROUND_BEGIN`).
//!   A hard disk is walked by one thread, depth first, one partition after the other
//!   ([`root_drives`], #1329).
//! - Core logic is in `iris_core::index_service`; this module handles toggling, status and
//!   dispatching queries.
//! - With the optional background service (`iris-indexd`) installed, NTFS drives update live from
//!   the USN journal and changes made while closed are caught up on next start. Install/remove goes
//!   through UAC.
//! - Network locations (SMB shares, mapped drives) are indexed too while "add network drives and
//!   recently opened shares automatically" is on (`Settings::search_network_auto`, the default),
//!   except WebDAV ones (SharePoint libraries and the like): walking those whole gets the
//!   connection dropped (#1592), so they only join when added by hand. Each location can be opted
//!   in or out from the sidebar context menu (`Settings::search_network`,
//!   `Settings::search_network_excluded`) and gets its own index and cache file, so a slow or offline share
//!   never holds up local drives. Unreachable shares use the last cache (no rebuild, results stay)
//!   and are probed again when Iris regains focus. Full rewalks happen at most daily; otherwise the
//!   watcher keeps them current. A share reached both through a mapped drive and as
//!   `\\server\share` is indexed once.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Weak;
mod catalog;
mod local;
pub(crate) mod pace;
use local::Local;

/// Captured before dispatch. Only worker threads query the device identity.
#[derive(Clone, Default)]
pub(crate) struct VolumeGuard(Vec<(PathBuf, String)>);
impl VolumeGuard {
    pub(crate) fn capture(cx: &App) -> Self {
        GlobalSearch::global(cx).map_or_default(|g| {
            Self(
                g.read(cx)
                    .slots()
                    .iter()
                    .filter(|s| s.external)
                    .map(|s| (s.root.clone(), s.id.clone()))
                    .collect(),
            )
        })
    }
    pub(crate) fn check(&self, paths: &[PathBuf]) -> std::io::Result<()> {
        self.check_with(paths, |p| {
            crate::platform::sys::index_volume(p).map(|v| v.0)
        })
    }
    fn check_with(
        &self,
        paths: &[PathBuf],
        identity: impl Fn(&Path) -> Option<String>,
    ) -> std::io::Result<()> {
        for (root, id) in &self.0 {
            if paths.iter().any(|p| iris_core::path::is_within(p, root))
                && identity(root).as_ref() != Some(id)
            {
                return Err(std::io::Error::from_raw_os_error(1167));
            }
        }
        Ok(())
    }
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{App, AppContext, Context, Entity, Global, Subscription, Task};
use iris_core::Fs;
use iris_core::index::{IndexHit, ItemSink, RootDrive};
use iris_core::index_query::{self as iq, NameMatch};
use iris_core::index_service::{
    FolderActivity, IndexOptions, IndexService, IndexStatus, ScanSchedule, UpdatePolicy,
};
use iris_core::journal::Journal;

use crate::settings::SettingsStore;
use crate::shell::{PlaceKind, Shell};

/// Visited items at most added to one query's results.
const FRECENT_MAX: usize = 32;

/// Ranking signals: the visit history plus the profile and system folders (from the environment,
/// read once).
fn rank_signals(
    history: Option<Arc<iris_core::frecency::FrecencySnapshot>>,
) -> iris_core::rank::RankSignals {
    static FOLDERS: std::sync::OnceLock<(Option<PathBuf>, Vec<PathBuf>)> =
        std::sync::OnceLock::new();
    let (home, system) = FOLDERS.get_or_init(|| {
        let var = |name: &str| std::env::var_os(name).map(PathBuf::from);
        let home = var("USERPROFILE");
        let mut system: Vec<PathBuf> = [
            "SystemRoot",
            "ProgramFiles",
            "ProgramFiles(x86)",
            "ProgramData",
        ]
        .into_iter()
        .filter_map(var)
        .collect();
        if let Some(home) = &home {
            system.push(home.join("AppData"));
        }
        (home, system)
    });
    iris_core::rank::RankSignals::new(history, home.as_deref(), system)
}

/// Which roots to index.
#[derive(Clone)]
pub(crate) enum Roots {
    /// Local fixed drives (discovered in the background)
    LocalDrives,
    /// Explicit roots (tests)
    #[cfg_attr(not(test), expect(dead_code, reason = "only tests use fixed roots"))]
    Fixed(Vec<PathBuf>),
}

/// Most items one network location's index holds. A share can be far larger than anyone searches
/// (a NAS with years of files), and walking all of it keeps the NAS and Iris busy for hours.
const NET_MAX_ITEMS: usize = 2_000_000;
/// Folders of one network location listed at once while indexing it. Listing a folder on a share
/// is a round trip that the server answers from its disks: one at a time, a share of 1.4 million
/// items took eight minutes; eight at once (with large fetches) take a little over three.
const NET_THREADS: usize = 8;

/// The network locations' index services, for searches on background threads (see
/// [`indexed_tree`]).
static NET_SERVICES: parking_lot::RwLock<Vec<Arc<IndexService>>> =
    parking_lot::RwLock::new(Vec::new());

/// The local drives' index service, for searches on background threads (see [`indexed_tree`]).
/// Weak: turning global search off drops the service, and with it this.
static LOCAL_SERVICE: parking_lot::RwLock<Vec<Weak<IndexService>>> =
    parking_lot::RwLock::new(Vec::new());

/// Everything below `dir` from the index of the drive or network location it is in, handed to
/// `found` as found, so a search there doesn't walk all of it (#563); `None` when no current
/// index covers it. Background threads only.
pub(crate) fn indexed_tree(
    dir: &std::path::Path,
    show_hidden: bool,
    cancel: &AtomicBool,
    found: &mut ItemSink<'_>,
) -> Option<iris_core::index::IndexedTree> {
    let mut services = NET_SERVICES.read().clone();
    services.extend(LOCAL_SERVICE.read().iter().filter_map(Weak::upgrade));
    let mut handed = false;
    for service in services {
        let tree = service.items_under(dir, show_hidden, cancel, &mut |rel, entry| {
            handed = true;
            found(rel, entry)
        });
        // Once one handed over items, it was the one covering `dir`, even if it stopped.
        if tree.is_some() || handed {
            return tree;
        }
    }
    None
}

pub(crate) fn indexed_filenames(
    dir: &Path,
    show_hidden: bool,
    cancel: &AtomicBool,
    found: &mut ItemSink<'_>,
) -> Option<iris_core::index::IndexedTree> {
    // Draft and combined searches also ask for names below a share. Use the
    // current network tree before falling back to a recursive directory walk.
    if iris_core::fs::is_network_path(dir) {
        return indexed_tree(dir, show_hidden, cancel, found);
    }
    let services = LOCAL_SERVICE.read().clone();
    services
        .iter()
        .filter_map(Weak::upgrade)
        .find_map(|s| s.indexed_items_under(dir, show_hidden, cancel, found))
}

pub(crate) fn live_indexes() -> Vec<Arc<IndexService>> {
    let mut services: Vec<_> = LOCAL_SERVICE
        .read()
        .iter()
        .filter_map(Weak::upgrade)
        .collect();
    services.extend(NET_SERVICES.read().iter().cloned());
    services
}

#[derive(Default)]
pub(crate) struct SearchArea {
    pub(crate) best: iq::BestBy,
    pub(crate) folder: Option<PathBuf>,
    pub(crate) below_only: bool,
    pub(crate) show_hidden: bool,
}

/// Index of one network location.
pub(crate) struct NetIndex {
    pub(crate) root: PathBuf,
    service: Option<Arc<IndexService>>,
    pub(crate) status: IndexStatus,
    /// Unreachable at last probe (using the cache, not updating)
    pub(crate) offline: bool,
    /// Opened during this session (the NAS is awake); only then is it watched and updated,
    /// otherwise the cache is used
    pub(crate) awake: bool,
    worker: Option<Task<()>>,
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "index options and service state are independent"
)]
pub(crate) struct GlobalSearch {
    /// Network locations added by the user (same order as settings)
    pub(crate) net: Vec<NetIndex>,
    /// Skip build and package cache folders (from settings)
    skip_build_dirs: bool,
    spelling: iris_core::Transliteration,
    /// Local drives and folders excluded from the index (from settings)
    skipped_drives: Vec<PathBuf>,
    excluded: Vec<PathBuf>,
    policy: UpdatePolicy,
    activity: Arc<FolderActivity>,
    rebuild_when_ready: bool,
    fs: Arc<dyn Fs>,
    shell: Arc<dyn Shell>,
    roots: Roots,
    cache: Option<PathBuf>,
    enabled: bool,
    startup_delay: Option<std::time::Duration>,
    preload: Option<Task<()>>,
    service: Option<Local>,
    pub(crate) revision: u64,
    // Changes only when a new snapshot can actually answer a query.
    pub(crate) results_version: u64,
    stamps: Vec<(usize, u64, usize, bool)>,
    live_refresh: Option<Task<()>>,
    legacy_checked: bool,
    pub(crate) paused: Vec<String>,
    volumes: crate::settings::VolumeIndex,
    signals: (flume::Sender<()>, flume::Receiver<()>),
    scan_lock: Arc<parking_lot::Mutex<()>>,
    // Every pending discovery and service callback holds a lease until its last writer exits.
    writers: Arc<()>,
    pub(crate) purge_status: PurgeStatus,
    rediscover: Option<Task<()>>,
    pub(crate) status: IndexStatus,
    /// Whether the background service is installed (`None`: not asked yet)
    pub(crate) service_installed: Option<bool>,
    /// The installed service's version when it isn't this Iris's (its program was copied at
    /// install and stays as it was when Iris updates): Settings offers to update it.
    pub(crate) service_outdated: Option<String>,
    /// Install or remove in progress (waiting for UAC consent)
    pub(crate) service_busy: bool,
    _settings: Subscription,
    /// Saves what the index services recorded when Iris quits ([`Self::save_before_quit`]).
    _quit: Subscription,
    worker: Option<Task<()>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PurgeStatus {
    Idle,
    Running,
    Done,
    Failed,
}

struct GlobalSearchHandle(Entity<GlobalSearch>);

/// Keeps the writer lease until the service's last background task drops its callback.
#[derive(Clone)]
struct IndexNotifier {
    _lease: Arc<()>,
    sender: flume::Sender<()>,
}
impl IndexNotifier {
    fn notify(&self) {
        let _ = self.sender.try_send(());
    }
}

impl Global for GlobalSearchHandle {}

impl GlobalSearch {
    #[cfg(test)]
    pub(crate) fn init(
        fs: Arc<dyn Fs>,
        shell: Arc<dyn Shell>,
        roots: Roots,
        cache: Option<PathBuf>,
        cx: &mut App,
    ) -> Entity<Self> {
        Self::init_with_delay(fs, shell, roots, cache, None, cx)
    }

    /// Defer the first load only. Subsequent explicit enabling is immediate.
    pub(crate) fn init_with_delay(
        fs: Arc<dyn Fs>,
        shell: Arc<dyn Shell>,
        roots: Roots,
        cache: Option<PathBuf>,
        startup_delay: Option<std::time::Duration>,
        cx: &mut App,
    ) -> Entity<Self> {
        if let Some(handle) = cx.try_global::<GlobalSearchHandle>() {
            return handle.0.clone();
        }
        let settings = SettingsStore::global(cx);
        settings.read(cx).settings.transliteration().set_active();
        let entity = cx.new(|cx| {
            let sub = cx.observe(&settings, |this: &mut Self, _, cx| this.sync(cx));
            let mut this = Self {
                net: Vec::new(),
                spelling: settings.read(cx).settings.transliteration(),
                skip_build_dirs: SettingsStore::global(cx)
                    .read(cx)
                    .settings
                    .search_skip_build_dirs,
                skipped_drives: SettingsStore::global(cx)
                    .read(cx)
                    .settings
                    .search_skipped_drives
                    .clone(),
                excluded: settings
                    .read(cx)
                    .settings
                    .index_exclusions()
                    .cloned()
                    .collect(),
                policy: settings.read(cx).settings.index_update_policy(),
                volumes: settings.read(cx).settings.volume_index.clone(),
                paused: Vec::new(),
                revision: 0,
                results_version: 0,
                stamps: Vec::new(),
                legacy_checked: false,
                live_refresh: None,
                signals: flume::bounded(1),
                scan_lock: Arc::default(),
                writers: Arc::default(),
                purge_status: PurgeStatus::Idle,
                rediscover: None,
                activity: Arc::default(),
                rebuild_when_ready: false,
                fs,
                shell,
                roots,
                cache,
                enabled: false,
                startup_delay,
                preload: None,
                service: None,
                status: IndexStatus::default(),
                service_installed: None,
                service_outdated: None,
                service_busy: false,
                _settings: sub,
                _quit: cx.on_app_quit(Self::save_before_quit),
                worker: None,
            };
            this.sync(cx);
            this
        });
        if matches!(entity.read(cx).roots, Roots::LocalDrives) {
            let weak = entity.downgrade();
            cx.spawn(async move |cx| {
                loop {
                    cx.background_executor()
                        .timer(std::time::Duration::from_hours(6))
                        .await;
                    if weak
                        .update(cx, |this, cx| {
                            if this.enabled {
                                this.discover(this.service.clone(), true, cx);
                            }
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .detach();
        }
        cx.set_global(GlobalSearchHandle(entity.clone()));
        entity
    }

    /// Quitting: what the index services recorded since their last checkpoint is saved, so what
    /// was added while Iris ran is found after it starts again, also without the search service
    /// (whose journal would replay it). Written on a background thread; nothing to write, no
    /// write.
    fn save_before_quit(&mut self, cx: &mut Context<Self>) -> impl Future<Output = ()> + use<> {
        let services: Vec<Arc<IndexService>> = self
            .service
            .iter()
            .flat_map(Local::services)
            .chain(self.net.iter().filter_map(|n| n.service.as_ref()))
            .cloned()
            .collect();
        let background = cx.background_executor().clone();
        async move {
            if services.is_empty() {
                return;
            }
            background
                .spawn(async move {
                    for service in services {
                        service.save_changes();
                    }
                })
                .await;
        }
    }

    pub(crate) fn global(cx: &App) -> Option<Entity<Self>> {
        cx.try_global::<GlobalSearchHandle>().map(|h| h.0.clone())
    }

    pub(crate) const fn enabled(&self) -> bool {
        self.enabled || self.preload.is_some()
    }

    pub(crate) fn allowed(cx: &App) -> bool {
        SettingsStore::try_global(cx).is_some_and(|store| store.read(cx).settings.global_search)
    }

    /// Turn on global search (writes the setting; `sync` then starts it).
    pub(crate) fn enable(cx: &mut App) {
        SettingsStore::global(cx).update(cx, |s, cx| s.update(|st| st.global_search = true, cx));
    }

    /// A user query may skip the preload delay, never the user's choice.
    pub(crate) fn ensure_query_index(cx: &mut App) {
        if Self::allowed(cx)
            && let Some(global) = Self::global(cx)
            && global.read(cx).preload.is_some()
        {
            global.update(cx, |this, cx| {
                this.preload = None;
                this.sync(cx);
            });
        }
    }

    fn defer_start(&mut self, delay: std::time::Duration, cx: &mut Context<Self>) {
        let root = self
            .cache
            .as_deref()
            .and_then(|path| path.ancestors().last())
            .map(std::path::Path::to_owned);
        self.preload = Some(cx.spawn(async move |this, cx| {
            let sample = || {
                let root = root.clone();
                async move {
                    root.as_deref()
                        .and_then(|p| crate::platform::sys::index_disk_times("", p))
                }
            };
            let mut previous = cx.background_executor().spawn(sample()).await;
            cx.background_executor().timer(delay).await;
            // Defer at most another 30 seconds for transfers, disk load or resource pressure.
            for _ in 0..6 {
                let task = sample();
                let (ready, latest) = cx
                    .background_executor()
                    .spawn(async move {
                        let latest = task.await;
                        (pace::ready_for_preload(previous, latest), latest)
                    })
                    .await;
                previous = latest;
                if ready {
                    break;
                }
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(5))
                    .await;
            }
            let _ = this.update(cx, |this, cx| {
                this.preload = None;
                this.sync(cx);
            });
        }));
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        if self.purge_status == PurgeStatus::Running {
            return;
        }
        let store = SettingsStore::global(cx).read(cx);
        let settings = &store.settings;
        // Never apply the default before reading an existing opt-out, or start a first
        // scan behind the initial setup dialog before its choices have been committed.
        if matches!(self.roots, Roots::LocalDrives)
            && (!store.loaded || (store.first_run && !settings.onboarding_done))
        {
            return;
        }
        if settings.global_search {
            self.purge_status = PurgeStatus::Idle;
            if self.preload.is_some() {
                return;
            }
            if let Some(delay) = self.startup_delay.take() {
                self.defer_start(delay, cx);
                cx.notify();
                return;
            }
        } else {
            self.startup_delay = None;
            self.rediscover = None;
            self.rebuild_when_ready = false;
            if self.preload.take().is_some() {
                cx.notify();
            }
        }
        self.sync_indexes(cx);
    }

    fn sync_indexes(&mut self, cx: &mut Context<Self>) {
        let settings = &SettingsStore::global(cx).read(cx).settings;
        let want = settings.global_search;
        let skip = settings.search_skip_build_dirs;
        let spelling = settings.transliteration();
        spelling.set_active();
        let scope = (
            settings.search_skipped_drives.clone(),
            settings.index_exclusions().cloned().collect::<Vec<_>>(),
        );
        let policy = settings.index_update_policy();
        let volumes = settings.volume_index.clone();
        let want_net = if want {
            let real = matches!(self.roots, Roots::LocalDrives);
            let drives = if real {
                crate::platform::sys::network_drive_roots()
            } else {
                Vec::new()
            };
            // Where a mapped drive points comes from Windows' own record, no network access.
            one_walk_per_share(settings.searched_network(&drives, network_target), |root| {
                real.then(|| network_target(root)).flatten()
            })
        } else {
            Vec::new()
        };
        // Membership changes alone must not restart any other drives.
        let reconcile = volumes != self.volumes && volumes.speed == self.volumes.speed;
        if reconcile {
            self.volumes = volumes.clone();
            if self.enabled && want {
                self.discover(self.service.clone(), true, cx);
            }
        }
        // The scope or the spelling scheme changed. Restart the existing indexes with those rules.
        if skip != self.skip_build_dirs
            || spelling != self.spelling
            || scope.0 != self.skipped_drives
            || scope.1 != self.excluded
            || policy != self.policy
            || volumes != self.volumes
        {
            self.skip_build_dirs = skip;
            self.spelling = spelling;
            cx.notify();
            (self.skipped_drives, self.excluded) = scope;
            self.policy = policy;
            self.volumes = volumes;
            if self.enabled && want {
                let previous = self.service.take();
                if let Some(service) = &previous {
                    service.stop();
                }
                self.worker = None;
                self.status = IndexStatus::default();
                self.start(previous, cx);
                self.net.retain(|net| {
                    let keep = want_net.contains(&net.root);
                    if !keep && let Some(service) = &net.service {
                        service.stop();
                    }
                    keep
                });
                let roots: Vec<_> = self
                    .net
                    .iter_mut()
                    .map(|net| {
                        let previous = net.service.take();
                        if let Some(service) = &previous {
                            service.stop();
                        }
                        net.worker = None;
                        net.status = IndexStatus::default();
                        (net.root.clone(), previous)
                    })
                    .collect();
                self.publish_services();
                for (root, previous) in roots {
                    self.start_net_with_previous(root, previous, cx);
                }
            }
        }
        self.sync_net(&want_net, cx);
        if want == self.enabled {
            return;
        }
        self.enabled = want;
        self.revision = self.revision.wrapping_add(1);
        // Off: dropping the service stops the walk and the watcher.
        if let Some(service) = self.service.take() {
            service.stop();
        }
        self.worker = None;
        self.status = IndexStatus::default();
        self.publish_services();
        if want {
            self.start(None, cx);
        }
        cx.notify();
    }

    fn start(&mut self, previous: Option<Local>, cx: &mut Context<Self>) {
        self.discover(previous, false, cx);
    }

    fn discover(&mut self, previous: Option<Local>, reuse: bool, cx: &mut Context<Self>) {
        let mut volumes = self.volumes.clone();
        volumes.excluded.extend(self.paused.iter().cloned());
        let config = local::Config {
            fs: Arc::clone(&self.fs),
            shell: Arc::clone(&self.shell),
            roots: self.roots.clone(),
            cache: self.cache.clone(),
            skipped: self.skipped_drives.clone(),
            excluded: self.excluded.clone(),
            skip_build_dirs: self.skip_build_dirs,
            spelling: self.spelling,
            update: self.policy,
            volumes,
            activity: Arc::clone(&self.activity),
            notify: IndexNotifier {
                sender: self.signals.0.clone(),
                _lease: Arc::clone(&self.writers),
            },
        };
        let changed_rx = self.signals.1.clone();
        let (service_tx, service_rx) = flume::bounded(1);
        let serial = Arc::clone(&self.scan_lock);
        crate::explorer::spawn_thread("index-roots", move || {
            let _guard = serial.lock();
            if service_tx.is_disconnected() {
                return;
            }
            let installed = matches!(config.roots, Roots::LocalDrives)
                && crate::platform::sys::search_service_installed();
            let outdated = installed
                .then(|| service_outdated(crate::platform::sys::search_service_version()))
                .flatten();
            let local = config.start(previous.unwrap_or_default(), reuse, installed);
            let _ = service_tx.send((local, installed, outdated));
        });
        self.worker = Some(cx.spawn(async move |this, cx| {
            let Ok((service, installed, outdated)) = service_rx.recv_async().await else {
                return;
            };
            let stored = this.update(cx, |this, cx| {
                this.revision = this.revision.wrapping_add(1);
                this.service = Some(service);
                this.service_installed = Some(installed);
                this.service_outdated = outdated;
                this.refresh_status(cx);
                cx.notify();
            });
            if stored.is_err() {
                return;
            }
            // The service notifies on status changes, and periodically while building.
            while changed_rx.recv_async().await.is_ok() {
                while changed_rx.try_recv().is_ok() {}
                if this.update(cx, Self::refresh_status).is_err() {
                    return;
                }
            }
        }));
    }

    /// Sync network locations with settings: stop removed ones (dropping the service stops
    /// watching), start new ones.
    fn sync_net(&mut self, want: &[PathBuf], cx: &mut Context<Self>) {
        let before = self.net.len();
        self.net.retain(|n| {
            let keep = want.contains(&n.root);
            if !keep && let Some(service) = &n.service {
                service.stop();
            }
            keep
        });
        let mut changed = before != self.net.len();
        for root in want {
            if !self.net.iter().any(|n| n.root == *root) {
                self.net.push(NetIndex {
                    root: root.clone(),
                    service: None,
                    status: IndexStatus::default(),
                    offline: false,
                    // Fake test drives count as awake from the start.
                    awake: !matches!(self.roots, Roots::LocalDrives),
                    worker: None,
                });
                self.start_net(root.clone(), cx);
                changed = true;
            }
        }
        self.publish_services();
        if changed {
            // A detached service sends no more progress events.
            self.revision = self.revision.wrapping_add(1);
            cx.notify();
        }
    }

    /// Makes the local drives' and the network locations' indexes available to searches below
    /// them ([`indexed_tree`]). Called whenever one of them is started or dropped.
    fn publish_services(&self) {
        *NET_SERVICES.write() = self.net.iter().filter_map(|n| n.service.clone()).collect();
        *LOCAL_SERVICE.write() = self
            .service
            .iter()
            .flat_map(Local::services)
            .map(Arc::downgrade)
            .collect();
    }

    /// Start indexing a network location. If not opened yet this session (NAS may be asleep), read
    /// only the cache. If opened, probe the server (a few seconds max): reachable means watch and
    /// rewalk when stale (weekly, one connection); otherwise cache only.
    fn start_net(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        let previous = self
            .net
            .iter_mut()
            .find(|n| n.root == root)
            .and_then(|n| n.service.take());
        if let Some(service) = &previous {
            service.stop();
        }
        self.start_net_with_previous(root, previous, cx);
    }

    fn start_net_with_previous(
        &mut self,
        root: PathBuf,
        previous: Option<Arc<IndexService>>,
        cx: &mut Context<Self>,
    ) {
        let policy = self.policy;
        let excluded = self
            .excluded
            .iter()
            .filter(|path| {
                iris_core::path::is_within(path, &root) || iris_core::path::is_within(&root, path)
            })
            .cloned()
            .collect();
        let fs = Arc::clone(&self.fs);
        let real = matches!(self.roots, Roots::LocalDrives);
        let awake = self.net.iter().any(|n| n.root == root && n.awake);
        let skip_build_dirs = self.skip_build_dirs;
        let spelling = self.spelling;
        let cache_dir = self
            .cache
            .as_ref()
            .and_then(|c| c.parent())
            .map(std::path::Path::to_path_buf);
        let (changed_tx, changed_rx) = flume::unbounded::<()>();
        let (service_tx, service_rx) = flume::bounded::<(Arc<IndexService>, bool)>(1);
        let key = root.clone();
        let activity = Arc::clone(&self.activity);
        let notifier = IndexNotifier {
            sender: changed_tx,
            _lease: Arc::clone(&self.writers),
        };
        crate::explorer::spawn_thread("index-net", move || {
            let online = awake && (!real || reachable(&root));
            log::info!(
                "global search: network location {} ({})",
                root.display(),
                match (awake, online) {
                    (false, _) => "not opened yet, using last cache",
                    (true, true) => "reachable",
                    (true, false) => "unreachable, using last cache",
                }
            );
            // A drive letter mapped to another share gets another cache.
            let target = real
                .then(|| {
                    use iris_core::net::NetProbe as _;
                    crate::platform::sys::SystemNetProbe.unc(&root)
                })
                .flatten();
            let cache = cache_dir.map(|dir| dir.join(net_cache_name(&root, target.as_deref())));
            let options = IndexOptions {
                roots: vec![root],
                // A share: what is behind it is the server's, and each listing waits on the
                // network more than on its disks.
                drives: Vec::new(),
                cache,
                // Each listing waits on the server: several at once, but few enough that the NAS
                // still answers everyone else.
                threads: NET_THREADS,
                thread_init: Arc::new(crate::platform::sys::lower_io_priority),
                // The watcher keeps it current while Iris runs; changes made while it was closed come
                // in with a daily rewalk, which lists again only folders that may have changed.
                refresh_after: None,
                journal: None,
                can_build: can_build(real),
                skip_build_dirs,
                spelling,
                passive: !online,
                excluded,
                max_items: Some(NET_MAX_ITEMS),
                update: policy,
                folder_activity: (online && policy.listens()).then_some(activity),
                hide_excluded: true,
                // After the first walk, folders whose contents can't have changed aren't listed again.
                incremental: true,
            };
            if service_tx.is_disconnected() {
                return;
            }
            let service = IndexService::start_with_previous(fs, options, previous, move || {
                notifier.notify();
            });
            let _ = service_tx.send((Arc::new(service), awake && !online));
        });
        let slot = key.clone();
        let worker = cx.spawn(async move |this, cx| {
            let Ok((service, offline)) = service_rx.recv_async().await else {
                return;
            };
            let key2 = key.clone();
            let stored = this.update(cx, move |this, cx| {
                if let Some(net) = this.net.iter_mut().find(|n| n.root == key2) {
                    net.service = Some(service);
                    net.offline = offline;
                }
                this.refresh_status(cx);
                cx.notify();
            });
            if stored.is_err() {
                return;
            }
            while changed_rx.recv_async().await.is_ok() {
                while changed_rx.try_recv().is_ok() {}
                if this.update(cx, Self::refresh_status).is_err() {
                    return;
                }
            }
        });
        if let Some(net) = self.net.iter_mut().find(|n| n.root == slot) {
            net.worker = Some(worker);
        }
    }

    /// A path was opened: if it's inside a network location that isn't awake yet, wake its index
    /// (the NAS is up, so it can update).
    pub(crate) fn wake(path: &std::path::Path, cx: &mut App) {
        let Some(global) = Self::global(cx) else {
            return;
        };
        let sleeping: Vec<PathBuf> = global
            .read(cx)
            .net
            .iter()
            .filter(|n| !n.awake && iris_core::path::is_within(path, &n.root))
            .map(|n| n.root.clone())
            .collect();
        if sleeping.is_empty() {
            return;
        }
        global.update(cx, |this, cx| {
            for root in sleeping {
                if let Some(net) = this.net.iter_mut().find(|n| n.root == root) {
                    log::info!("global search: {} opened, updating index", root.display());
                    net.awake = true;
                    net.service = None;
                    net.worker = None;
                    net.offline = false;
                    this.start_net(root, cx);
                }
            }
            this.publish_services();
            cx.notify();
        });
    }

    /// Iris regained focus: probe previously unreachable network locations and restart the ones
    /// that respond.
    pub(crate) fn recheck_network(&mut self, cx: &mut Context<Self>) {
        let offline: Vec<PathBuf> = self
            .net
            .iter()
            .filter(|n| n.offline && n.service.is_some())
            .map(|n| n.root.clone())
            .collect();
        if offline.is_empty() {
            return;
        }
        let (tx, rx) = flume::bounded::<Vec<PathBuf>>(1);
        crate::explorer::spawn_thread("index-net-recheck", move || {
            let _ = tx.send(offline.into_iter().filter(|r| reachable(r)).collect());
        });
        cx.spawn(async move |this, cx| {
            let Ok(back) = rx.recv_async().await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                for root in back {
                    if let Some(net) = this.net.iter_mut().find(|n| n.root == root) {
                        net.service = None;
                        net.worker = None;
                        net.offline = false;
                        this.start_net(root, cx);
                    }
                }
                this.publish_services();
            });
        })
        .detach();
    }

    /// Another local disk is still preparing its first snapshot.
    pub(crate) fn preparing(&self) -> bool {
        self.enabled()
            && !self.index_waits_for_manual_update()
            && self.service.as_ref().is_none_or(|s| {
                s.services().any(|svc| {
                    let status = svc.status();
                    status.count.is_none() && status.busy
                })
            })
    }

    pub(crate) fn total_count(&self) -> Option<usize> {
        let net: usize = self.net.iter().filter_map(|n| n.status.count).sum();
        self.status.count.map(|n| n + net)
    }

    fn refresh_versions(&mut self, cx: &mut Context<Self>) {
        let stamps: Vec<_> = self
            .service
            .iter()
            .flat_map(Local::services)
            .chain(self.net.iter().filter_map(|n| n.service.as_ref()))
            .map(|s| {
                let (id, version, partial) = s.searchable_version();
                (id, version, partial, s.status().live)
            })
            .collect();
        if stamps == self.stamps {
            return;
        }
        for (i, slot) in self.service.iter().flat_map(|s| &s.slots).enumerate() {
            let stamp = &stamps[i];
            if stamp.3
                && self
                    .stamps
                    .get(i)
                    .is_none_or(|old| !old.3 || old.0 != stamp.0)
            {
                let volume = if slot.id.is_empty() {
                    None
                } else {
                    drive_of(&slot.root)
                };
                crate::explorer::sizes::index_ready(volume, cx);
            }
        }
        let live_only = stamps.len() == self.stamps.len()
            && stamps
                .iter()
                .zip(&self.stamps)
                .all(|(new, old)| new.0 == old.0 && new.2 == old.2);
        self.stamps = stamps;
        if live_only {
            // File copies may produce hundreds of batches. One trailing update
            // per window keeps a stream of writes from cancelling every query.
            if self.live_refresh.is_none() {
                self.live_refresh = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(450))
                        .await;
                    let _ = this.update(cx, Self::publish_version);
                }));
            }
        } else {
            self.publish_version(cx);
        }
    }

    fn publish_version(&mut self, cx: &mut Context<Self>) {
        self.live_refresh = None;
        self.results_version = self.results_version.wrapping_add(1);
        cx.notify();
    }

    fn refresh_status(&mut self, cx: &mut Context<Self>) {
        crate::explorer::sizes::publish_size_changes(cx);
        if self.rebuild_when_ready
            && let Some(service) = &self.service
            && !service.status().busy
        {
            self.rebuild_when_ready = false;
            // A first scan already running when the button was pressed satisfies the request.
            if service.rebuilds() == 0 {
                self.rebuild();
            }
        }
        self.publish_services();
        for net in &mut self.net {
            let status = net.service.as_ref().map_or_default(|s| s.status());
            if status != net.status {
                net.status = status;
                cx.notify();
            }
        }
        self.refresh_versions(cx);
        let status = self.service.as_ref().map_or_default(Local::status);
        if !self.legacy_checked
            && matches!(self.roots, Roots::LocalDrives)
            && !status.busy
            && !self.index_waits_for_manual_update()
            && let Some(local) = &self.service
            && !local.unidentified
            && !local.slots.is_empty()
            && local
                .services()
                .all(|svc| svc.status().count.is_some() && svc.has_mapped_cache())
            && let Some(base) = self.cache.clone()
        {
            self.legacy_checked = true;
            crate::explorer::spawn_thread("retire-legacy-index", move || {
                if let Err(err) = catalog::retire_legacy(&base) {
                    log::warn!("legacy index cleanup deferred: {err}");
                }
            });
        }
        if status != self.status {
            self.status = status;
            cx.notify();
        }
    }

    pub(crate) fn frequent_folders(&self) -> Vec<(PathBuf, u64)> {
        self.activity.frequent()
    }

    /// Hint the same change queue as the watcher, including for undo. The queue
    /// deduplicates journal/watch events and ignores paths outside its own roots.
    pub(crate) fn note_rename(from: &std::path::Path, to: &std::path::Path, cx: &mut App) {
        let Some(global) = Self::global(cx) else {
            return;
        };
        let global = global.read(cx);
        let services: Vec<_> = global
            .service
            .iter()
            .flat_map(Local::services)
            .chain(global.net.iter().filter_map(|n| n.service.as_ref()))
            .cloned()
            .collect();
        if services.is_empty() {
            return;
        }
        let paths = [from.to_owned(), to.to_owned()];
        cx.background_executor()
            .spawn(async move {
                for service in services {
                    service.note_rename(paths.clone());
                }
            })
            .detach();
    }

    /// The local drives' index service, for folder sizes (it answers only for volumes it follows
    /// live through the change journal).
    pub(crate) fn local_service(cx: &App, path: &Path) -> Option<Arc<IndexService>> {
        Self::global(cx).and_then(|g| g.read(cx).service.as_ref()?.at(path))
    }

    /// Query in the background; `None` when there's no index yet. Names that match as typed
    /// come first (#396); similar ones (fuzzy) are looked for when `similar` asks, or when nothing
    /// matches as typed, and only if the query can have any ([`iq::has_similar`]).
    pub(crate) fn search_area(
        &self,
        query: String,
        limit: usize,
        similar: bool,
        area: SearchArea,
        cx: &App,
    ) -> Option<Task<Found>> {
        self.search_filtered(
            query,
            limit,
            similar,
            crate::search_history::SearchHistory::snapshot_for_search(cx),
            area,
            cx,
        )
    }

    pub(crate) fn search(
        &self,
        query: String,
        limit: usize,
        similar: bool,
        cx: &App,
    ) -> Option<Task<Found>> {
        self.search_area(query, limit, similar, SearchArea::default(), cx)
    }

    pub(crate) fn search_with_history(
        &self,
        query: String,
        limit: usize,
        similar: bool,
        history: Option<Arc<iris_core::frecency::FrecencySnapshot>>,
        cx: &App,
    ) -> Option<Task<Found>> {
        self.search_filtered(query, limit, similar, history, SearchArea::default(), cx)
    }

    fn search_sources(&self, area: &SearchArea) -> Option<(Local, Vec<Arc<IndexService>>)> {
        let below_only = area.below_only;
        let outside = &area.folder;
        let mut service = self.service.clone()?;
        let relevant = |root: &Path| {
            !below_only
                || outside
                    .as_ref()
                    .is_some_and(|folder| iris_core::path::is_within(folder, root))
        };
        service
            .slots
            .retain(|s| s.id.is_empty() || relevant(&s.root));
        let net: Vec<Arc<IndexService>> = self
            .net
            .iter()
            .filter(|n| relevant(&n.root))
            .filter_map(|n| n.service.clone())
            .collect();
        Some((service, net))
    }

    fn log_search_time(elapsed: std::time::Duration, other: &Found, limit: usize) {
        if elapsed >= std::time::Duration::from_millis(250) {
            log::info!(
                "slow index query: {} ms, {} matches, limit {limit}",
                elapsed.as_millis(),
                other
                    .total
                    .saturating_add(other.below.as_ref().map_or(0, |group| group.total))
            );
        }
    }

    fn search_filtered(
        &self,
        query: String,
        limit: usize,
        similar: bool,
        history: Option<Arc<iris_core::frecency::FrecencySnapshot>>,
        area: SearchArea,
        cx: &App,
    ) -> Option<Task<Found>> {
        let (service, net) = self.search_sources(&area)?;
        let SearchArea {
            folder: outside,
            best,
            below_only,
            show_hidden,
        } = area;
        let signals = rank_signals(history.clone());
        // Set when the returned task is dropped: the caller replaced it with a newer query, so
        // this one stops scanning instead of finishing for nobody.
        let cancel = Arc::new(AtomicBool::new(false));
        // Keep the query and its ranking work off the UI executor.
        let (tx, rx) = flume::bounded(1);
        let flag = Arc::clone(&cancel);
        crate::explorer::spawn_thread("global-search", move || {
            let cancel = flag.as_ref();
            let started = std::time::Instant::now();
            let clock = crate::platform::sys::clock();
            // Top hits from each index, merged and ordered by match quality, then by what the
            // user opens and where it is (`iris_core::rank`).
            let pass = |names: NameMatch| -> Option<[Found; 2]> {
                let mut groups: [Found; 2] = Default::default();
                for service in service.services().chain(&net) {
                    let pair = service.search_sections(
                        &query,
                        clock,
                        iq::Wanted { names, best },
                        limit,
                        show_hidden,
                        cancel,
                        outside.as_deref(),
                    )?;
                    for (group, batch) in groups.iter_mut().zip(pair) {
                        group.exact.extend(batch.hits);
                        group.total = group.total.saturating_add(batch.total);
                    }
                }
                if cancel.load(Ordering::Relaxed) {
                    return None;
                }
                let mut extra: [Vec<IndexHit>; 2] = Default::default();
                if let Some(history) = &history
                    && best == iq::BestBy::Match
                {
                    for hit in service.services().flat_map(|s| {
                        s.frecent_hits(&query, clock, names, show_hidden, history, FRECENT_MAX)
                    }) {
                        if let Some(part) = history_section(hit.path.parent(), outside.as_deref()) {
                            extra[part].push(hit);
                        }
                    }
                }
                let parsed = iq::Query {
                    names,
                    best,
                    ..iq::Query::parse(&query, clock)
                };
                for (group, visits) in groups.iter_mut().zip(extra) {
                    group.exact = iris_core::rank::merge(
                        std::mem::take(&mut group.exact),
                        visits,
                        &parsed,
                        &signals,
                        limit,
                    );
                    if group.total <= limit {
                        group.total = group.exact.len();
                    }
                }
                Some(groups)
            };
            let Some([mut other, mut below]) = pass(NameMatch::Exact) else {
                return;
            };
            if let Some(folder) = outside.as_ref() {
                below.uncovered = below.exact.is_empty()
                    && !service
                        .services()
                        .chain(&net)
                        .any(|s| s.covers_folder(folder, cancel));
            }
            if below_only {
                std::mem::swap(&mut other, &mut below);
            }
            if (similar || other.exact.is_empty())
                && iq::has_similar(&iq::Query::parse(&query, clock).text)
            {
                let Some([more, local]) = pass(NameMatch::Similar) else {
                    return;
                };
                other.similar = Some(if below_only { local.exact } else { more.exact });
            }
            if !below_only && outside.is_some() {
                other.below = Some(Box::new(below));
            }
            Self::log_search_time(started.elapsed(), &other, limit);
            let _ = tx.send(other);
        });
        Some(cx.background_executor().spawn(async move {
            let _cancel_on_drop = CancelOnDrop(cancel);
            rx.recv_async().await.unwrap_or_default()
        }))
    }

    /// Install or remove the background service (UAC prompt). Restarts indexing afterwards to use
    /// (or stop using) the journal.
    pub(crate) fn set_service(&mut self, install: bool, cx: &mut Context<Self>) {
        // It installs into Program Files and the service list; a portable copy writes nothing
        // outside its folder (#345).
        if self.service_busy || crate::paths::is_portable() {
            return;
        }
        // Single binary: the service is `iris.exe --indexd …` (copied to Program Files on install).
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        self.service_busy = true;
        cx.notify();
        let (tx, rx) = flume::bounded::<bool>(1);
        crate::explorer::spawn_thread("index-service-setup", move || {
            let Some(sid) = crate::platform::sys::current_user_sid() else {
                let _ = tx.send(false);
                return;
            };
            let action = if install { "install" } else { "uninstall" };
            let args = format!("--indexd {action} --user {sid}");
            let ok = match crate::platform::sys::run_elevated(&exe, &args) {
                Ok(0) => true,
                Ok(code) => {
                    log::warn!(
                        "background service {} failed (exit code {code})",
                        if install { "install" } else { "removal" }
                    );
                    false
                }
                // e.g. the user declined the UAC prompt
                Err(err) => {
                    log::info!(
                        "background service {} not done: {err}",
                        if install { "install" } else { "removal" }
                    );
                    false
                }
            };
            let _ = tx.send(ok);
        });
        cx.spawn(async move |this, cx| {
            let ok = rx.recv_async().await.unwrap_or(false);
            let _ = this.update(cx, |this, cx| {
                this.service_busy = false;
                if ok && this.enabled {
                    // Restart: query the service and choose journal or watcher.
                    if let Some(old) = this.service.take() {
                        old.stop();
                    }
                    this.worker = None;
                    this.status = IndexStatus::default();
                    this.publish_services();
                    this.start(None, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn rebuild_now(cx: &mut App) {
        if !Self::allowed(cx) {
            return;
        }
        Self::ensure_query_index(cx);
        if let Some(global) = Self::global(cx) {
            global.update(cx, |this, cx| {
                if !this.enabled {
                    return;
                }
                if this.service.is_none() {
                    this.rebuild_when_ready = true;
                } else if !this.index_update_busy() {
                    this.rebuild();
                }
                this.refresh_status(cx);
                cx.notify();
            });
        }
    }

    pub(crate) fn index_update_busy(&self) -> bool {
        self.rebuild_when_ready
            || (self.enabled && self.service.is_none() && self.worker.is_some())
            || self.service.as_ref().is_some_and(|s| s.status().busy)
            || self.net.iter().any(|n| {
                n.awake && !n.offline && n.service.as_ref().is_some_and(|s| s.status().busy)
            })
    }

    pub(crate) fn index_waits_for_manual_update(&self) -> bool {
        !self.policy.listens()
            && self.policy.schedule == ScanSchedule::Never
            && self.status.count.is_none()
            && self.status.scanning.is_none()
            && !self.status.waiting
    }

    pub(crate) fn index_status_label(&self) -> Option<(usize, String)> {
        Some((
            self.total_count()?,
            self.shell.format_time(self.status.updated?),
        ))
    }

    /// Rewalk everything ("Rebuild").
    pub(crate) fn rebuild(&self) {
        if let Some(service) = &self.service {
            service.rebuild();
        }
        for net in &self.net {
            if net.awake
                && !net.offline
                && let Some(service) = &net.service
            {
                service.rebuild();
            }
        }
    }

    /// Recheck after the confirmation dialog. Pause all new starts until deletion completes.
    pub(crate) fn delete_indexes(&mut self, revision: u64, cx: &mut Context<Self>) {
        if self.revision != revision
            || self.enabled()
            || Self::allowed(cx)
            || self.purge_status == PurgeStatus::Running
        {
            return;
        }
        let writers = Arc::downgrade(&self.writers);
        let lock = Arc::clone(&self.scan_lock);
        let base = self.cache.clone();
        self.purge_status = PurgeStatus::Running;
        cx.notify();
        cx.refresh_windows();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let base =
                        base.ok_or_else(|| std::io::Error::other("Index location unavailable"))?;
                    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
                    while writers.strong_count() > 1 {
                        if std::time::Instant::now() >= deadline {
                            return Err(std::io::Error::other("Index still in use"));
                        }
                        std::thread::sleep(std::time::Duration::from_millis(50));
                    }
                    let _guard = lock.lock();
                    catalog::purge(&base)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.purge_status = match result {
                    Ok(()) => PurgeStatus::Done,
                    Err(e) => {
                        log::warn!("Could not delete search indexes: {e}");
                        PurgeStatus::Failed
                    }
                };
                this.sync(cx);
                cx.notify();
                cx.refresh_windows();
            });
        })
        .detach();
    }

    pub(crate) fn drives_changed(&mut self, cx: &mut Context<Self>) {
        if !self.enabled || !matches!(self.roots, Roots::LocalDrives) {
            return;
        }
        self.rediscover = Some(cx.spawn(async move |this, cx| {
            // A single insertion often generates several notifications before the volume is ready.
            for ms in [300, 2500] {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(ms))
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if this.enabled {
                        this.discover(this.service.clone(), true, cx);
                    }
                });
            }
        }));
    }
    pub(crate) fn leave(&mut self, root: &Path, cx: &mut Context<Self>) {
        if let Some(local) = &mut self.service {
            local.detach(root);
            local.unidentified = true;
            self.revision = self.revision.wrapping_add(1);
            self.refresh_status(cx);
            cx.notify();
        }
    }
    pub(crate) fn pause_volume(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.enabled {
            return;
        }
        if self.paused.iter().any(|s| s == id) {
            self.paused.retain(|s| s != id);
        } else if let Some(root) = self
            .slots()
            .iter()
            .find(|s| s.id == id)
            .map(|s| s.root.clone())
        {
            self.paused.push(id.to_owned());
            self.leave(&root, cx);
        }
        self.discover(self.service.clone(), true, cx);
        cx.notify();
    }

    pub(crate) fn clear_offline(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.offline().iter().any(|e| e.id == id) {
            return;
        }
        let Some(base) = &self.cache else {
            return;
        };
        let dir = base.with_extension("volumes").join(id);
        let serial = Arc::clone(&self.scan_lock);
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .spawn(async move {
                    let _guard = serial.lock();
                    catalog::clear(&dir);
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.enabled {
                    this.discover(this.service.clone(), true, cx);
                }
            });
        })
        .detach();
    }

    pub(crate) fn offline_search(&self, query: String) -> Option<catalog::Lookup> {
        let local = self.service.as_ref()?;
        if !self.volumes.show_offline
            || local.unidentified
            || self.volumes.keep_days == 0
            || query.is_empty()
        {
            return None;
        }
        let base = self.cache.as_ref()?.with_extension("volumes");
        let dirs = local
            .offline
            .iter()
            .filter(|entry| {
                !self.volumes.excluded.contains(&entry.id) && !self.paused.contains(&entry.id)
            })
            .map(|entry| base.join(&entry.id))
            .collect::<Vec<_>>();
        let rules = iris_core::index::BuildRules {
            excluded: self.excluded.clone(),
            hide_excluded: true,
            skip_build_dirs: self.skip_build_dirs,
            spelling: self.spelling,
            max_items: None,
        };
        (!dirs.is_empty()).then_some(catalog::Lookup { dirs, query, rules })
    }
    pub(crate) fn slots(&self) -> &[local::Slot] {
        self.service.as_ref().map_or(&[], |s| s.slots.as_slice())
    }
    pub(crate) fn offline(&self) -> &[catalog::Offline] {
        self.service.as_ref().map_or(&[], |s| s.offline.as_slice())
    }
}

/// The installed service's version if it isn't this Iris's (`installed`: what its program says;
/// `None` when that can't be read, e.g. the file is gone, which an update repairs too).
fn service_outdated(installed: Option<String>) -> Option<String> {
    match installed {
        Some(v) if v == crate::build_info::VERSION => None,
        Some(v) => {
            log::info!(
                "search service is version {v}, Iris is {}: Settings › Search offers to update it",
                crate::build_info::VERSION
            );
            Some(v)
        }
        None => {
            log::info!(
                "search service program has no readable version; Settings offers to update it"
            );
            Some(String::from("?"))
        }
    }
}

/// What a "this PC" query found: the names that match as typed and, when looked for, the similar
/// ones (fuzzy, the exact ones left out).
#[derive(Default)]
pub(crate) struct Found {
    pub(crate) total: usize,
    pub(crate) below: Option<Box<Self>>,
    pub(crate) uncovered: bool,
    pub(crate) exact: Vec<IndexHit>,
    /// `None` when similar names weren't looked for.
    pub(crate) similar: Option<Vec<IndexHit>>,
}

/// Sets the flag when dropped (a search task dropped before its result arrived).
pub(crate) struct CancelOnDrop(pub(crate) Arc<AtomicBool>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Options for the local drives index. Shared with `--bench index` (see `bench_index.rs`) so the
/// benchmark builds exactly what the app builds.
pub(crate) fn local_index_options(
    roots: Vec<PathBuf>,
    drives: Vec<RootDrive>,
    cache: Option<PathBuf>,
    journal: Option<Arc<dyn Journal>>,
    can_build: Arc<dyn Fn() -> bool + Send + Sync>,
    skip_build_dirs: bool,
    spelling: iris_core::Transliteration,
    excluded: Vec<PathBuf>,
) -> IndexOptions {
    // Half the cores (max 8) so indexing doesn't saturate small machines.
    let threads =
        (std::thread::available_parallelism().map_or(4, std::num::NonZero::get) / 2).clamp(1, 8);
    IndexOptions {
        roots,
        drives,
        cache,
        threads,
        thread_init: Arc::new(crate::platform::sys::lower_io_priority),
        refresh_after: None,
        journal,
        can_build,
        skip_build_dirs,
        spelling,
        passive: false,
        excluded,
        max_items: None,
        incremental: false,
        update: UpdatePolicy::default(),
        folder_activity: None,
        hide_excluded: true,
    }
}

/// The drive each of `roots` is on, for how a walk lists it (#1329): a drive that `seeks` says
/// is a hard disk is walked by one thread of its own, and the partitions of one physical disk
/// (`disk`: [`Shell::drive_key`]) one after the other; the others share the walk's threads.
/// Asks each drive once (no disk access, microseconds); background thread.
pub(crate) fn root_drives(
    roots: &[PathBuf],
    seeks: impl Fn(&std::path::Path) -> bool,
    disk: impl Fn(&std::path::Path) -> String,
) -> Vec<RootDrive> {
    roots
        .iter()
        .map(|root| {
            if seeks(root) {
                RootDrive::Seeking(disk(root))
            } else {
                RootDrive::Parallel
            }
        })
        .collect()
}

/// Drops the drives the user excluded in settings.
pub(crate) fn without_skipped(roots: Vec<PathBuf>, skipped: &[PathBuf]) -> Vec<PathBuf> {
    roots
        .into_iter()
        .filter(|r| !skipped.iter().any(|s| iris_core::path::same(s, r)))
        .collect()
}

/// When a walk may run: real drives check system resources (defer under memory pressure or battery
/// saver); fake test drives always can.
fn can_build(real: bool) -> Arc<dyn Fn() -> bool + Send + Sync> {
    if real {
        Arc::new(crate::platform::sys::background_work_ok)
    } else {
        Arc::new(|| true)
    }
}

/// Whether the server is reachable (network locations; local is always reachable). Takes a few
/// seconds at most; call from a background thread.
fn reachable(root: &std::path::Path) -> bool {
    use iris_core::net::{NetProbe, Reach};
    let probe = crate::platform::sys::SystemNetProbe;
    let Some(server) = probe
        .unc(root)
        .and_then(|unc| iris_core::net::server_of(&unc))
    else {
        return true;
    };
    // A server the probe misjudged (#1161) is searched as Windows reaches it.
    !iris_core::net::probe_trusted(&server)
        || !matches!(probe.reach(&server), Reach::Down | Reach::NoSuchHost)
}

/// Cache file name of a network location's index. A mapped drive's name also covers the share it
/// points to (`target`), so remapping the letter to another share starts a new index instead of
/// using the old share's; a `\\server\share` location keeps the name it always had.
fn net_cache_name(root: &std::path::Path, target: Option<&std::path::Path>) -> String {
    let hash = match target.filter(|t| !iris_core::path::same(t, root)) {
        Some(target) => fnv(&PathBuf::from(format!(
            "{}|{}",
            root.display(),
            target.display()
        ))),
        None => fnv(root),
    };
    format!("index-net-{hash:016x}.bin")
}

/// Hash for network cache file names (FNV-1a, case-insensitive, stable across versions).
fn fnv(path: &std::path::Path) -> u64 {
    iris_core::hash::fnv1a(path.to_string_lossy().to_lowercase().as_bytes())
}

/// Network locations to index, each part of a share once: a mapped drive and the same
/// `\\server\share` (both added automatically when the share was opened both ways), or a folder
/// inside another location, would walk the same files twice and list them twice. The first of two
/// equal ones stays. `unc` gives where a mapped drive points.
fn one_walk_per_share(
    roots: Vec<PathBuf>,
    unc: impl Fn(&std::path::Path) -> Option<PathBuf>,
) -> Vec<PathBuf> {
    let keys: Vec<String> = roots
        .iter()
        .map(|root| iris_core::path::key(&unc(root).unwrap_or_else(|| root.clone())))
        .collect();
    let covered = |i: usize| {
        keys.iter().enumerate().any(|(j, other)| {
            j != i
                && if other == &keys[i] {
                    j < i
                } else {
                    iris_core::path::key_within(&keys[i], other)
                }
        })
    };
    roots
        .into_iter()
        .enumerate()
        .filter(|&(i, ref root)| {
            let keep = !covered(i);
            if !keep {
                log::info!(
                    "global search: {} is already indexed through another location",
                    root.display()
                );
            }
            keep
        })
        .map(|(_, root)| root)
        .collect()
}

/// Whether a local folder is in global search scope: `Some(true)` searched, `Some(false)` excluded
/// itself. `None` when not applicable (network, global search off, or a parent or whole drive
/// excluded; change it there or in settings). Reads settings only.
pub(crate) fn local_search_state(
    st: &crate::settings::Settings,
    path: &std::path::Path,
) -> Option<bool> {
    if !st.global_search || is_network_path(path) {
        return None;
    }
    let within = |root: &std::path::Path| iris_core::path::is_within(path, root);
    if st
        .index_exclusions()
        .any(|e| iris_core::path::same(e, path))
    {
        return Some(false);
    }
    let skipped = st.search_skipped_drives.iter().any(|d| within(d))
        || st.index_exclusions().any(|e| within(e));
    (!skipped).then_some(true)
}

/// Folder context menu "Exclude from this PC search" / "Include in this PC search". Removes the
/// exclusion when it's on this folder; an excluded parent can't be overridden here (use settings).
pub(crate) fn toggle_local_exclusion(path: PathBuf, cx: &mut App) {
    SettingsStore::global(cx).update(cx, |s, cx| {
        s.update(
            |st| {
                if st
                    .index_exclusions()
                    .any(|p| iris_core::path::same(p, &path))
                {
                    st.restore_index_folder(&path);
                } else {
                    st.exclude_index_folder(path);
                }
            },
            cx,
        );
    });
}

/// Roots of local fixed drives (no network or removable drives), each volume once: `subst`
/// drives and extra letters for an already listed volume are left out. Call from a background
/// thread.
pub(crate) fn local_drives(shell: &dyn Shell) -> Vec<PathBuf> {
    let roots = shell
        .load_places()
        .into_iter()
        .filter(|p| matches!(p.kind, PlaceKind::Drive { remote: false, .. }))
        .map(|p| p.path)
        .filter(|p| shell.is_fixed_disk(p))
        .collect();
    distinct_volumes(roots, |root| {
        drive_of(root)
            .and_then(crate::platform::sys::dos_device)
            .map(|device| DriveTarget::parse(&device))
    })
}

/// What a drive letter points at, from the DOS device table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DriveTarget {
    /// A volume (`\Device\HarddiskVolume3`).
    Volume(String),
    /// A folder on another drive (`subst S: C:\Users\me\Demo` maps S: to `\??\C:\Users\me\Demo`).
    Folder(PathBuf),
}

impl DriveTarget {
    pub(crate) fn parse(device: &str) -> Self {
        match device.strip_prefix(r"\??\") {
            Some(folder) => Self::Folder(PathBuf::from(folder)),
            None => Self::Volume(device.to_ascii_lowercase()),
        }
    }
}

/// Drive letter of a path (`C:\Users` to `C`).
pub(crate) fn drive_of(path: &std::path::Path) -> Option<char> {
    use std::path::{Component, Prefix};
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return None;
    };
    match prefix.kind() {
        Prefix::Disk(l) | Prefix::VerbatimDisk(l) => Some(char::from(l).to_ascii_uppercase()),
        _ => None,
    }
}

/// Drops roots that would index a volume a second time: a `subst` drive whose folder lies on
/// another root (followed through chained `subst`s), and a second letter for a volume already
/// listed. Roots whose target is unknown are kept.
pub(crate) fn distinct_volumes(
    roots: Vec<PathBuf>,
    target: impl Fn(&std::path::Path) -> Option<DriveTarget>,
) -> Vec<PathBuf> {
    let targets: Vec<Option<DriveTarget>> = roots.iter().map(|r| target(r)).collect();
    let folder_of = |letter: char| {
        roots.iter().zip(&targets).find_map(|(r, t)| match t {
            Some(DriveTarget::Folder(f)) if drive_of(r) == Some(letter) => Some(f.clone()),
            _ => None,
        })
    };
    // Where a subst folder really is: rewrite the drive while it is itself a subst drive.
    let resolve = |folder: &std::path::Path| {
        let mut folder = folder.to_path_buf();
        for _ in 0..8 {
            let Some(base) = drive_of(&folder).and_then(folder_of) else {
                break;
            };
            // Past `C:` and `\`.
            let rest: PathBuf = folder.components().skip(2).collect();
            folder = base.join(rest);
        }
        folder
    };
    let mut volumes: Vec<&str> = Vec::new();
    let mut kept = Vec::with_capacity(roots.len());
    for (root, t) in roots.iter().zip(&targets) {
        match t {
            Some(DriveTarget::Folder(folder)) => {
                let real = resolve(folder);
                let covered = roots.iter().zip(&targets).find(|(r, t)| {
                    !matches!(t, Some(DriveTarget::Folder(_)))
                        && iris_core::path::is_within(&real, r.as_path())
                });
                if let Some((other, _)) = covered {
                    log::info!(
                        "global search: {} is {} on {}, not indexed twice",
                        root.display(),
                        real.display(),
                        other.display()
                    );
                    continue;
                }
            }
            Some(DriveTarget::Volume(volume)) => {
                if volumes.contains(&volume.as_str()) {
                    log::info!(
                        "global search: {} is a volume already indexed, skipped",
                        root.display()
                    );
                    continue;
                }
                volumes.push(volume);
            }
            None => {}
        }
        kept.push(root.clone());
    }
    kept
}

/// `%LOCALAPPDATA%\Iris\index.bin` (string handling only).
pub(crate) fn default_cache_path() -> Option<PathBuf> {
    crate::paths::index_cache_file()
}

pub(crate) use crate::platform::sys::is_network_path;

/// Whether a network location is in "this PC" search: added explicitly, or (in auto mode) a mapped
/// drive or recent share that isn't excluded.
pub(crate) fn is_searched(st: &crate::settings::Settings, path: &std::path::Path) -> bool {
    st.search_network.iter().any(|p| p == path)
        || (auto_covered(st, path) && !st.search_network_excluded.iter().any(|p| p == path))
}

fn auto_covered(st: &crate::settings::Settings, path: &std::path::Path) -> bool {
    st.auto_covers(
        path,
        &crate::platform::sys::network_drive_roots(),
        network_target,
    )
}

/// Where a network location points (`\\server\share\...`), from Windows' own record; no network
/// access. What tells a mapped drive on a WebDAV server from one on a file server.
pub(crate) fn network_target(path: &std::path::Path) -> Option<PathBuf> {
    use iris_core::net::NetProbe as _;
    crate::platform::sys::SystemNetProbe.unc(path)
}

/// Add to or remove from "this PC" search (sidebar and folder context menus). Auto-added locations
/// use the exclusion list. A stale menu action cannot re-enable search.
pub(crate) fn toggle_network(path: PathBuf, cx: &mut App) {
    if !GlobalSearch::allowed(cx) {
        return;
    }
    SettingsStore::global(cx).update(cx, |s, cx| {
        s.update(
            |st| {
                let auto = auto_covered(st, &path);
                if is_searched(st, &path) {
                    st.search_network.retain(|p| *p != path);
                    if auto && !st.search_network_excluded.contains(&path) {
                        st.search_network_excluded.push(path);
                    }
                } else {
                    st.search_network_excluded.retain(|p| *p != path);
                    if !auto && !st.search_network.contains(&path) {
                        st.search_network.push(path);
                    }
                }
            },
            cx,
        );
    });
}

fn history_section(
    parent: Option<&std::path::Path>,
    root: Option<&std::path::Path>,
) -> Option<usize> {
    let (Some(parent), Some(root)) = (parent, root) else {
        return Some(0);
    };
    (!iris_core::path::same(parent, root))
        .then(|| usize::from(iris_core::path::is_within(parent, root)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The service is outdated when its program reports another version, or none at all.
    #[test]
    fn external_volume_guard_rejects_detach_and_letter_reuse() {
        let guard = super::VolumeGuard(vec![(r"F:\".into(), "old".to_owned())]);
        let paths = [r"F:\dir\a".into()];
        assert!(guard.check_with(&paths, |_| None).is_err());
        assert!(
            guard
                .check_with(&paths, |_| Some("new".to_owned()))
                .is_err()
        );
        assert!(guard.check_with(&paths, |_| Some("old".to_owned())).is_ok());
        assert!(guard.check_with(&[r"C:\other".into()], |_| None).is_ok());
    }
    #[test]
    fn a_service_from_another_version_is_outdated() {
        assert_eq!(
            service_outdated(Some(crate::build_info::VERSION.to_owned())),
            None
        );
        assert_eq!(
            service_outdated(Some("0.0.1-test".to_owned())),
            Some("0.0.1-test".to_owned())
        );
        assert_eq!(service_outdated(None), Some("?".to_owned()));
    }
    use std::path::Path;

    /// #1329: hard disks are named by their physical disk, so two partitions of one disk walk
    /// one after the other; a drive without a seek penalty isn't asked which disk it is on.
    #[test]
    fn hard_disks_are_named_by_their_physical_disk() {
        let roots: Vec<PathBuf> = [r"C:\", r"D:\", r"E:\", r"F:\"]
            .into_iter()
            .map(PathBuf::from)
            .collect();
        let seeks = |root: &Path| !root.starts_with(r"C:\");
        let disk = |root: &Path| {
            assert!(!root.starts_with(r"C:\"), "the SSD isn't asked");
            if root.starts_with(r"F:\") {
                "disk2".to_owned()
            } else {
                "disk1".to_owned()
            }
        };
        assert_eq!(
            root_drives(&roots, seeks, disk),
            [
                RootDrive::Parallel,
                RootDrive::Seeking("disk1".into()),
                RootDrive::Seeking("disk1".into()),
                RootDrive::Seeking("disk2".into()),
            ]
        );
    }

    /// A drive letter mapped to another share gets another cache (its old index is another
    /// share's); a `\\server\share` location keeps the name it always had.
    #[test]
    fn a_remapped_drive_letter_gets_its_own_cache() {
        let p = PathBuf::from;
        let x = p(r"X:\");
        let first = net_cache_name(&x, Some(&p(r"\\10.0.0.1\dad")));
        assert_ne!(first, net_cache_name(&x, Some(&p(r"\\10.0.0.2\other"))));
        assert_eq!(first, net_cache_name(&x, Some(&p(r"\\10.0.0.1\DAD"))));
        let share = p(r"\\nas\share");
        assert_eq!(
            net_cache_name(&share, Some(&share)),
            format!("index-net-{:016x}.bin", fnv(&share))
        );
    }

    /// A share opened both through its mapped drive and as `\\server\share` (both added
    /// automatically) is walked once; so is a folder inside another location.
    #[test]
    fn each_share_is_indexed_once() {
        let p = PathBuf::from;
        let unc = |root: &Path| {
            root.to_string_lossy()
                .starts_with("X:")
                .then(|| p(r"\\10.0.0.1\dad"))
        };
        let roots = vec![
            p(r"X:\"),
            p(r"\\10.0.0.1\DAD"),
            p(r"\\10.0.0.1\dad\Projects"),
            p(r"\\nas\other"),
            p(r"\\nas\other\"),
            p(r"\\nas\other2"),
        ];
        assert_eq!(
            one_walk_per_share(roots, unc),
            [p(r"X:\"), p(r"\\nas\other"), p(r"\\nas\other2")]
        );
        // A folder listed before its share still goes: the share covers it.
        assert_eq!(
            one_walk_per_share(vec![p(r"\\nas\s\sub"), p(r"\\nas\s")], |_| None),
            [p(r"\\nas\s")]
        );
    }

    #[test]
    fn local_folders_can_be_excluded_only_where_they_were_excluded() {
        let p = PathBuf::from;
        let mut st = crate::settings::Settings {
            global_search: true,
            search_excluded: vec![p(r"C:\Games")],
            search_skipped_drives: vec![p(r"D:\")],
            ..crate::settings::Settings::default()
        };
        assert_eq!(local_search_state(&st, Path::new(r"C:\Work")), Some(true));
        assert_eq!(local_search_state(&st, Path::new(r"c:\games")), Some(false));
        // Parent excluded or whole drive not indexed: can't change it here.
        assert_eq!(local_search_state(&st, Path::new(r"C:\Games\Steam")), None);
        assert_eq!(local_search_state(&st, Path::new(r"D:\Media")), None);
        assert_eq!(
            local_search_state(&st, Path::new(r"C:\GamesBackup")),
            Some(true)
        );
        st.global_search = false;
        assert_eq!(local_search_state(&st, Path::new(r"C:\Work")), None);
        assert!(iris_core::path::same(
            Path::new(r"C:\Games\"),
            Path::new(r"c:\GAMES")
        ));
    }

    /// A `subst` drive is a folder of another drive, and a volume can have more than one letter:
    /// each volume is indexed once (a `subst` drive used to be walked a second time).
    #[test]
    fn each_volume_is_indexed_once() {
        let p = PathBuf::from;
        let table = |root: &Path| {
            let device = match root.to_str()? {
                r"C:\" => r"\Device\HarddiskVolume3",
                r"D:\" => r"\Device\HarddiskVolume5",
                // Same volume as D: under a second letter.
                r"E:\" => r"\Device\HARDDISKVOLUME5",
                r"S:\" => r"\??\C:\Users\me\AppData\Local\Temp\Iris Demo",
                // subst of a subst: still on C:.
                r"T:\" => r"\??\S:\nested",
                // subst of a folder on a drive that isn't indexed (skipped in settings).
                r"U:\" => r"\??\F:\Media",
                _ => return None,
            };
            Some(DriveTarget::parse(device))
        };
        let roots = ["C:\\", "D:\\", "E:\\", "S:\\", "T:\\", "U:\\", "V:\\"].map(p);
        assert_eq!(
            distinct_volumes(roots.to_vec(), table),
            ["C:\\", "D:\\", "U:\\", "V:\\"].map(p),
            "S: and T: are folders on C:, E: is D: again; U: and the unknown V: stay"
        );
        // Order doesn't matter: a subst drive listed before its drive is still dropped.
        assert_eq!(
            distinct_volumes(["S:\\", "C:\\"].map(p).to_vec(), table),
            [p("C:\\")]
        );
        assert_eq!(
            DriveTarget::parse(r"\??\C:\Users"),
            DriveTarget::Folder(p(r"C:\Users"))
        );
    }

    /// The real DOS device table: a fixed drive maps to a volume device, never to a folder.
    #[test]
    fn the_system_drive_is_a_volume() {
        let device = crate::platform::sys::dos_device('C').expect("C: exists");
        assert!(
            matches!(DriveTarget::parse(&device), DriveTarget::Volume(v) if v.starts_with(r"\device\")),
            "{device}"
        );
    }
}
