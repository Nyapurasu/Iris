//! Bounded per-directory event rates for the real-time index.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const BUCKET: Duration = Duration::from_secs(10);
const HOT: u16 = 256;
const MAX_DIRS: usize = 4096;

/// Automatic exclusions are opt-in. Paths use Windows case/separator-insensitive matching.
#[derive(Clone, Default)]
pub struct AutoExclusion {
    /// Critical locations. Their ancestors cannot be excluded either.
    pub protected: Vec<PathBuf>,
    /// User exceptions. Both descendants and ancestors must stay eligible for indexing.
    pub allowed: Vec<PathBuf>,
}

#[derive(Default)]
struct Rate {
    epoch: u64,
    previous: u16,
    current: u16,
}

pub(super) struct HotFolders {
    started: Instant,
    rates: HashMap<String, Rate>,
    protected: Vec<String>,
    allowed: Vec<String>,
    detected: Vec<PathBuf>,
    blocked: Vec<String>,
    pruned_epoch: Option<u64>,
}

impl HotFolders {
    pub(super) fn new(options: &AutoExclusion) -> Self {
        Self {
            started: Instant::now(),
            rates: HashMap::new(),
            protected: options
                .protected
                .iter()
                .map(|p| crate::path::key(p))
                .collect(),
            allowed: options
                .allowed
                .iter()
                .map(|p| crate::path::key(p))
                .collect(),
            detected: Vec::new(),
            blocked: Vec::new(),
            pruned_epoch: None,
        }
    }

    // Normal events belong to their immediate containing folder and its parent. The first
    // eligible level reaching the threshold wins. Use two consecutive 10-second buckets
    // so a single burst, even a large one, cannot exclude a directory.
    pub(super) fn record(&mut self, path: &Path, now: Instant) -> bool {
        use crate::path::{key, key_within};
        let Some(dir) = path.parent() else {
            return false;
        };
        let epoch = now.saturating_duration_since(self.started).as_secs() / BUCKET.as_secs();
        let dir_key = key(dir);
        if self.blocked.iter().any(|p| key_within(&dir_key, p)) {
            return false;
        }
        for dir in dir.ancestors().take(2) {
            // Never automatically exclude a drive/share root or its first two levels.
            if dir
                .parent()
                .and_then(Path::parent)
                .and_then(Path::file_name)
                .is_none()
            {
                break;
            }
            let key = key(dir);
            if self.protected.iter().any(|p| key_within(p, &key))
                || self
                    .allowed
                    .iter()
                    .any(|p| key_within(p, &key) || key_within(&key, p))
                || self.blocked.iter().any(|p| key_within(p, &key))
            {
                continue;
            }
            if self.rates.len() >= MAX_DIRS && !self.rates.contains_key(&key) {
                if self.pruned_epoch != Some(epoch) {
                    self.rates.retain(|_, r| epoch.saturating_sub(r.epoch) < 2);
                    self.pruned_epoch = Some(epoch);
                }
                if self.rates.len() >= MAX_DIRS {
                    continue;
                }
            }
            let rate = self.rates.entry(key.clone()).or_default();
            if rate.epoch != epoch {
                rate.previous = if epoch == rate.epoch + 1 {
                    rate.current
                } else {
                    0
                };
                rate.current = 0;
                rate.epoch = epoch;
            }
            rate.current = rate.current.saturating_add(1);
            if rate.previous >= HOT && rate.current >= HOT {
                self.rates.remove(&key);
                self.blocked.push(key);
                self.detected.push(dir.to_path_buf());
                return true;
            }
        }
        false
    }

    pub(super) fn take(&mut self) -> Vec<PathBuf> {
        std::mem::take(&mut self.detected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requires_sustained_churn_across_adjacent_buckets() {
        let mut hot = HotFolders::new(&AutoExclusion::default());
        let start = hot.started;
        let path = Path::new(r"C:\Projects\app\target\build.tmp");
        for _ in 0..HOT * 2 {
            assert!(!hot.record(path, start));
        }
        for _ in 1..HOT {
            assert!(!hot.record(path, start + BUCKET));
        }
        assert!(hot.record(path, start + BUCKET));
        assert_eq!(hot.take(), [path.parent().unwrap()]);
    }

    #[test]
    fn protects_shallow_and_critical_folders_and_exceptions() {
        let mut hot = HotFolders::new(&AutoExclusion {
            protected: vec![PathBuf::from(r"C:\Profiles\dept\me\Documents")],
            allowed: vec![PathBuf::from(r"c:\PROJECTS\app\target")],
        });
        let start = hot.started;
        for name in [
            r"C:\build.tmp",
            r"C:\Users\build.tmp",
            r"C:\Profiles\dept\me\build.tmp",
            r"C:\Profiles\dept\me\Documents\build.tmp",
            r"C:\Projects\app\target\release\build.tmp",
        ] {
            for delta in [Duration::ZERO, BUCKET] {
                for _ in 0..HOT {
                    assert!(!hot.record(Path::new(name), start + delta));
                }
            }
        }
        assert!(hot.take().is_empty());
    }
}
