//! Runtime-neutral admission and deadline policies for plugin work.

use std::collections::BTreeMap;
use std::future::{Future, poll_fn};
use std::pin::pin;
use std::sync::Arc;
use std::task::Poll;
use std::time::{Duration, Instant};

use parking_lot::Mutex;

pub(super) const MIB: usize = 1024 * 1024;
pub(super) const QUEUED_PER_PLUGIN: usize = 4 * MIB;
pub(super) const QUEUED_TOTAL: usize = 16 * MIB;
pub(super) const WASM_INSTANCE: usize = 8 * MIB;
pub(super) const WASM_TOTAL: usize = 32 * MIB;
pub(super) const INTERACTIVE_QUEUE: Duration = Duration::from_millis(250);
pub(super) const SEARCH_TIMEOUT: Duration = Duration::from_secs(2);
pub(super) const MEDIA_TIMEOUT: Duration = Duration::from_secs(3);
pub(crate) const PREVIEW_TIMEOUT: Duration = Duration::from_secs(3);
pub(super) const TRANSFER_STALL: Duration = Duration::from_secs(30);

#[derive(Clone)]
pub(super) struct Budget {
    usage: Arc<Mutex<Usage>>,
    per_plugin: usize,
    total: usize,
}

#[derive(Default)]
struct Usage {
    plugins: BTreeMap<Arc<str>, usize>,
    total: usize,
}

impl Budget {
    pub(super) fn new(per_plugin: usize, total: usize) -> Self {
        Self {
            usage: Arc::default(),
            per_plugin,
            total,
        }
    }

    pub(super) fn try_reserve(&self, plugin: &Arc<str>, amount: usize) -> Option<Permit> {
        let amount = amount.max(1);
        let mut usage = self.usage.lock();
        let total = usage.total.checked_add(amount)?;
        let next = usage
            .plugins
            .get(plugin)
            .copied()
            .unwrap_or(0)
            .checked_add(amount)?;
        if total > self.total || next > self.per_plugin {
            return None;
        }
        usage.total = total;
        usage.plugins.insert(Arc::clone(plugin), next);
        drop(usage);
        Some(Permit {
            usage: Arc::clone(&self.usage),
            plugin: Arc::clone(plugin),
            amount,
        })
    }
}

pub(super) struct Permit {
    usage: Arc<Mutex<Usage>>,
    plugin: Arc<str>,
    amount: usize,
}

impl Drop for Permit {
    fn drop(&mut self) {
        let mut usage = self.usage.lock();
        if let Some(used) = usage.plugins.get_mut(&self.plugin) {
            *used -= self.amount;
            if *used == 0 {
                usage.plugins.remove(&self.plugin);
            }
            usage.total -= self.amount;
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Deadline(Instant);

impl Deadline {
    pub(super) fn after(start: Instant, duration: Duration) -> Self {
        Self(start + duration)
    }

    pub(super) fn remaining(self, now: Instant) -> Duration {
        self.0.saturating_duration_since(now)
    }

    pub(super) fn instant(self) -> Instant {
        self.0
    }
}

/// Drop the losing future so cancellation can propagate to its worker.
pub(crate) async fn before_timeout<T>(
    work: impl Future<Output = T>,
    timer: impl Future<Output = ()>,
) -> Option<T> {
    let mut work = pin!(work);
    let mut timer = pin!(timer);
    poll_fn(|cx| {
        if timer.as_mut().poll(cx).is_ready() {
            Poll::Ready(None)
        } else {
            work.as_mut().poll(cx).map(Some)
        }
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_budgets_release_usage_on_drop() {
        let budget = Budget::new(8, 10);
        let editor = Arc::from("editor");
        let launcher = Arc::from("launcher");
        let first = budget.try_reserve(&editor, 8).unwrap();
        assert!(budget.try_reserve(&editor, 1).is_none());
        assert!(budget.try_reserve(&launcher, 3).is_none());
        let second = budget.try_reserve(&launcher, 2).unwrap();
        drop(first);
        assert!(budget.try_reserve(&launcher, 6).is_some());
        drop(second);
        assert!(budget.usage.lock().plugins.is_empty());
    }
}
