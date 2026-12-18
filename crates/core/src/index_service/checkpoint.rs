//! Checkpoints: the latest journal positions and the changes since the build, saved now and
//! then (and when quitting) so a restart resumes instead of rebuilding.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::Instant;

use super::{CHECKPOINT_MAGIC, CHECKPOINTS, Shared, delta::Writer};
use crate::index::Overlay;
use crate::journal::Cursor;
use std::hash::{Hash, Hasher};

/// A little-endian `u32` from the front of `r`, which then starts after it.
fn take_u32(r: &mut &[u8]) -> Option<usize> {
    let (head, rest) = r.split_at_checked(4)?;
    *r = rest;
    Some(u32::from_le_bytes(head.try_into().ok()?) as usize)
}

const PACKED: &[u8; 8] = b"IRISCK03";

struct Snapshot {
    positions: Vec<Option<Cursor>>,
    delta: Overlay,
    skipped: Vec<String>,
    attempted: Overlay,
}

impl Shared {
    // A build timestamp alone has only second resolution. Bind new frames
    // to the exact mapped generation as well, including the mount letter.
    fn base_key(&self, index: &crate::index::Index) -> Option<u64> {
        if index.heap_bytes() != 0 {
            return None;
        }
        let file = self.cache_file.lock().clone()?;
        let metadata = std::fs::metadata(&file).ok()?;
        let mut hash = std::hash::DefaultHasher::new();
        file.file_name()?.hash(&mut hash);
        metadata.len().hash(&mut hash);
        metadata.modified().ok()?.hash(&mut hash);
        index.built_at().hash(&mut hash);
        index.roots().hash(&mut hash);
        index.excluded_hash().hash(&mut hash);
        Some(hash.finish())
    }

    /// Saves a checkpoint: the latest journal position per root plus changes recorded since the
    /// build. After a reboot the journal has usually overwritten the build-time position; with this
    /// we resume from the latest one instead of rebuilding. Roots without the journal are watched,
    /// and what the watcher saw can't be seen again after a restart: saved here too, it is found
    /// after one (until then a fresh saved index was loaded without it). Skipped while a rebuild
    /// runs. While changes are waiting to be stat'ed it saves the positions up to which they are
    /// in the overlay (`Shared::applied`): waiting for an empty queue instead, which a busy
    /// system drive hardly ever has, left the checkpoint where it was, and every start replayed
    /// from the same old position (#1389). `now`: whenever anything changed since the last one,
    /// not when [`CHECKPOINTS`] says (quitting).
    pub(super) fn save_checkpoint(&self, now: bool) {
        let Some(cache) = &self.opts.cache else {
            return;
        };
        // One at a time: the periodic one and the one at quit write the same files.
        let mut writer = self.saving.lock();
        let watched = !self.opts.passive && self.has_unjournaled();
        // Take positions before checking the queue: anything arriving later has a newer position
        // and is replayed on restart, never lost.
        let latest = self.latest.lock().clone();
        if !watched && latest.iter().all(Option::is_none) {
            return;
        }
        if self.building.load(Ordering::Acquire) {
            return;
        }
        let quiet = self.pending.lock().is_empty() && !self.draining.load(Ordering::Acquire);
        // Changes still waiting (or being stat'ed) may be before `latest`: save the positions
        // whose changes are all in the overlay instead; the rest are replayed after a restart.
        // What the watcher saw of the roots without the journal is in the next checkpoint.
        let cursors = if quiet {
            latest
        } else {
            self.applied.lock().1.clone()
        };
        let through = self.maintenance.lock().through;
        let moved = cursors != *self.checkpointed.lock()
            || writer.skipped != self.skipped.lock().seq
            || writer.attempted != through;
        let last = *self.last_checkpoint.lock();
        let changes = self
            .overlay
            .lock()
            .seq()
            .saturating_sub(last.map_or(0, |(_, seq)| seq));
        let due = if now {
            changes > 0 || moved
        } else {
            CHECKPOINTS.adjusted(watched, self.background_busy()).due(
                changes,
                moved,
                last.map(|(at, _)| at.elapsed()),
            )
        };
        if !due {
            return;
        }
        let Some(index) = self.index.read().clone() else {
            return;
        };
        let Some(base) = self.base_key(&index) else {
            return;
        };
        let Some((bytes, full, seq, skipped_seq, records)) =
            self.serialize(&index, &cursors, &writer, base, through, last.is_none())
        else {
            log::warn!("index checkpoint: unable to encode change batch");
            return;
        };
        let path = checkpoint_path(cache);
        if self.building.load(Ordering::Acquire)
            || self.lost_batches.load(Ordering::Acquire) != 0
            || self
                .index
                .read()
                .as_ref()
                .is_none_or(|now| !std::sync::Arc::ptr_eq(now, &index))
        {
            return;
        }
        match writer.write(&path, base, full, &bytes) {
            Ok(written) => {
                writer.records = records;
                writer.seq = seq;
                writer.attempted = through;
                writer.skipped = skipped_seq;
                *self.checkpointed.lock() = cursors;
                *self.last_checkpoint.lock() = Some((Instant::now(), seq));
                drop(writer);
                self.checkpoint_writes.fetch_add(1, Ordering::Relaxed);
                self.checkpoint_bytes.fetch_add(written, Ordering::Relaxed);
                log::debug!("index checkpoint: {written} bytes, full={full}, records={records}");
            }
            Err(err) => {
                *writer = Writer::default();
                drop(writer);
                log::warn!("failed to save index checkpoint {}: {err}", path.display());
            }
        }
    }

