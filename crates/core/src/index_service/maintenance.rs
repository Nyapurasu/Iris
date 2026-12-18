//! Per-volume merge scheduling and bounded repair of orphaned overlay entries.
use super::{OVERLAY_MAX, Rebuild, Shared};
use crate::index::{Index, Overlay, Seen, index_descends, is_indexable};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, atomic::Ordering};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Policy {
    // Entries retained by prune_merged are still searchable. Only a *new*
    // observation of one of them can count towards the next automatic fold.
    pub(super) through: u64,
    until: Option<Instant>,
    misses: u32,
}

pub(super) fn threshold(items: usize) -> usize {
    let percent = match items {
        0..=499_999 => 10,
        500_000..=1_999_999 => 5,
        _ => 2,
    };
    (items.saturating_mul(percent) / 100).clamp(OVERLAY_MAX.min(20_000), OVERLAY_MAX)
}

impl Policy {
    fn due(&self, overlay: &Overlay, items: usize, now: Instant) -> Option<usize> {
        let limit = threshold(items);
        if self.until.is_some_and(|until| now < until)
            || overlay.len() <= limit
            || overlay.seq().saturating_sub(self.through) <= limit as u64
        {
            return None;
        }
        let effective = overlay.count_since(self.through);
        (effective > limit).then_some(effective)
    }

    pub(super) fn finished(&mut self, through: u64, changed: usize, total: usize, now: Instant) {
        self.through = through;
        let mut delay = 15;
        if changed == 0 || changed.saturating_mul(10) < total {
            let backoff = [1, 5, 15, 60][self.misses.min(3) as usize];
            self.misses = self.misses.saturating_add(1);
            delay = if changed == 0 {
                backoff
            } else {
                delay.max(backoff)
            };
        } else {
            self.misses = 0;
        }
        self.until = Some(now + Duration::from_mins(delay));
    }
}

impl Shared {
    pub(super) fn background_busy(&self) -> bool {
        self.queries.load(Ordering::Relaxed) != 0
            || self.progress.volume.as_ref().is_some_and(|v| v.busy())
    }

    pub(super) fn merge_due(&self) -> Option<usize> {
        if self.lost_batches.load(Ordering::Acquire) != 0 || self.background_busy() {
            return None;
        }
        let items = self.index.read().as_ref()?.len();
        let policy = self.maintenance.lock();
        policy.due(&self.overlay.lock(), items, Instant::now())
    }

    pub(super) fn request_merge_if_due(self: &Arc<Self>) {
        if !self.building.load(Ordering::Acquire)
            && let Some(n) = self.merge_due()
        {
            self.request_build(Rebuild::OverlayFull(n));
        }
    }

    /// Never issue an I/O request per orphan. Group by parent, and only stat missing
    /// ancestors, top down. A failed stat isn't evidence that a child may be discarded.
    pub(super) fn check_overlay(&self) {
        self.inspect_overlay(true);
    }

