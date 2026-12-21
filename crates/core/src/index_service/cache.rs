//! The saved index files: loading the newer usable one, installing an index, and saving to the
//! file not mapped.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use super::{Rebuild, Shared, spawn};
use crate::index::{Index, IndexHeader};

impl Shared {
    /// Takes over a compatible snapshot and removes newly excluded subtrees in memory.
    pub(super) fn adopt_snapshot(&self, previous: &Self) -> Option<Vec<PathBuf>> {
        if self.opts.roots != previous.opts.roots
            || self.opts.skip_build_dirs != previous.opts.skip_build_dirs
            || self.opts.spelling != previous.opts.spelling
            || self.opts.cache != previous.opts.cache
        {
            return None;
        }
        *self.last_scan.lock() = *previous.last_scan.lock();
        let mut applied = previous.applied.lock().1.clone();
        if applied.is_empty() {
            applied.clone_from(&previous.resumed_from.lock());
        }
        let (index, snapshot) = previous.read_snapshot();
        let index = index?;
        self.cache_file
            .lock()
            .clone_from(&previous.cache_file.lock());
        *self.last_full_walk.lock() = *previous.last_full_walk.lock();
        let restored: Vec<_> = previous
            .rules
            .excluded
            .iter()
            .filter(|path| !self.rules.is_inside_excluded(path))
            .cloned()
            .collect();
        if index.excluded_hash() == self.rules.fingerprint() {
            *self.index.write() = Some(index);
            self.overlay.adopt(snapshot);
            // Never adopt a cursor ahead of the copied overlay. A live reader may have
            // queued changes which the old service hasn't processed yet.
            *self.resumed_from.lock() = applied;
        } else if self.rules.hide_excluded {
            let mut overlay = Arc::unwrap_or_clone(snapshot);
            overlay.exclude(&self.rules);
            let (plan, unplaced, _) = index.plan_merge(&overlay, &self.rules, &self.stopped)?;
            let seq = overlay.seq();
            overlay.prune_merged(seq, &unplaced);
            // Publishing the new fingerprint before filling reinstated paths
            // would leave a permanently incomplete cache after an interruption.
            let next = if restored.is_empty() {
                self.save_plan(plan)?.0
            } else {
                plan.materialize()
            };
            *self.overlay.lock() = overlay;
            self.set_index(next);
        } else {
            return None;
        }
        Some(restored)
    }
    /// Loads the saved index: picks the newer of `cache` and its alternate (see [`alt_path`]),
    /// mapped directly rather than copied into memory. The other one is deleted. Only the headers
    /// are read to choose; only the file used is validated (the older one only if the newer turns
    /// out damaged), and it is read ahead in the background ([`crate::index::Readahead::run`]).
    pub(super) fn load_cache(&self) -> bool {
        let Some(path) = &self.opts.cache else {
            return false;
        };
        let remappable = self.progress.volume.is_some() && self.opts.roots.len() == 1;
        let fingerprint = self.rules.fingerprint();
        // Roots or the skip-build-dirs setting changed: the old index is unusable.
        let (candidates, mut missing) = usable_caches(path, |header| {
            (header.roots == self.opts.roots || (remappable && header.roots.len() == 1))
                && header.skipped_build_dirs == self.opts.skip_build_dirs
                && header.excluded_hash == fingerprint
                && header.spelling == self.opts.spelling
        });
        let mut best: Option<(Index, PathBuf)> = None;
        for candidate in candidates {
            let init = &self.opts.thread_init;
            let opened = Index::open_with(&candidate, |ahead| {
                let volume = self.progress.volume.clone();
                let allowed = Arc::clone(&self.opts.can_build);
                spawn("index-readahead", init, move || {
                    ahead.run_while(|| allowed() && volume.as_ref().is_none_or(|v| v.prefetch()));
                });
            });
            match opened {
                Ok(index) if index.spelling() == self.opts.spelling => {
                    best = Some((index, candidate));
                    break;
                }
                Ok(_) => {
                    missing = Rebuild::NoIndex;
                }
                Err(err) => {
                    if missing == Rebuild::NoIndex {
                        missing = Rebuild::Unreadable;
                    }
                    log::info!(
                        "global search index unusable, rebuilding {}: {err}",
                        candidate.display()
                    );
                }
            }
        }
        let Some((mut index, from)) = best else {
            *self.no_index.lock() = missing;
            return false;
        };
        let same = index.roots() == self.opts.roots;
        if !same && (!remappable || index.remount(&self.opts.roots[0]).is_none()) {
            return false;
        }
        log::info!(
            "loaded index: {} items, {} bytes ({})",
            index.len(),
            std::fs::metadata(&from).map_or(0, |m| m.len()),
            from.display()
        );
        for other in [path.clone(), alt_path(path)] {
            if other != from {
                let _ = std::fs::remove_file(&other);
            }
        }
        *self.cache_file.lock() = Some(from);
        *self.last_full_walk.lock() = std::fs::read_to_string(walked_path(path))
            .ok()
            .and_then(|s| s.trim().parse().ok());
        *self.last_scan.lock() = std::fs::read_to_string(path.with_extension("refreshed"))
            .ok()
            .and_then(|value| value.trim().parse().ok())
            .and_then(|secs| {
                SystemTime::UNIX_EPOCH.checked_add(std::time::Duration::from_secs(secs))
            })
            .or_else(|| Some(index.built_at()));
        self.set_index(index);
        // Checkpoint changes contain absolute paths under the previous letter.
        same
    }

    pub(super) fn record_scan(&self, at: SystemTime) {
        *self.last_scan.lock() = Some(at);
        if let Some(cache) = &self.opts.cache {
            let target = cache.with_extension("refreshed");
            let seconds = crate::index::unix_secs(at);
            if let Err(err) = crate::fs::replace_file(
                &target,
                &cache.with_extension("refreshed.tmp"),
                seconds.to_string().into_bytes(),
            ) {
                log::warn!("cannot record index scan time {}: {err}", target.display());
            }
        }
    }