    fn serialize(
        &self,
        index: &crate::index::Index,
        cursors: &[Option<Cursor>],
        writer: &Writer,
        base: u64,
        through: u64,
        first: bool,
    ) -> Option<(Vec<u8>, bool, u64, u64, usize)> {
        let overlay = self.overlay.snapshot();
        let full = first
            || writer.compact(base)
            || overlay.reset_since(writer.seq)
            || through != writer.attempted
            // Sequence distance bounds the number of distinct changed paths.
            // Count them only when this upper bound could trigger compaction.
            || (writer.consolidate(overlay.len(), usize::try_from(overlay.seq().saturating_sub(writer.seq)).unwrap_or(usize::MAX))
                && writer.consolidate(overlay.len(), overlay.count_since(writer.seq)));
        let after = if full { 0 } else { writer.seq };
        let mut bytes = self.frame_header(index, cursors);
        let updates = overlay
            .write_records(&mut bytes, after.max(through), u64::MAX)
            .ok()?;
        let skipped_seq = self.append_skipped(&mut bytes, full, writer.skipped);
        if full && through > 0 && updates < overlay.len() {
            overlay.write_records(&mut bytes, 0, through).ok()?;
        }
        let records = if full {
            overlay.len()
        } else {
            writer.records.saturating_add(updates)
        };
        Some((bytes, full, overlay.seq(), skipped_seq, records))
    }

    fn append_skipped(&self, bytes: &mut Vec<u8>, full: bool, since: u64) -> u64 {
        let skipped = self.skipped.lock();
        let folders: Vec<_> = skipped
            .changed
            .iter()
            .filter(|(_, s)| full || **s > since)
            .collect();
        bytes.extend_from_slice(&(folders.len() as u32).to_le_bytes());
        for (key, _) in folders {
            bytes.extend_from_slice(&(key.len() as u32).to_le_bytes());
            bytes.extend_from_slice(key.as_bytes());
        }
        skipped.seq
    }

