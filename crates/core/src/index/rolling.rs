//! Volatile totals for the list's recently requested, fully indexed rows.
//! Keep only the first state of a changed name until a reader needs the new
//! snapshot. No filesystem access or index traversal on the journal writer.

use parking_lot::{Mutex, MutexGuard};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, Weak};

use super::{FLAG_DIR, FLAG_LINK, Index, Overlay, SEEN_LINK, Seen, eq_ignore_case};
use crate::dirsize::DirSize;
use crate::path::{key, key_within};

const MAX_ROWS: usize = 8192;
const MAX_CHANGES: usize = 8192;

#[derive(Debug, Default)]
pub(super) struct Rolling(OnceLock<Mutex<Rows>>);

// A COW writer must never change a reader's totals. A cold miss is safe.
impl Clone for Rolling {
    fn clone(&self) -> Self {
        Self::default()
    }
}

#[derive(Debug, Default)]
pub(crate) struct Rows {
    base: Weak<Index>,
    excluded: Vec<PathBuf>,
    excluded_keys: Vec<String>,
    totals: BTreeMap<String, DirSize>,
    pending: HashMap<PathBuf, Previous>,
    lookup: FileLookup,
}

#[derive(Clone, Copy, Debug)]
enum Previous {
    Base,
    Missing,
    Seen(Seen),
}

impl Rolling {
    pub(super) fn reset(&mut self) {
        self.0.take();
    }

    pub(super) fn changing(&mut self, path: &Path, seen: Option<Seen>, removed: bool) {
        let Some(state) = self.0.get_mut() else {
            return;
        };
        let state = state.get_mut();
        if state.totals.is_empty() || state.pending.contains_key(path) {
            return;
        }
        if state.pending.len() >= MAX_CHANGES {
            self.reset();
            return;
        }
        let before = match seen {
            Some(s) => Previous::Seen(s),
            None if removed => Previous::Missing,
            None => Previous::Base,
        };
        state.pending.insert(path.to_path_buf(), before);
    }
}

impl Overlay {
    pub(crate) fn rolling_sizes(
        &self,
        index: &Arc<Index>,
        excluded: &[PathBuf],
        cancel: &AtomicBool,
    ) -> Option<MutexGuard<'_, Rows>> {
        let mut rows = self.rolling.0.get_or_init(Mutex::default).lock();
        if rows.base.as_ptr() != Arc::as_ptr(index) || rows.excluded != excluded {
            *rows = Rows {
                base: Arc::downgrade(index),
                excluded: excluded.to_vec(),
                excluded_keys: excluded.iter().map(|p| key(p)).collect(),
                ..Rows::default()
            };
        }
        if !rows.pending.is_empty() && !rows.apply(index, self, cancel) {
            rows.totals.clear();
            return None;
        }
        Some(rows)
    }
}

#[derive(Default)]
struct Delta {
    bytes: i128,
    files: i128,
}

impl Rows {
    pub(crate) fn get(&self, path: &Path) -> Option<DirSize> {
        self.totals.get(&key(path)).copied()
    }

    pub(crate) fn insert(&mut self, path: &Path, size: DirSize) {
        if self.totals.len() >= MAX_ROWS {
            self.totals.pop_first();
        }
        self.totals.insert(key(path), size);
    }

    // Directory moves, replacements, aliases and links need the normal indexed
    // tree reconciliation. Discard only the affected branch and its ancestors.
    fn invalidate(&mut self, path: &str) {
        for p in Path::new(path).ancestors().filter_map(Path::to_str) {
            self.totals.remove(p);
        }
        let prefix = format!("{path}{}", std::path::MAIN_SEPARATOR);
        let gone: Vec<_> = self
            .totals
            .range(prefix.clone()..)
            .take_while(|(k, _)| k.starts_with(&prefix))
            .map(|(k, _)| k.clone())
            .collect();
        for k in gone {
            self.totals.remove(&k);
        }
    }