    pub(super) fn inspect_overlay(&self, repair_missing: bool) {
        let (Some(index), snapshot) = self.read_snapshot() else {
            return;
        };
        if snapshot.is_empty() {
            return;
        }
        let mut blocked = HashSet::new();
        let mut parents = HashMap::<&Path, usize>::new();
        for path in snapshot.paths() {
            if let Some(dir) = path.parent() {
                *parents.entry(dir).or_default() += 1;
            }
        }
        let mut groups: Vec<_> = parents.into_iter().collect();
        if repair_missing {
            groups.sort_unstable_by_key(|(_, count)| std::cmp::Reverse(*count));
        }
        let mut repair = HashMap::new();
        let mut budget = 256usize;
        let mut probes = 512usize;
        for (dir, _) in groups {
            if self.stopped.load(Ordering::Relaxed) {
                return;
            }
            if dir.ancestors().any(|p| {
                snapshot
                    .seen(p)
                    .map_or_else(|| index.blocked_folder(p), Seen::blocked)
            }) {
                blocked.insert(dir);
            } else if repair_missing
                && budget > 0
                && probes > 0
                && !self.background_busy()
                && !snapshot.is_removed(dir)
                && snapshot.seen(dir).is_none()
            {
                probes -= 1;
                if index.resolve(dir, &self.stopped).is_none() {
                    self.repair_chain(dir, &index, &snapshot, &mut repair, &mut budget);
                }
            }
        }
        let discard: Vec<_> = snapshot
            .paths()
            .filter(|path| {
                path.parent().is_some_and(|p| blocked.contains(p))
                    || !is_indexable(&self.opts.roots, path)
                    || self.rules.is_inside_excluded(path)
                        && self.rules.hide_excluded
                        && snapshot.seen(path).is_some()
            })
            .map(Path::to_owned)
            .collect();
        if discard.is_empty() && repair.is_empty() {
            return;
        }
        log::info!(
            "global search: index check, {} filtered, {} parents recovered",
            discard.len(),
            repair.len()
        );
        let seq = snapshot.seq();
        drop(snapshot);
        let mut overlay = self.overlay.lock();
        // The directory state used to classify the group may have changed.
        if overlay.seq() != seq
            || self
                .index
                .read()
                .as_ref()
                .is_none_or(|i| !Arc::ptr_eq(i, &index))
        {
            return;
        }
        overlay.forget_paths(&discard, seq);
        for (path, seen) in repair {
            if overlay.seen(&path).is_none() && !overlay.is_removed(&path) {
                overlay.record(path, Some(seen));
            }
        }
    }

    fn repair_chain(
        &self,
        dir: &Path,
        index: &Index,
        snapshot: &Overlay,
        repair: &mut HashMap<PathBuf, Seen>,
        budget: &mut usize,
    ) {
        let mut missing = Vec::new();
        for parent in dir.ancestors() {
            if repair.contains_key(parent)
                || snapshot.seen(parent).is_some_and(|s| s.is_dir)
                || index.resolve(parent, &self.stopped).is_some()
            {
                break;
            }
            if missing.len() >= 32
                || self.opts.roots.contains(&parent.to_owned())
                || !is_indexable(&self.opts.roots, parent)
                || self.skipped_folder_of(parent).is_some()
                || self.rules.is_inside_excluded(parent)
            {
                return;
            }
            missing.push(parent);
        }
        for parent in missing.into_iter().rev() {
            if *budget == 0 || self.stopped.load(Ordering::Relaxed) || self.background_busy() {
                return;
            }
            *budget -= 1;
            let Ok(entry) = self.fs.stat(parent) else {
                return;
            };
            if !index_descends(&entry) {
                return;
            }
            repair.insert(parent.to_owned(), Seen::of(&entry));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_merge_counts_new_paths_not_stale_records_or_repeated_events() {
        let now = Instant::now();
        let mut policy = Policy::default();
        let mut overlay = Overlay::default();
        for n in 0..=OVERLAY_MAX {
            overlay.record(PathBuf::from(n.to_string()), None);
        }
        assert_eq!(policy.due(&overlay, 1, now), Some(OVERLAY_MAX + 1));
        policy.finished(overlay.seq(), 0, overlay.len(), now);
        for _ in 0..=OVERLAY_MAX {
            overlay.record(PathBuf::from("same"), None);
        }
        let later = now + Duration::from_mins(90);
        assert!(policy.due(&overlay, 1, later).is_none());
        for n in 0..OVERLAY_MAX {
            overlay.record(PathBuf::from(n.to_string()), None);
        }
        assert_eq!(policy.due(&overlay, 1, later), Some(OVERLAY_MAX + 1));
        for delay in [5, 15, 60, 60] {
            policy.finished(0, 0, overlay.len(), now);
            assert_eq!(policy.until, Some(now + Duration::from_mins(delay)));
        }
        policy.finished(0, overlay.len(), overlay.len(), now);
        assert_eq!(policy.misses, 0);
        assert_eq!(policy.until, Some(now + Duration::from_mins(15)));
        assert!(policy.due(&overlay, 1, now).is_none());
    }
}
