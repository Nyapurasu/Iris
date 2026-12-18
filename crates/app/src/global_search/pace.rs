//! Directory scans and batched MFT listings. Partitions on the same disk share one time gate.
use crate::settings::IndexSpeed;
use parking_lot::Mutex;
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
static TRANSFERS: AtomicUsize = AtomicUsize::new(0);
/// Only query the drive holding the cache. Unavailable counters shouldn't block startup.
pub(super) fn ready_for_preload(previous: Option<(i64, i64)>, sample: Option<(i64, i64)>) -> bool {
    let load = previous.zip(sample).and_then(|(a, b)| busy(a, b));
    TRANSFERS.load(Ordering::Relaxed) == 0
        && !matches!(load, Some(80..))
        && crate::platform::sys::background_work_ok()
}

pub(crate) struct Transfer;
impl Transfer {
    pub(crate) fn begin() -> Self {
        TRANSFERS.fetch_add(1, Ordering::Relaxed);
        Self
    }
}
impl Drop for Transfer {
    fn drop(&mut self) {
        TRANSFERS.fetch_sub(1, Ordering::Relaxed);
    }
}

#[derive(Default, Debug)]
pub(super) struct Gate {
    next: Option<Instant>,
    remaining: usize,
    sampled: Option<Instant>,
    counters: Option<(i64, i64)>,
    load: Option<u64>,
}
#[derive(Debug)]
pub(super) struct Pacer {
    pub disk: String,
    pub identity: String,
    pub external: bool,
    pub root: PathBuf,
    pub gate: Arc<Mutex<Gate>>,
    pub speed: IndexSpeed,
}
fn busy((old, idle): (i64, i64), (now, rest): (i64, i64)) -> Option<u64> {
    let elapsed = u64::try_from(now.checked_sub(old)?).ok()?;
    let free = u64::try_from(rest.checked_sub(idle)?).ok()?;
    Some(100_u64.saturating_sub(free.saturating_mul(100).checked_div(elapsed)?))
}
fn interval(speed: IndexSpeed, load: Option<u64>, transfer: bool) -> Duration {
    let ms = match load {
        _ if speed == IndexSpeed::Fast => 0,
        Some(95..) => 1000,
        Some(80..) => 500,
        Some(55..) => 64,
        Some(30..) | None => 16,
        Some(15..) => 8,
        _ => 4,
    };
    let ms = if transfer && speed != IndexSpeed::Fast {
        ms.max(250)
    } else {
        ms
    };
    Duration::from_millis(if speed == IndexSpeed::Quiet {
        (ms * 2).max(12)
    } else {
        ms
    })
}
fn folder_batch(speed: IndexSpeed, load: Option<u64>, transfer: bool) -> usize {
    // A slot is one folder or 64 additional entries. Never accumulate
    // unused slots across samples, drive partitions or file transfers.
    match load {
        _ if transfer || speed == IndexSpeed::Quiet => 1,
        Some(80..) => 1,
        Some(55..) => 2,
        Some(30..) => 6,
        None => 16,
        Some(15..) => 32,
        _ => 256,
    }
}

fn smooth(previous: Option<u64>, sample: Option<u64>) -> Option<u64> {
    // React immediately to contention, resume gradually once the disk recovers.
    sample.map(|now| previous.map_or(now, |old| now.max(u64::midpoint(old, now))))
}

impl iris_core::index::VolumePacer for Pacer {
    fn busy(&self) -> bool {
        let gate = self.gate.lock();
        TRANSFERS.load(Ordering::Relaxed) != 0
            || (matches!(gate.load, Some(80..))
                && gate
                    .sampled
                    .is_some_and(|t| t.elapsed() < Duration::from_secs(2)))
    }
    fn prefetch(&self) -> bool {
        !self.external && !self.busy()
    }
    fn wait_folder(&self, cancel: &AtomicBool) {
        self.wait_slot(cancel, true);
    }
    fn still_mounted(&self) -> bool {
        crate::platform::sys::index_volume(&self.root).is_some_and(|(id, _, _)| id == self.identity)
    }
    fn wait(&self, cancel: &AtomicBool) {
        self.wait_slot(cancel, false);
    }
}
impl Pacer {
    fn wait_slot(&self, cancel: &AtomicBool, folder: bool) {
        if self.speed == IndexSpeed::Fast {
            return;
        }
        while !cancel.load(Ordering::Relaxed) {
            let delay = {
                let mut gate = self.gate.lock();
                if gate
                    .sampled
                    .is_none_or(|last| last.elapsed() >= Duration::from_secs(1))
                {
                    let next = crate::platform::sys::index_disk_times(&self.disk, &self.root);
                    gate.load = smooth(
                        gate.load,
                        gate.counters.zip(next).and_then(|(a, b)| busy(a, b)),
                    );
                    gate.remaining = 0;
                    gate.counters = next;
                    gate.sampled = Some(Instant::now());
                }
                let now = Instant::now();
                let transfer = TRANSFERS.load(Ordering::Relaxed) > 0;
                if folder && !transfer && gate.remaining > 0 {
                    gate.remaining -= 1;
                    return;
                }
                if let Some(next) = gate.next
                    && next > now
                {
                    drop(gate);
                    next - now
                } else {
                    gate.remaining = if folder {
                        folder_batch(self.speed, gate.load, transfer) - 1
                    } else {
                        0
                    };
                    let wait = interval(self.speed, gate.load, transfer);
                    gate.next = Some(now + wait);
                    drop(gate);
                    return;
                }
            };
            std::thread::sleep(delay.min(Duration::from_millis(20)));
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn index_directory_slots_back_off_and_recover_gradually() {
        assert_eq!(folder_batch(IndexSpeed::Quiet, Some(0), false), 1);
        assert!(interval(IndexSpeed::Auto, Some(80), false) >= Duration::from_millis(500));
        assert!(interval(IndexSpeed::Auto, Some(95), false) >= Duration::from_secs(1));
        assert_eq!(smooth(Some(10), Some(98)), Some(98));
        assert_eq!(smooth(Some(98), Some(10)), Some(54));
        assert_eq!(smooth(Some(98), None), None);
        for load in 0..=100 {
            let batch = folder_batch(IndexSpeed::Auto, Some(load), false);
            assert!(batch >= folder_batch(IndexSpeed::Quiet, Some(load), false));
            assert_eq!(folder_batch(IndexSpeed::Auto, Some(load), true), 1);
            if load >= 80 {
                assert_eq!(batch, 1);
            }
        }
    }
    #[test]
    fn index_pacing_handles_reset_contention_and_speed() {
        assert_eq!(busy((100, 50), (200, 70)), Some(80));
        assert_eq!(busy((100, 50), (100, 51)), None);
        assert_eq!(busy((100, 50), (80, 20)), None);
        let auto = |n| interval(IndexSpeed::Auto, Some(n), false);
        assert!(auto(20) < auto(30) && auto(30) < auto(55) && auto(55) < auto(80));
        assert!(interval(IndexSpeed::Quiet, Some(0), false) > auto(0));
        assert!(auto(95) > auto(80));
        for busy in 0..=100 {
            assert!(interval(IndexSpeed::Auto, Some(busy), true) >= auto(busy));
        }
        assert!(interval(IndexSpeed::Auto, Some(0), true) > auto(55));
        assert_eq!(interval(IndexSpeed::Fast, Some(100), true), Duration::ZERO);
    }
}
