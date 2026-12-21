//! Following the change journal: choosing which roots use it, following each root, taking
//! its events, and the gaps that force a rebuild.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::{
    GAP_BACKOFF, GAP_BACKOFF_MAX, GAP_FIRST_DELAY, GAP_REPEAT_WINDOW, REFOLLOW_WAITS, Rebuild,
    Shared, Start,
};
use crate::index::RootFailure;
use crate::journal::{Change, Cursor, Journal, JournalEvent};

// Check adjacency before coalescing or filtering anything. Other events
// could refer to an edit inside the moved tree under either spelling.
fn isolated_pair(changes: &[Change]) -> bool {
    matches!(changes,[old,new] if new.paired && new.moved_in && !old.moved_in && !old.transient && !new.transient)
}

/// Wait before rebuilding after a journal gap that came back `repeats` times lately.
pub(super) fn gap_wait(repeats: usize) -> Duration {
    if repeats == 0 {
        return GAP_FIRST_DELAY;
    }
    let doublings = u32::try_from(repeats - 1).unwrap_or(u32::MAX).min(16);
    GAP_BACKOFF
        .saturating_mul(1 << doublings)
        .min(GAP_BACKOFF_MAX)
}

impl Shared {
    /// Asks the background service which roots can use the journal and decides how to start.
    pub(super) fn choose_sources(&self) -> Start {
        let now: Vec<Option<Cursor>> = self
            .opts
            .roots
            .iter()
            .map(|root| self.opts.journal.as_ref().and_then(|j| j.cursor(root)))
            .collect();
        *self.journaled.lock() = now.iter().map(Option::is_some).collect();
        // Silent otherwise: such a root is watched, and changes made while Iris was closed are
        // only found by the next rebuild (#1389).
        if self.opts.journal.is_some() {
            for (root, _) in self
                .opts
                .roots
                .iter()
                .zip(&now)
                .filter(|(_, c)| c.is_none())
            {
                log::info!(
                    "global search: the index service gave no journal position for {}, \
                     using directory scans",
                    root.display()
                );
            }
        }
        if now.iter().all(Option::is_none) {
            return Start::NoJournal;
        }
        let index = self.index.read().clone();
        let Some(index) = index else {
            return Start::Build(*self.no_index.lock());
        };
        let mut saved = Vec::with_capacity(now.len());
        let resumed = self.resumed_from.lock().clone();
        for (i, current) in now.iter().enumerate() {
            // The checkpoint position is newer than the build-time one (still connects after a
            // reboot when the journal has overwritten the build-time position).
            let from = resumed
                .get(i)
                .copied()
                .flatten()
                .or_else(|| index.cursor(i));
            match (current, from) {
                (None, _) => saved.push(None),
                // Same journal and the saved position isn't ahead of now (otherwise, e.g. clock
                // went back, rebuild).
                (Some(cur), Some(old)) if cur.journal == old.journal && old.usn <= cur.usn => {
                    saved.push(Some(old));
                }
                (Some(_), _) => {
                    log::info!(
                        "global search: journal for {} doesn't match the index",
                        self.opts.roots[i].display()
                    );
                    return Start::Build(Rebuild::JournalMismatch);
                }
            }
        }
        Start::Resume(saved)
    }

    /// A temporary name may have been observed by a concurrent walk or an older
    /// journal batch. In that case keep the normal stat and tombstone path.
    pub(super) fn coalesce_moves(&self, changes: Vec<Change>) -> Vec<Change> {
        if !changes.iter().any(|c| c.transient)
            || self.building.load(Ordering::Acquire) && self.opts.update.listens()
            || self.draining.load(Ordering::Acquire)
            || !self.pending.lock().is_empty()
        {
            return changes;
        }
        let Some(index) = self.index.read().clone() else {
            return changes;
        };
        // Keep directories when the overlay might still have descendants,
        // and file names when an older spelling would require invalidation.
        let aliases: std::collections::HashSet<_> = {
            let overlay = self.overlay.lock();
            if overlay.len() > 4096 {
                return changes;
            }
            overlay.paths().map(crate::path::key).collect()
        };
        changes
            .into_iter()
            .filter(|c| {
                !c.transient
                    || self.hidden_change(&c.path) // discarded by filter_changes without an index lookup
                    || (c.moved_in && !aliases.is_empty())
                    || aliases.contains(&crate::path::key(&c.path))
                    || index.contains_item(&c.path, &self.stopped)
            })
            .collect()
    }

