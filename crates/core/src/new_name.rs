//! Short-lived names shared across windows. Filesystem creation must still be exclusive.
use crate::Entry;
use parking_lot::Mutex;
use std::collections::HashSet;
use std::path::Path;
use std::sync::{Arc, LazyLock};

static IN_FLIGHT: LazyLock<Mutex<HashSet<(String, String)>>> = LazyLock::new(Mutex::default);

/// A name held until the caller publishes the creation result or abandons it.
#[derive(Debug)]
pub struct Reservation {
    key: (String, String),
    stem: String,
    suffix: String,
    name: String,
    number: u32,
    listing: Option<Arc<Vec<Entry>>>,
    // Only keep names with the requested prefix, sharing the entry's sort key.
    occupied: HashSet<Arc<str>>,
}

impl Reservation {
    /// Pick the first free name using the listing and all outstanding requests.
    /// The suffix includes the dot when present.
    pub fn acquire(parent: &Path, stem: &str, suffix: &str, entries: &[Entry]) -> Option<Self> {
        let mut slot = Self {
            key: (crate::path::key(parent), String::new()),
            stem: stem.into(),
            suffix: suffix.into(),
            name: String::new(),
            number: 0,
            listing: None,
            occupied: HashSet::new(),
        };
        slot.remember(entries);
        slot.claim_next().then_some(slot)
    }

    fn remember(&mut self, entries: &[Entry]) {
        let prefix = self.stem.to_lowercase();
        self.occupied.extend(
            entries
                .iter()
                .filter(|entry| entry.sort_key.starts_with(&prefix))
                .map(|entry| Arc::clone(&entry.sort_key)),
        );
    }

    /// Keep large directory scans off the UI thread. The provisional
    /// reservation still prevents two panes from claiming the same leaf.
    pub fn from_listing(
        parent: &Path,
        stem: &str,
        suffix: &str,
        entries: &Arc<Vec<Entry>>,
    ) -> Option<Self> {
        if entries.len() < 4096 {
            return Self::acquire(parent, stem, suffix, entries);
        }
        let mut slot = Self::acquire(parent, stem, suffix, &[])?;
        slot.listing = Some(Arc::clone(entries));
        Some(slot)
    }

    /// Finish a deferred listing lookup in the file-operation worker.
    pub fn prepare(&mut self) -> bool {
        let Some(entries) = self.listing.take() else {
            return true;
        };
        self.remember(&entries);
        !self.occupied.contains(self.key.1.as_str()) || self.claim_next()
    }

    /// The current leaf, preserving spelling.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// After an exclusive create reports a collision, advance without nesting suffixes.
    pub fn advance(&mut self) -> bool {
        self.claim_next()
    }

    fn claim_next(&mut self) -> bool {
        while self.number < 100_000 {
            self.number += 1;
            let name = if self.number == 1 {
                format!("{}{}", self.stem, self.suffix)
            } else {
                format!("{} ({}){}", self.stem, self.number, self.suffix)
            };
            let key = name.to_lowercase();
            if self.occupied.contains(key.as_str()) {
                continue;
            }
            let candidate = (self.key.0.clone(), key);
            let mut held = IN_FLIGHT.lock();
            if held.insert(candidate.clone()) {
                if !self.key.1.is_empty() {
                    held.remove(&self.key);
                }
                drop(held);
                self.key = candidate;
                self.name = name;
                return true;
            }
        }
        false
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if !self.key.1.is_empty() {
            IN_FLIGHT.lock().remove(&self.key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_shared_only_within_the_same_directory_and_released_on_drop() {
        let dir = Path::new("reservation-test");
        let first = Reservation::acquire(dir, "Draft", ".txt", &[]).unwrap();
        let mut second = Reservation::acquire(dir, "draft.txt", "", &[]).unwrap();
        assert_eq!(second.name(), "draft.txt (2)");
        assert_eq!(
            Reservation::acquire(Path::new("other"), "Draft", ".txt", &[])
                .unwrap()
                .name(),
            "Draft.txt"
        );
        assert!(second.advance());
        assert_eq!(second.name(), "draft.txt (3)");
        drop(first);
        assert_eq!(
            Reservation::acquire(dir, "Draft", ".txt", &[])
                .unwrap()
                .name(),
            "Draft.txt"
        );
    }

    #[test]
    fn collision_skips_all_listed_numbers_even_after_deferred_lookup() {
        for size in [0, 4096] {
            let mut items = vec![Entry::new("other", crate::EntryKind::File, 0, None, 0); size];
            items.extend((2..=600).map(|n| {
                Entry::new(
                    format!("DRAFT ({n}).TXT"),
                    crate::EntryKind::Dir,
                    0,
                    None,
                    0,
                )
            }));
            let mut slot = Reservation::from_listing(
                Path::new("many-collisions"),
                "Draft",
                ".txt",
                &Arc::new(items),
            )
            .unwrap();
            assert!(slot.prepare());
            assert_eq!(slot.name(), "Draft.txt");
            assert!(slot.advance());
            assert_eq!(slot.name(), "Draft (601).txt");
        }
    }

    #[test]
    fn large_listings_are_resolved_off_the_ui_thread() {
        let entry = |name: &str| Entry::new(name, crate::EntryKind::File, 0, None, 0);
        let mut items = vec![entry("other"); 4096];
        items.extend([entry("DRAFT.txt"), entry("draft (2).txt")]);
        let items = Arc::new(items);
        let mut slot =
            Reservation::from_listing(Path::new("large"), "Draft", ".txt", &items).unwrap();
        assert_eq!(slot.name(), "Draft.txt");
        assert!(slot.prepare());
        assert_eq!(slot.name(), "Draft (3).txt");
        assert_eq!(Arc::strong_count(&items), 1);
    }

    #[test]
    fn concurrent_creates_reserve_distinct_names_before_the_extension() {
        let mut names = std::thread::scope(|scope| {
            let jobs: Vec<_> = (0..12)
                .map(|_| {
                    scope.spawn(|| {
                        Reservation::acquire(Path::new("parallel"), "Report", ".txt", &[]).unwrap()
                    })
                })
                .collect();
            jobs.into_iter()
                .map(|job| job.join().unwrap())
                .collect::<Vec<_>>()
        });
        names.sort_by_key(|r| r.number);
        assert_eq!(names[0].name(), "Report.txt");
        for (ix, r) in names.iter().enumerate().skip(1) {
            assert_eq!(r.name(), format!("Report ({}).txt", ix + 1));
        }
    }
}