    /// Installs a loaded, built, refreshed or merged index, with the table of each folder's
    /// children that lets a search visit just a subtree (built here, on the service's thread, so
    /// no search waits for it).
    pub(super) fn set_index(&self, mut index: Index) {
        index.index_children();
        *self.index.write() = Some(Arc::new(index));
        (self.on_change)();
    }

    /// Keep the previous cache and checkpoint on any failure.
    pub(super) fn save_plan(
        &self,
        plan: crate::index::MergePlan<'_>,
    ) -> Option<(Index, Option<PathBuf>)> {
        let Some(path) = &self.opts.cache else {
            return Some((plan.materialize(), None));
        };
        let target = if self.cache_file.lock().as_deref() == Some(path.as_path()) {
            alt_path(path)
        } else {
            path.clone()
        };
        let result = save_with(&target, |w| plan.write_to(w)).and_then(|()| Index::open(&target));
        match result {
            Ok(mapped)
                if mapped.len() == plan.len() && mapped.spelling() == self.rules.spelling =>
            {
                Some((mapped, self.cache_file.lock().replace(target)))
            }
            Ok(_) => {
                log::warn!("merged index read back differently");
                None
            }
            Err(err) => {
                log::warn!("cannot save merged index {}: {err}", target.display());
                None
            }
        }
    }

    /// Writes `index` to the cache file not currently mapped and maps it instead (the in-memory
    /// copy can then go). Returns the index to use and the file it replaces.
    pub(super) fn save_and_map(&self, index: Index) -> (Index, Option<PathBuf>) {
        let mut index = index;
        let mut replaced = None;
        if let Some(path) = &self.opts.cache {
            // The currently mapped file can't be overwritten: write the other one and map that
            // instead (the in-memory copy can then be released).
            let current = self.cache_file.lock().clone();
            let target = if current.as_deref() == Some(path.as_path()) {
                alt_path(path)
            } else {
                path.clone()
            };
            match save(&target, &index) {
                Ok(()) => match Index::open(&target) {
                    Ok(mapped)
                        if mapped.len() == index.len() && mapped.spelling() == index.spelling() =>
                    {
                        index = mapped;
                        replaced = self.cache_file.lock().replace(target);
                    }
                    Ok(_) => log::warn!("index file read back differently: {}", target.display()),
                    Err(err) => log::warn!("cannot reread index file {}: {err}", target.display()),
                },
                Err(err) => log::warn!("failed to save index file {}: {err}", target.display()),
            }
        }
        if index.heap_bytes() > 0 {
            // Not saved (or not read back): it stays in memory, so give back the room set aside.
            index.shrink_to_fit();
        }
        (index, replaced)
    }
}

/// When the saved index was last walked in full (not refreshed), in Unix seconds as text.
pub(super) fn walked_path(cache: &Path) -> PathBuf {
    cache.with_extension("walked")
}

/// Alternate save name (`index.bin` -> `index.alt.bin`). The mapped file can't be
/// overwritten, so saves alternate between the two names.
pub(super) fn alt_path(path: &Path) -> PathBuf {
    let stem = path
        .file_stem()
        .map_or_default(|s| s.to_string_lossy().into_owned());
    let name = match path.extension() {
        Some(ext) => format!("{stem}.alt.{}", ext.to_string_lossy()),
        None => format!("{stem}.alt"),
    };
    path.with_file_name(name)
}

/// The saved files (`cache` and its alternate) whose header `fits` the current settings, newest
/// first (on a tie `cache` first), and why there's no usable one if none fits. Reads only each
/// file's header ([`Index::read_header`]), however big the files are.
pub(super) fn usable_caches(
    cache: &Path,
    fits: impl Fn(&IndexHeader) -> bool,
) -> (Vec<PathBuf>, Rebuild) {
    let mut usable: Vec<(SystemTime, PathBuf)> = Vec::new();
    let mut missing = Rebuild::NoIndex;
    for candidate in [cache.to_path_buf(), alt_path(cache)] {
        match Index::read_header(&candidate) {
            Ok(header) if fits(&header) => usable.push((header.built_at, candidate)),
            Ok(_) => missing = Rebuild::SettingsChanged,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => {
                if missing == Rebuild::NoIndex {
                    missing = Rebuild::Unreadable;
                }
                log::info!(
                    "global search index unusable, rebuilding {}: {err}",
                    candidate.display()
                );
            }
        }
    }
    // Stable: equal times keep `cache` first.
    usable.sort_by_key(|(built_at, _)| std::cmp::Reverse(*built_at));
    (usable.into_iter().map(|(_, path)| path).collect(), missing)
}

/// Publish only after the file contents have reached disk.
pub(super) fn save(path: &Path, index: &Index) -> io::Result<()> {
    save_with(path, |w| index.write_to(w))
}

fn save_with(
    path: &Path,
    write: impl FnOnce(&mut io::BufWriter<std::fs::File>) -> io::Result<()>,
) -> io::Result<()> {
    static SAVE_ID: AtomicU64 = AtomicU64::new(0);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let id = SAVE_ID.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("{}.{}.tmp", std::process::id(), id));
    let file = std::fs::File::create_new(&tmp)?;
    let result = (|| {
        let mut w = io::BufWriter::new(file);
        write(&mut w)?;
        io::Write::flush(&mut w)?;
        w.get_ref().sync_all()?;
        drop(w);
        std::fs::rename(&tmp, path)?;
        if let Ok(meta) = std::fs::metadata(path) {
            log::info!("index cache written: {} bytes", meta.len());
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}