    /// Finish a scheduled local update without a walk when the journal is continuous.
    /// Each local volume has its own service. A mixed group still needs a walk.
    pub(super) fn update_from_journal(self: &Arc<Self>) -> Result<(), Rebuild> {
        let [root] = self.opts.roots.as_slice() else {
            return Err(Rebuild::Planned);
        };
        let journal = self.opts.journal.as_ref().ok_or(Rebuild::Planned)?;
        let Some(index) = self.index.read().clone() else {
            return Err(*self.no_index.lock());
        };
        let from = self
            .latest
            .lock()
            .first()
            .copied()
            .flatten()
            .or_else(|| self.resumed_from.lock().first().copied().flatten())
            .or_else(|| index.cursor(0));
        // Sample the volume after the follower. A live update racing this check must
        // not make our position appear to be ahead of Windows.
        let target = journal.cursor(root).ok_or(Rebuild::Planned)?;
        let from = from.ok_or(Rebuild::JournalMismatch)?;
        if from.journal != target.journal || from.usn > target.usn {
            return Err(Rebuild::JournalMismatch);
        }
        if self.opts.update.listens() {
            // A live follower is already consuming this journal. Never start another reader
            // or advance its cursor from the timer.
            return if self.caught_up.lock().first() == Some(&true) {
                Ok(())
            } else {
                Err(Rebuild::Planned)
            };
        }
        let position = if from == target {
            from
        } else {
            let (changes, cursor) = self.read_until(journal.as_ref(), root, from, target)?;
            let paired = isolated_pair(&changes);
            let paths = self.filter_changes(
                self.coalesce_moves(changes)
                    .into_iter()
                    .map(|c| (c.path, c.moved_in)),
                false,
            );
            self.apply_paths(&paths, paired)?;
            cursor
        };
        if self.stopped.load(Ordering::Acquire)
            || self
                .progress
                .volume
                .as_ref()
                .is_some_and(|v| !v.still_mounted())
        {
            return Err(Rebuild::JournalGap);
        }
        self.set_positions(&[Some(position)]);
        Ok(())
    }