    fn frame_header(&self, index: &crate::index::Index, cursors: &[Option<Cursor>]) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(PACKED);
        bytes.extend_from_slice(&crate::index::unix_secs(index.built_at()).to_le_bytes());
        // One per root, `None` for one without the journal (and for every one before it follows).
        let roots = self.opts.roots.len();
        bytes.extend_from_slice(&(roots as u32).to_le_bytes());
        for cursor in (0..roots).map(|i| cursors.get(i).copied().flatten()) {
            match cursor {
                Some(c) => {
                    bytes.push(1);
                    bytes.extend_from_slice(&c.journal.to_le_bytes());
                    bytes.extend_from_slice(&c.usn.to_le_bytes());
                }
                None => bytes.extend_from_slice(&[0; 17]),
            }
        }
        bytes
    }

    /// Loads the checkpoint (after the saved index): if it belongs to the same index, puts its
    /// changes back in the overlay and records the latest positions for `choose_sources`.
    pub(super) fn load_checkpoint(&self) {
        let Some(cache) = &self.opts.cache else {
            return;
        };
        let Some(index) = self.index.read().clone() else {
            return;
        };
        let Some(base) = self.base_key(&index) else {
            return;
        };
        let mut cursors = Vec::new();
        let mut overlay = Overlay::default();
        let mut changes = super::SkippedChanges::default();
        let mut through = 0;
        let mut records = 0usize;
        let started = Instant::now();
        let Some(mut writer) = Writer::read(&checkpoint_path(cache), base, |raw| {
            let Some(Snapshot {
                positions,
                delta,
                skipped,
                attempted,
            }) = self.parse_frame(raw, &index)
            else {
                return false;
            };
            records = records
                .saturating_add(delta.len())
                .saturating_add(attempted.len());
            cursors = positions;
            if !attempted.is_empty() {
                overlay.replay(attempted);
                through = overlay.seq();
            }
            overlay.replay(delta);
            for key in skipped {
                changes.seq += 1;
                changes.changed.insert(key, changes.seq);
            }
            true
        }) else {
            return;
        };
        log::info!(
            "resuming index from checkpoint ({} changes, journal positions for {} of {} roots)",
            overlay.len(),
            cursors.iter().flatten().count(),
            cursors.len()
        );
        self.maintenance.lock().through = through;
        writer.attempted = through;
        writer.records = records;
        writer.slow = started.elapsed() >= std::time::Duration::from_millis(100);
        writer.seq = overlay.seq();
        writer.skipped = changes.seq;
        *self.last_checkpoint.lock() = Some((Instant::now(), writer.seq));
        *self.saving.lock() = writer;
        *self.overlay.lock() = overlay;
        *self.skipped.lock() = changes;
        self.checkpointed.lock().clone_from(&cursors);
        *self.resumed_from.lock() = cursors;
    }

    fn parse_frame(&self, bytes: &[u8], index: &crate::index::Index) -> Option<Snapshot> {
        let mut r = bytes;
        let mut take = |n: usize| -> Option<&[u8]> {
            let (head, rest) = r.split_at_checked(n)?;
            r = rest;
            Some(head)
        };
        let magic = take(8)?;
        let packed = magic == PACKED;
        if !packed && magic != CHECKPOINT_MAGIC {
            return None;
        }
        let built = u64::from_le_bytes(take(8)?.try_into().ok()?);
        if built != crate::index::unix_secs(index.built_at()) {
            return None;
        }
        let count = u32::from_le_bytes(take(4)?.try_into().ok()?) as usize;
        if count != self.opts.roots.len() {
            return None;
        }
        let mut cursors = Vec::with_capacity(count);
        for _ in 0..count {
            let c = take(17)?;
            if c[0] > 1 {
                return None;
            }
            cursors.push((c[0] == 1).then(|| Cursor {
                journal: u64::from_le_bytes(c[1..9].try_into().unwrap_or_default()),
                usn: i64::from_le_bytes(c[9..17].try_into().unwrap_or_default()),
            }));
        }
        let read = |input: &mut &[u8]| {
            if packed {
                Overlay::read_records(input, &self.opts.roots).ok()
            } else {
                Overlay::read_from(input).ok()
            }
        };
        let overlay = read(&mut r)?;
        let changed = take_u32(&mut r)?;
        let mut skipped = Vec::new();
        for _ in 0..changed {
            let len = take_u32(&mut r)?;
            let (key, rest) = r.split_at_checked(len)?;
            skipped.push(String::from_utf8(key.to_vec()).ok()?);
            r = rest;
        }
        let attempted = if r.is_empty() {
            Overlay::default()
        } else {
            read(&mut r)?
        };
        if !r.is_empty()
            || !packed
                && overlay.paths().chain(attempted.paths()).any(|path| {
                    !self.opts.roots.iter().any(|root| path.starts_with(root))
                        || path
                            .components()
                            .any(|c| matches!(c, std::path::Component::ParentDir))
                })
        {
            return None;
        }
        Some(Snapshot {
            positions: cursors,
            delta: overlay,
            skipped,
            attempted,
        })
    }
}

/// Journal checkpoint file name (`index.bin` -> `index.checkpoint`). Shared by both saved
/// files; it records which index it belongs to.
fn checkpoint_path(cache: &Path) -> PathBuf {
    cache.with_extension("checkpoint")
}
