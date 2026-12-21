//! Readers share one immutable revision. A write only copies while that
//! revision is actually in use, never once per keystroke or per checkpoint.
use crate::index::Overlay;
use parking_lot::{Mutex, MutexGuard};
use std::ops::{Deref, DerefMut};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Default)]
pub(super) struct Store(Mutex<Arc<Overlay>>, AtomicU64);

impl super::Shared {
    /// Pair both reads with the publication lock, avoiding a race in which
    /// the final index appears and the partial is retired between the reads.
    pub(super) fn query_snapshot(&self) -> (Option<Arc<crate::index::Index>>, Arc<Overlay>) {
        let overlay = self.overlay.0.lock();
        let index = self
            .index
            .read()
            .clone()
            .or_else(|| self.progress.partial.lock().clone());
        (index, Arc::clone(&overlay))
    }

    /// Publish a staged directory move only if both inputs are still current.
    pub(super) fn publish_move(
        &self,
        index: &Arc<crate::index::Index>,
        before: &Arc<Overlay>,
        after: Overlay,
    ) -> Option<()> {
        let mut current = self.overlay.0.lock();
        if !Arc::ptr_eq(&current, before)
            || !Arc::ptr_eq(self.index.read().as_ref()?, index)
            || self.stopped.load(Ordering::Relaxed)
        {
            return None;
        }
        *current = Arc::new(after);
        drop(current);
        self.overlay.1.fetch_add(1, Ordering::Release);
        Some(())
    }

    /// A merge swaps the main index and prunes the overlay under the same
    /// lock. Take both together so a reader never combines two generations.
    pub(super) fn read_snapshot(&self) -> (Option<Arc<crate::index::Index>>, Arc<Overlay>) {
        let overlay = self.overlay.0.lock();
        let index = self.index.read().clone();
        (index, Arc::clone(&overlay))
    }
}

impl Store {
    pub(super) fn adopt(&self, snapshot: Arc<Overlay>) {
        let mut old = self.0.lock();
        *old = snapshot;
        drop(old);
        self.1.fetch_add(1, Ordering::Release);
    }

    pub(super) fn version(&self) -> u64 {
        self.1.load(Ordering::Acquire)
    }

    pub(super) fn lock(&self) -> Guard<'_> {
        let guard = self.0.lock();
        let seq = guard.seq();
        Guard(guard, seq, &self.1)
    }

    pub(super) fn snapshot(&self) -> Arc<Overlay> {
        Arc::clone(&self.0.lock())
    }
}

pub(super) struct Guard<'a>(MutexGuard<'a, Arc<Overlay>>, u64, &'a AtomicU64);

impl Drop for Guard<'_> {
    fn drop(&mut self) {
        if self.0.seq() != self.1 {
            self.2.fetch_add(1, Ordering::Release);
        }
    }
}

impl Deref for Guard<'_> {
    type Target = Overlay;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for Guard<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        Arc::make_mut(&mut self.0)
    }
}