    // Reuse the existing service protocol, dropping the reader at the snapshot boundary.
    // Bound the backlog even when the callback runs synchronously inside follow().
    fn read_until(
        self: &Arc<Self>,
        journal: &dyn Journal,
        root: &std::path::Path,
        from: Cursor,
        target: Cursor,
    ) -> Result<(Vec<Change>, Cursor), Rebuild> {
        use std::sync::mpsc::{self, RecvTimeoutError};
        let (tx, rx) = mpsc::channel();
        let batch = parking_lot::Mutex::new(Some(Vec::<Change>::new()));
        let weak = Arc::downgrade(self);
        let _reader = journal
            .follow(
                root,
                from,
                Box::new(move |event| {
                    let mut batch = batch.lock();
                    let Some(changes) = batch.as_mut() else {
                        return;
                    };
                    let result = match event {
                        JournalEvent::Changed {
                            changes: incoming,
                            cursor,
                        } if cursor.journal == target.journal => {
                            changes.extend(incoming);
                            // Apply the backlog limit to indexable paths. Replaying a
                            // burst from a pruned tree must not trigger a full scan.
                            if changes.len() > super::OVERLAY_MAX
                                && let Some(shared) = weak.upgrade()
                            {
                                let filtered = shared.filter_changes(
                                    std::mem::take(changes)
                                        .into_iter()
                                        .map(|c| (c.path, c.moved_in)),
                                    false,
                                );
                                changes.extend(filtered.into_iter().map(|(path, moved_in)| {
                                    Change {
                                        path,
                                        moved_in,
                                        transient: false,
                                        paired: false,
                                    }
                                }));
                                changes.sort_unstable_by(|a, b| a.path.cmp(&b.path));
                                changes.dedup_by(|a, b| {
                                    if a.path != b.path {
                                        return false;
                                    }
                                    b.moved_in |= a.moved_in;
                                    true
                                });
                            }
                            if changes.len() > super::OVERLAY_MAX {
                                Err(Rebuild::TooManyChanges(changes.len()))
                            } else {
                                if cursor.usn < target.usn {
                                    return;
                                }
                                Ok(cursor)
                            }
                        }
                        // The service can filter out records (e.g. excluded paths).
                        JournalEvent::CaughtUp => Ok(target),
                        _ => Err(Rebuild::JournalGap),
                    };
                    if let Some(done) = batch.take() {
                        let _ = tx.send(result.map(|cursor| (done, cursor)));
                    }
                }),
            )
            .map_err(|err| {
                log::warn!("cannot replay journal for {}: {err}", root.display());
                Rebuild::JournalGap
            })?;
        let deadline = Instant::now() + Duration::from_secs(60);
        while !self.stopped.load(Ordering::Acquire) && Instant::now() < deadline {
            match rx.recv_timeout(Duration::from_millis(200)) {
                Ok(result) => return result,
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
        Err(Rebuild::JournalGap)
    }

    pub(super) fn set_positions(&self, cursors: &[Option<Cursor>]) {
        *self.latest.lock() = cursors.to_vec();
        let mut applied = self.applied.lock();
        applied.0 += 1;
        applied.1 = cursors.to_vec();
    }

    /// Whether a root is watched instead of followed through the journal. One there is no
    /// permission for is neither: nothing of it is in the index to go stale.
    pub(super) fn has_unjournaled(&self) -> bool {
        let journaled = self.journaled.lock().clone();
        (0..self.opts.roots.len()).any(|i| {
            !journaled.get(i).copied().unwrap_or(false)
                && self.root_failure(i) != Some(RootFailure::Denied)
        })
    }

    /// Follows the journal from `cursors` (replacing current followers). Journaled roots with no
    /// position (service stopped) or that fail to follow fall back to watching.
    pub(super) fn follow_all(self: &Arc<Self>, cursors: &[Option<Cursor>]) {
        if !self.opts.update.listens() || self.opts.passive {
            return;
        }
        let Some(journal) = self.opts.journal.clone() else {
            return;
        };
        let journaled = self.journaled.lock().clone();
        self.set_positions(cursors);
        let mut followers = self.followers.lock();
        if self.stopped.load(Ordering::Acquire) {
            return;
        }
        followers.clear();
        self.live.store(0, Ordering::Relaxed);
        *self.caught_up.lock() = vec![false; self.opts.roots.len()];
        let mut fallback = Vec::new();
        for (i, root) in self.opts.roots.iter().enumerate() {
            if !journaled.get(i).copied().unwrap_or(false) {
                continue;
            }
            let Some(cursor) = cursors.get(i).copied().flatten() else {
                fallback.push(i);
                continue;
            };
            match self.follow_root(journal.as_ref(), i, cursor) {
                Ok(f) => followers.push((i, f)),
                Err(err) => {
                    log::warn!("can't follow journal {}: {err}", root.display());
                    fallback.push(i);
                }
            }
        }
        drop(followers);
        if !fallback.is_empty() {
            {
                let mut journaled = self.journaled.lock();
                for &i in &fallback {
                    journaled[i] = false;
                }
            }
            self.watch_roots_at(&Arc::downgrade(self), &fallback);
        }
    }

    /// Follows the journal of root `i` from `cursor`; its events go to [`Self::on_journal`].
    fn follow_root(
        self: &Arc<Self>,
        journal: &dyn Journal,
        i: usize,
        cursor: Cursor,
    ) -> std::io::Result<Box<dyn Send>> {
        let root = self.opts.roots.get(i).cloned().unwrap_or_default();
        let weak = Arc::downgrade(self);
        let caught_up = AtomicBool::new(false);
        journal.follow(
            &root,
            cursor,
            Box::new(move |event| {
                if let Some(shared) = weak.upgrade() {
                    shared.on_journal(i, event, &caught_up);
                }
            }),
        )
    }

    /// The index service went away (stopped, or being updated): once it's back, root `i` is
    /// followed again from its last position, which misses nothing, instead of rebuilding the
    /// whole index (#343). Only if it doesn't come back is it a journal gap. A rebuild that
    /// starts meanwhile follows every root itself.
    fn follow_again(self: &Arc<Self>, i: usize) {
        let weak = Arc::downgrade(self);
        let spawned = std::thread::Builder::new()
            .name("arke-index-refollow".into())
            .spawn(move || {
                for wait in REFOLLOW_WAITS {
                    std::thread::sleep(*wait);
                    let Some(shared) = weak.upgrade() else { return };
                    if shared.stopped.load(Ordering::Relaxed)
                        || shared.building.load(Ordering::Acquire)
                    {
                        return;
                    }
                    let (Some(journal), Some(cursor)) = (
                        shared.opts.journal.clone(),
                        shared.latest.lock().get(i).copied().flatten(),
                    ) else {
                        break;
                    };
                    match shared.follow_root(journal.as_ref(), i, cursor) {
                        Ok(follower) => {
                            let mut followers = shared.followers.lock();
                            if !shared.stopped.load(Ordering::Acquire) {
                                followers.retain(|(root_ix, _)| *root_ix != i);
                                followers.push((i, follower));
                            }
                            drop(followers);
                            return;
                        }
                        Err(err) => log::info!("global search: index service not back yet: {err}"),
                    }
                }
                if let Some(shared) = weak.upgrade() {
                    shared.journal_gap(i);
                }
            });
        if spawned.is_err() {
            self.journal_gap(i);
        }
    }

    fn on_journal(self: &Arc<Self>, root: usize, event: JournalEvent, caught_up: &AtomicBool) {
        if self.stopped.load(Ordering::Relaxed) {
            return;
        }
        match event {
            JournalEvent::Changed { changes, cursor } => {
                let paired = isolated_pair(&changes);
                self.enqueue_batch(
                    self.coalesce_moves(changes)
                        .into_iter()
                        .map(|c| (c.path, c.moved_in)),
                    caught_up.load(Ordering::Relaxed),
                    paired,
                );
                // Queue first, then record the position, so a checkpoint sees pending work and
                // never skips it.
                if let Some(slot) = self.latest.lock().get_mut(root) {
                    *slot = Some(cursor);
                }
            }
            JournalEvent::CaughtUp => {
                if let Some(slot) = self.caught_up.lock().get_mut(root) {
                    *slot = true;
                }
                if !caught_up.swap(true, Ordering::Relaxed) {
                    self.live.fetch_add(1, Ordering::Relaxed);
                    (self.on_change)();
                }
            }
            JournalEvent::Lost => {
                if let Some(slot) = self.caught_up.lock().get_mut(root) {
                    *slot = false;
                }
                if caught_up.swap(false, Ordering::Relaxed) {
                    self.live.fetch_sub(1, Ordering::Relaxed);
                }
                log::info!(
                    "global search: journal gap on {}",
                    self.opts
                        .roots
                        .get(root)
                        .map_or_default(|r| r.display().to_string())
                );
                self.journal_gap(root);
            }
            JournalEvent::Disconnected => {
                if let Some(slot) = self.caught_up.lock().get_mut(root) {
                    *slot = false;
                }
                if caught_up.swap(false, Ordering::Relaxed) {
                    self.live.fetch_sub(1, Ordering::Relaxed);
                }
                log::info!(
                    "global search: index service gone while following {}, following again once it's back",
                    self.opts
                        .roots
                        .get(root)
                        .map_or_default(|r| r.display().to_string())
                );
                self.follow_again(root);
            }
        }
    }

    /// The journal of root `i` can't be followed any more: rebuild, after a short wait, and spaced
    /// further apart while gaps keep coming back. Until then the current index keeps serving
    /// searches. Not for a root that couldn't be listed: a rebuild wouldn't get to it either, and
    /// it has one coming once it can be (#1499).
    fn journal_gap(self: &Arc<Self>, i: usize) {
        const GAP_COALESCE: Duration = Duration::from_secs(2);
        if self.root_failure(i).is_some() {
            return;
        }
        let now = Instant::now();
        let repeats = {
            let mut recent = self.gap_rebuilds.lock();
            recent.retain(|t| now.duration_since(*t) < GAP_REPEAT_WINDOW);
            if recent
                .last()
                .is_some_and(|t| now.duration_since(*t) < GAP_COALESCE)
            {
                recent.len().saturating_sub(1)
            } else {
                recent.push(now);
                recent.len() - 1
            }
        };
        let wait = gap_wait(repeats);
        if repeats > 0 {
            log::info!(
                "global search: journal gap again ({repeats} in the last hour), rebuilding in {} s",
                wait.as_secs()
            );
        }
        self.schedule(Rebuild::JournalGap, now + wait);
    }
}
