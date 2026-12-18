//! A device notification reconciles the attached volumes without restarting unaffected drives.
use super::{
    DriveTarget, Roots, can_build, catalog, distinct_volumes, drive_of, local_index_options, pace,
    root_drives, without_skipped,
};
use crate::{
    settings::VolumeIndex,
    shell::{PlaceKind, Shell},
};
use iris_core::{
    Fs,
    index_service::{FolderActivity, IndexService, IndexStatus, UpdatePolicy},
    journal::Journal,
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone)]
pub(crate) struct Slot {
    pub root: PathBuf,
    pub id: String,
    pub external: bool,
    pub service: Arc<IndexService>,
    dir: Option<PathBuf>,
    gate: Option<Arc<pace::Pacer>>,
}
#[derive(Default, Clone)]
pub(super) struct Local {
    pub slots: Vec<Slot>,
    pub offline: Vec<catalog::Offline>,
    pub unidentified: bool,
}
impl Local {
    pub(super) fn services(&self) -> impl Iterator<Item = &Arc<IndexService>> {
        self.slots.iter().map(|s| &s.service)
    }
    pub(super) fn at(&self, path: &Path) -> Option<Arc<IndexService>> {
        self.slots
            .iter()
            .find(|s| s.id.is_empty() || iris_core::path::is_within(path, &s.root))
            .map(|s| Arc::clone(&s.service))
    }
    pub(super) fn stop(&self) {
        for s in self.services() {
            s.stop();
        }
    }
    pub(super) fn rebuilds(&self) -> u64 {
        self.services().map(|s| s.rebuilds()).sum()
    }
    pub(super) fn rebuild(&self) {
        for s in self.services() {
            s.rebuild();
        }
    }
    pub(super) fn status(&self) -> IndexStatus {
        let mut aggregate = IndexStatus::default();
        for s in self.services() {
            let status = s.status();
            if let Some(n) = status.count {
                *aggregate.count.get_or_insert(0) += n;
            }
            if let Some(n) = status.scanning {
                *aggregate.scanning.get_or_insert(0) += n;
            }
            aggregate.live |= status.live;
            aggregate.waiting |= status.waiting;
            aggregate.busy |= status.busy;
            aggregate.updated = aggregate.updated.max(status.updated);
        }
        if self.slots.is_empty() {
            aggregate.count = Some(0);
        }
        aggregate
    }
    pub(super) fn detach(&mut self, root: &Path) {
        self.slots.retain(|s| {
            if !iris_core::path::same(&s.root, root) {
                return true;
            }
            s.service.stop();
            if let Some(dir) = s.dir.clone().filter(|_| s.external) {
                crate::explorer::spawn_thread("volume-seen", move || {
                    catalog::seen(&dir, catalog::now());
                });
            }
            false
        });
    }
}

