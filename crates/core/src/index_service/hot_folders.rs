//! Observed live index changes, grouped by their immediate containing folder.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::PathBuf,
    sync::Arc,
    time::Instant,
};

use parking_lot::Mutex;

const HOUR: u64 = 3600;
const THRESHOLD: u64 = 200;

/// A rolling hour of activity, shared by the local and network index listeners.
/// Scan results and journal backlog are not live change notifications.
pub struct FolderActivity {
    started: Instant,
    window: Mutex<ActivityWindow>,
}

impl Default for FolderActivity {
    fn default() -> Self {
        Self {
            started: Instant::now(),
            window: Mutex::default(),
        }
    }
}

impl FolderActivity {
    pub(super) fn record(&self, folders: HashMap<PathBuf, u64>) {
        if !folders.is_empty() {
            let mut window = self.window.lock();
            window.record(self.started.elapsed().as_secs(), folders);
        }
    }

    /// Folders with more than 200 changes in the last 3600 seconds, busiest first.
    pub fn frequent(&self) -> Vec<(PathBuf, u64)> {
        let mut rows = {
            let mut window = self.window.lock();
            window.expire(self.started.elapsed().as_secs());
            window
                .frequent
                .iter()
                .map(|key| window.totals[key].clone())
                .collect::<Vec<_>>()
        };
        rows.sort_unstable_by(|(a, n), (b, m)| m.cmp(n).then_with(|| a.cmp(b)));
        rows
    }
}

// A busy folder needs one entry per active second, regardless of the number of files
// changed in that second. Idle folders disappear with their last bucket.
#[derive(Default)]
struct ActivityWindow {
    seconds: VecDeque<(u64, HashMap<Arc<str>, u64>)>,
    totals: HashMap<Arc<str>, (PathBuf, u64)>,
    frequent: HashSet<Arc<str>>,
}

impl ActivityWindow {
    fn expire(&mut self, now: u64) {
        while let Some((_, expired)) = self
            .seconds
            .pop_front_if(|(at, _)| now.saturating_sub(*at) >= HOUR)
        {
            for (key, count) in expired {
                let Some((_, total)) = self.totals.get_mut(&key) else {
                    continue;
                };
                *total -= count;
                if *total <= THRESHOLD {
                    self.frequent.remove(&key);
                }
                if *total == 0 {
                    self.totals.remove(&key);
                }
            }
        }
    }

    fn record(&mut self, now: u64, folders: HashMap<PathBuf, u64>) {
        self.expire(now);
        if self.seconds.back().is_none_or(|(at, _)| *at != now) {
            self.seconds.push_back((now, HashMap::new()));
        }
        let Some((_, bucket)) = self.seconds.back_mut() else {
            return;
        };
        for (path, count) in folders {
            let normalized = crate::path::key(&path);
            let key = self.totals.get_key_value(normalized.as_str()).map_or_else(
                || Arc::<str>::from(normalized.as_str()),
                |(key, _)| Arc::clone(key),
            );
            let (_, total) = self.totals.entry(Arc::clone(&key)).or_insert((path, 0));
            *total += count;
            if *total > THRESHOLD {
                self.frequent.insert(Arc::clone(&key));
            }
            *bucket.entry(key).or_default() += count;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_threshold_sorting_and_sliding_expiry() {
        let activity = FolderActivity::default();
        let first = PathBuf::from(r"C:\Build");
        let second = PathBuf::from(r"C:\Tmp");
        let batch = |path: &PathBuf, count| HashMap::from([(path.clone(), count)]);
        activity.window.lock().record(0, batch(&first, 200));
        assert!(activity.frequent().is_empty());
        activity
            .window
            .lock()
            .record(1, batch(&PathBuf::from(r"c:\BUILD"), 1));
        activity.window.lock().record(2, batch(&second, 320));
        assert_eq!(activity.frequent(), [(second.clone(), 320), (first, 201)]);
        activity.window.lock().expire(HOUR);
        assert_eq!(activity.frequent(), [(second, 320)]);
        activity.window.lock().expire(HOUR + 2);
        assert!(activity.frequent().is_empty());
        assert!(activity.window.lock().totals.is_empty());
    }
}