    fn apply(&mut self, index: &Index, overlay: &Overlay, cancel: &AtomicBool) -> bool {
        let mut batch = HashMap::<String, Delta>::new();
        let mut changes: Vec<_> = std::mem::take(&mut self.pending).into_iter().collect();
        // One base directory lookup for adjacent edits, including bulk imports.
        changes.sort_unstable_by(|a, b| a.0.parent().cmp(&b.0.parent()));
        for (path, previous) in changes {
            if self.totals.is_empty() {
                break;
            }
            if cancel.load(Ordering::Relaxed) {
                return false;
            }
            let folded = key(&path);
            if self.excluded_keys.iter().any(|p| key_within(&folded, p)) {
                continue;
            }
            let Some(parent) = Path::new(&folded).parent() else {
                self.invalidate(&folded);
                continue;
            };
            if !parent
                .ancestors()
                .filter_map(Path::to_str)
                .any(|p| self.totals.contains_key(p))
                && !self.totals.contains_key(&folded)
                && !self.has_descendant(&folded)
            {
                continue;
            }
            let after = overlay.seen(&path);
            if after.is_some_and(|s| s.is_dir || s.attrs & SEEN_LINK != 0)
                || matches!(previous, Previous::Seen(s) if s.is_dir || s.attrs & SEEN_LINK != 0)
                || overlay.has_size_alias(&path)
                || path.parent().is_some_and(|p| overlay.is_removed(p))
            {
                self.invalidate(&folded);
                continue;
            }
            let old = match previous {
                Previous::Seen(s) => Some(s.size),
                Previous::Missing => None,
                Previous::Base => {
                    let Ok(size) = self.lookup.file(index, &path, cancel) else {
                        self.invalidate(&folded);
                        continue;
                    };
                    size
                }
            };
            let new = after.map(|s| s.size);
            if old == new {
                continue;
            }
            let delta = batch
                .entry(parent.to_string_lossy().into_owned())
                .or_default();
            delta.bytes +=
                i128::from(new.unwrap_or_default()) - i128::from(old.unwrap_or_default());
            delta.files += i128::from(new.is_some()) - i128::from(old.is_some());
        }
        for (parent, delta) in batch {
            for p in Path::new(&parent).ancestors().filter_map(Path::to_str) {
                if let Some(row) = self.totals.get_mut(p) {
                    if let (Ok(bytes), Ok(files)) = (
                        u64::try_from(i128::from(row.bytes) + delta.bytes),
                        u64::try_from(i128::from(row.files) + delta.files),
                    ) {
                        row.bytes = bytes;
                        row.files = files;
                    } else {
                        self.totals.remove(p);
                    }
                }
            }
        }
        !cancel.load(Ordering::Relaxed)
    }

    fn has_descendant(&self, path: &str) -> bool {
        let prefix = format!("{path}{}", std::path::MAIN_SEPARATOR);
        self.totals
            .range(prefix.clone()..)
            .next()
            .is_some_and(|(k, _)| k.starts_with(&prefix))
    }
}

// First edit of a base file needs its previous logical size. Keep one hot
// directory's sorted (folded name hash, node id) pairs. Verify collisions by
// name. Later edits use the previous overlay value directly.
#[derive(Default, Debug)]
struct FileLookup {
    parent: PathBuf,
    id: Option<u32>,
    by_name: Vec<(u32, u32)>,
}

fn name_hash(name: &str) -> u32 {
    let hash = crate::hash::fnv1a(name.to_lowercase().as_bytes());
    let [a, b, c, d, _, _, _, _] = hash.to_le_bytes();
    u32::from_le_bytes([a, b, c, d])
}

impl FileLookup {
    // An error requires normal reconciliation. Ok(None) means a new file.
    fn file(&mut self, index: &Index, path: &Path, cancel: &AtomicBool) -> Result<Option<u64>, ()> {
        let children = index.children.as_ref().ok_or(())?;
        let parent = path.parent().ok_or(())?;
        if self.parent != parent {
            self.parent = parent.to_path_buf();
            self.id = index.resolve(parent, cancel);
            self.by_name.clear();
            let ids = children.of_folder(self.id.ok_or(())?);
            if ids.len() > 262_144 {
                self.id = None;
                return Err(());
            }
            if ids.len() >= 256 {
                for &id in ids {
                    if cancel.load(Ordering::Relaxed) {
                        self.parent.clear();
                        return Err(());
                    }
                    self.by_name
                        .push((name_hash(index.name(&index.nodes[id as usize])), id));
                }
                self.by_name.sort_unstable();
            }
        }
        let name = path.file_name().and_then(|n| n.to_str()).ok_or(())?;
        let matches = |id: u32| eq_ignore_case(index.name(&index.nodes[id as usize]), name);
        let id = if self.by_name.is_empty() {
            children
                .of_folder(self.id.ok_or(())?)
                .iter()
                .copied()
                .find(|&id| matches(id))
        } else {
            let hash = name_hash(name);
            let start = self.by_name.partition_point(|&(h, _)| h < hash);
            self.by_name[start..]
                .iter()
                .take_while(|(h, _)| *h == hash)
                .find_map(|&(_, id)| matches(id).then_some(id))
        };
        let Some(id) = id else { return Ok(None) };
        let i = id as usize;
        if index.nodes[i].flags() & (FLAG_DIR | FLAG_LINK) != 0 {
            return Err(());
        }
        Ok(Some(index.sizes().get(i)))
    }
}