pub(super) struct Config {
    pub fs: Arc<dyn Fs>,
    pub shell: Arc<dyn Shell>,
    pub roots: Roots,
    pub cache: Option<PathBuf>,
    pub skipped: Vec<PathBuf>,
    pub excluded: Vec<PathBuf>,
    pub skip_build_dirs: bool,
    pub spelling: iris_core::Transliteration,
    pub update: UpdatePolicy,
    pub volumes: VolumeIndex,
    pub activity: Arc<FolderActivity>,
    pub notify: super::IndexNotifier,
}
struct Mount {
    roots: Vec<PathBuf>,
    id: String,
    external: bool,
    dir: Option<PathBuf>,
    cache: Option<PathBuf>,
}
impl Config {
    fn mounts(&self, unidentified: &mut bool) -> Vec<Mount> {
        if let Roots::Fixed(roots) = &self.roots {
            return vec![Mount {
                roots: without_skipped(roots.clone(), &self.skipped),
                id: String::new(),
                external: false,
                dir: None,
                cache: self.cache.clone(),
            }];
        }
        let paths = self
            .shell
            .load_places()
            .into_iter()
            .filter(|p| matches!(p.kind, PlaceKind::Drive { remote: false, .. }))
            .map(|p| p.path)
            .collect();
        let paths = distinct_volumes(without_skipped(paths, &self.skipped), |root| {
            drive_of(root)
                .and_then(crate::platform::sys::dos_device)
                .map(|d| DriveTarget::parse(&d))
        });
        let mut mounts = Vec::new();
        for root in paths {
            let Some((id, external, removable)) = crate::platform::sys::index_volume(&root) else {
                *unidentified = true;
                continue;
            };
            if (removable && !self.volumes.removable)
                || (!removable && external && !self.volumes.external)
                || self.volumes.excluded.contains(&id)
                || mounts.iter().any(|m: &Mount| m.id == id)
            {
                continue;
            }
            let dir = self
                .cache
                .as_ref()
                .filter(|_| !external || self.volumes.keep_days > 0)
                .and_then(|base| catalog::folder(base, &id));
            let cache = dir.as_ref().map(|d| d.join("index.bin"));
            mounts.push(Mount {
                roots: vec![root],
                id,
                external,
                dir,
                cache,
            });
        }
        mounts
    }
    pub(super) fn start(self, mut old: Local, reuse: bool, installed: bool) -> Local {
        let mut local = Local::default();
        let real = matches!(self.roots, Roots::LocalDrives);
        let mounts = self.mounts(&mut local.unidentified);
        let now = catalog::now();
        for slot in &old.slots {
            if !mounts
                .iter()
                .any(|m| m.id == slot.id && m.roots.first() == Some(&slot.root))
            {
                slot.service.stop();
                if slot.external
                    && let Some(dir) = &slot.dir
                {
                    catalog::seen(dir, now);
                }
            }
        }
        for mount in mounts {
            let root = mount.roots.first().cloned().unwrap_or_default();
            if mount.external
                && let Some(dir) = &mount.dir
            {
                catalog::reconnect(dir, now, self.volumes.keep_days);
            }
            let previous = old
                .slots
                .iter()
                .position(|s| s.root == root && s.id == mount.id)
                .map(|i| old.slots.remove(i));
            if reuse
                && let Some(slot) = previous.as_ref()
                && slot.dir == mount.dir
            {
                slot.service.drives_changed();
                local.slots.push(slot.clone());
                continue;
            }
            if let Some(slot) = &previous {
                slot.service.stop();
            }
            let disk = self.shell.drive_key(&root);
            let shared = local
                .slots
                .iter()
                .chain(&old.slots)
                .filter_map(|s| s.gate.as_ref())
                .find(|g| g.disk == disk)
                .map_or_default(|g| Arc::clone(&g.gate));
            let gate = real.then(|| {
                Arc::new(pace::Pacer {
                    identity: mount.id.clone(),
                    external: mount.external,
                    root: root.clone(),
                    disk,
                    gate: shared,
                    speed: self.volumes.speed,
                })
            });
            let mut options = self.options(mount.roots, mount.cache, real, installed);
            // Only NTFS has reliable enough directory timestamps for the startup shortcut.
            // Scheduled passes sample cold leaves too, with periodic full verification.
            options.incremental = mount.id.ends_with("-ntfs");
            let changed = self.notify.clone();
            let service = IndexService::start_paced(
                Arc::clone(&self.fs),
                options,
                previous.map(|s| s.service),
                gate.clone()
                    .map(|g| g as Arc<dyn iris_core::index::VolumePacer>),
                move || {
                    changed.notify();
                },
            );
            local.slots.push(Slot {
                root,
                id: mount.id,
                external: mount.external,
                dir: mount.dir,
                service: Arc::new(service),
                gate,
            });
        }
        if real && let Some(base) = &self.cache {
            let online = local
                .slots
                .iter()
                .filter(|s| s.dir.is_some())
                .map(|s| s.id.clone())
                .collect::<Vec<_>>();
            local.offline = catalog::prune(base, &online, self.volumes.keep_days, now, u64::MAX);
        }
        local
    }
    fn options(
        &self,
        roots: Vec<PathBuf>,
        cache: Option<PathBuf>,
        real: bool,
        installed: bool,
    ) -> iris_core::index_service::IndexOptions {
        let drives = if real {
            root_drives(&roots, crate::platform::sys::drive_seeks, |p| {
                self.shell.drive_key(p)
            })
        } else {
            Vec::new()
        };
        let mut options = local_index_options(
            roots,
            drives,
            cache,
            installed.then(|| {
                Arc::new(crate::platform::sys::SearchServiceJournal::new()) as Arc<dyn Journal>
            }),
            can_build(real),
            self.skip_build_dirs,
            self.spelling,
            self.excluded.clone(),
        );
        options.update = self.update;
        options.folder_activity = self.update.listens().then(|| Arc::clone(&self.activity));
        if real && self.volumes.speed != crate::settings::IndexSpeed::Fast {
            options.threads = 1;
        }
        options
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iris_core::fake::FakeFs;
    use std::time::Duration;
    fn slot(path: &str) -> Slot {
        let fs = FakeFs::new();
        fs.insert_many(path, 4);
        let root = PathBuf::from(path);
        let mut options = local_index_options(
            vec![root.clone()],
            Vec::new(),
            None,
            None,
            can_build(false),
            false,
            iris_core::Transliteration::default(),
            Vec::new(),
        );
        options.thread_init = Arc::new(|| {});
        let service = Arc::new(IndexService::start(fs, options, || {}));
        Slot {
            root,
            id: path.to_owned(),
            external: true,
            service,
            dir: None,
            gate: None,
        }
    }
    #[test]
    fn local_index_detach_and_manual_rebuild_leave_other_volumes_alone() {
        let mut local = Local {
            slots: vec![slot(r"C:\"), slot(r"F:\")],
            ..Local::default()
        };
        let wait = |local: &Local| {
            let start = std::time::Instant::now();
            while local.status().busy {
                assert!(start.elapsed() < Duration::from_secs(15));
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        wait(&local);
        let c = local.at(Path::new(r"C:\docs")).unwrap();
        let f = local.at(Path::new(r"F:\files")).unwrap();
        assert_eq!(
            local.status().count,
            Some(c.status().count.unwrap() + f.status().count.unwrap())
        );
        let count = c.rebuilds();
        f.rebuild();
        wait(&local);
        assert_eq!(f.rebuilds(), 2);
        local.detach(Path::new(r"F:\"));
        assert!(local.at(Path::new(r"F:\files")).is_none());
        assert_eq!(local.status().count, c.status().count);
        assert_eq!(c.rebuilds(), count);
    }
}
