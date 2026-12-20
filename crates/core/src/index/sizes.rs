//! Folder sizes summed from the index instead of walking the disk, with the overlay applied.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use super::{
    FLAG_DIR, FLAG_LINK, FLAG_PRUNED, Index, NO_PARENT, Overlay, SKIPPED_UNKNOWN, SKIPPED_WORDS,
    rel_components,
};
use crate::dirsize::DirSize;

/// One immutable base total per non-empty folder, allocated only when sizes are requested.
/// Concurrent readers can finish the same clean subtree: they always publish identical values.
/// The count is the publication flag (a folder cannot contain u32::MAX indexed files).
#[derive(Debug)]
pub(super) struct FolderTotals {
    bytes: Box<[AtomicU64]>,
    files: Box<[AtomicU32]>,
}

impl FolderTotals {
    pub(super) fn new(count: usize) -> Self {
        Self {
            bytes: (0..count).map(|_| AtomicU64::new(0)).collect(),
            files: (0..count).map(|_| AtomicU32::new(u32::MAX)).collect(),
        }
    }

    fn get(&self, at: usize) -> Option<DirSize> {
        let files = self.files[at].load(Ordering::Acquire);
        (files != u32::MAX).then(|| DirSize {
            bytes: self.bytes[at].load(Ordering::Relaxed),
            files: u64::from(files),
            partial: false,
        })
    }

    fn publish(&self, at: usize, size: DirSize) {
        self.bytes[at].store(size.bytes, Ordering::Relaxed);
        self.files[at].store(
            u32::try_from(size.files).unwrap_or(u32::MAX),
            Ordering::Release,
        );
    }
}

/// A folder's contribution is the difference in its row's counters on entry and exit.
struct Start {
    at: usize,
    size: DirSize,
    skipped: usize,
}

/// One subfolder's size from [`Index::child_dir_sizes`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IndexedDirSize {
    /// Folder name as indexed.
    pub name: String,
    /// Files below it that the index knows of (changes since the build applied).
    pub size: crate::dirsize::DirSize,
    /// The same with categories, space on disk and folders, from [`Index::usage_below`] only.
    pub usage: crate::dirsize::Usage,
    /// Folders below it whose contents aren't indexed; walk them and add.
    pub unindexed: Vec<PathBuf>,
    /// Folders below it whose contents the index skips (build folders, exclusions) but counted
    /// when it was built from a whole-volume listing, with what they held then (space on disk for
    /// [`SKIPPED_CLUSTER`]-byte clusters). Not in `size` or `usage`: add them, or walk the ones
    /// changed since ([`crate::index_service::IndexService::usage_below`] does).
    ///
    /// [`SKIPPED_CLUSTER`]: super::SKIPPED_CLUSTER
    pub skipped: Vec<(PathBuf, crate::dirsize::Usage)>,
}

impl Index {
    /// Sizes of the subfolders of `dir`, summed from the index with `overlay` applied (see the
    /// module docs). Folders inside that the index has no contents for come back in
    /// [`IndexedDirSize::unindexed`]: walk those and add them for the same total as a full walk.
    /// The ones it counted from a listing come back in [`IndexedDirSize::skipped`] instead.
    /// `None` if the index doesn't have `dir`'s contents or `cancel` was set.
    ///
    /// Relies on parents being added before their children, which both build paths do.
    pub fn child_dir_sizes(
        &self,
        dir: &Path,
        overlay: &Overlay,
        cancel: &AtomicBool,
    ) -> Option<Vec<IndexedDirSize>> {
        self.sum_below(dir, overlay, None, cancel, &|_| true, &[])
            .map(|(_, children)| children)
    }

    pub(crate) fn requested_sizes(
        &self,
        dir: &Path,
        overlay: &Overlay,
        cancel: &AtomicBool,
        wanted: &dyn Fn(&str) -> bool,
    ) -> Option<Vec<IndexedDirSize>> {
        self.sum_below(dir, overlay, None, cancel, wanted, &[])
            .map(|(_, children)| children)
    }

    /// Exclusions are synthetic tombstones for this query only, including over
    /// overlay additions. This also bypasses cached base totals on the way down.
    pub(crate) fn filtered_sizes(
        &self,
        dir: &Path,
        overlay: &Overlay,
        cancel: &AtomicBool,
        wanted: &dyn Fn(&str) -> bool,
        exclude: &[PathBuf],
    ) -> Option<Vec<IndexedDirSize>> {
        if exclude.is_empty() {
            return self.requested_sizes(dir, overlay, cancel, wanted);
        }
        self.sum_below(dir, overlay, None, cancel, wanted, exclude)
            .map(|(_, children)| children)
    }

    /// Everything below `dir` counted as [`crate::dirsize::usage`] counts a walk: the files
    /// directly in it and the folder count in the first value, each subfolder's
    /// [`IndexedDirSize::usage`] (categories, and space on disk for clusters of `cluster` bytes)
    /// in the second. Index entries carry no cloud state, so a cloud file that isn't on this
    /// device counts its rounded size on disk. Same `None` and unindexed folders as
    /// [`Self::child_dir_sizes`].
    pub fn usage_below(
        &self,
        dir: &Path,
        overlay: &Overlay,
        cluster: u64,
        cancel: &AtomicBool,
    ) -> Option<(crate::dirsize::Usage, Vec<IndexedDirSize>)> {
        self.sum_below(dir, overlay, Some(cluster), cancel, &|_| true, &[])
    }

    /// One pass for [`Self::child_dir_sizes`] (`detail` `None`: sizes and counts only, as fast as
    /// before) and [`Self::usage_below`] (`detail`: the cluster size; categories and space on
    /// disk too, and the files directly in `dir`).
    fn sum_below(
        &self,
        dir: &Path,
        overlay: &Overlay,
        detail: Option<u64>,
        cancel: &AtomicBool,
        wanted: &dyn Fn(&str) -> bool,
        exclude: &[PathBuf],
    ) -> Option<(crate::dirsize::Usage, Vec<IndexedDirSize>)> {
        let mut direct = crate::dirsize::Usage::default();
        if cancel.load(Ordering::Relaxed)
            || overlay.is_removed(dir)
            || dir.ancestors().any(|p| {
                overlay
                    .seen(p)
                    .is_some_and(|s| !s.is_dir || s.blocked() || s.incomplete())
            })
        {
            return None;
        }
        let target = self.resolve(dir, cancel)?;
        // A failed refresh may have retained searchable descendants from an older walk.
        let mut cur = target;
        while cur != NO_PARENT {
            if self.attrs[cur as usize] & super::INCOMPLETE != 0 {
                return None;
            }
            cur = self.nodes[cur as usize].parent();
        }
        let mut trie = OverlayTrie::new(dir, overlay, wanted, cancel, exclude)?;
        let mut out: Vec<IndexedDirSize> = Vec::new();
        let sizes = self.sizes();
        self.visit_size_nodes(
            target,
            cancel,
            detail.is_none(),
            &mut out,
            |id, mut slot, trie_parent, out| {
                let i = id as usize;
                let node = &self.nodes[i];
                let flags = node.flags();
                if flags & FLAG_LINK != 0 {
                    return None;
                }
                if node.parent() == target
                    && detail.is_none()
                    && (flags & FLAG_DIR == 0 || !wanted(self.name(node)))
                {
                    return None;
                }
                let change = trie_parent.and_then(|t| trie.child(t, self.name(node)));
                if change.is_some_and(|c| trie.nodes[c].replaces_base()) {
                    return None;
                }
                if flags & FLAG_DIR == 0 {
                    if change.is_some_and(|c| trie.nodes[c].added) {
                        return None;
                    }
                    let bytes = sizes.get(i);
                    let usage = if node.parent() == target {
                        &mut direct
                    } else {
                        let child = &mut out[slot as usize];
                        child.size.bytes += bytes;
                        child.size.files += 1;
                        &mut child.usage
                    };
                    if let Some(cluster) = detail {
                        count_indexed(usage, self.name(node), bytes, cluster);
                    }
                    return None;
                }
                if node.parent() == target {
                    direct.folders += u64::from(detail.is_some());
                    slot = u32::try_from(out.len()).ok()?;
                    out.push(IndexedDirSize {
                        name: change.filter(|&c| trie.nodes[c].added).map_or_else(
                            || self.name(node).to_string(),
                            |c| trie.nodes[c].name.clone(),
                        ),
                        ..IndexedDirSize::default()
                    });
                } else if detail.is_some() {
                    out[slot as usize].usage.folders += 1;
                }
                if let Some(c) = change {
                    trie.nodes[c].slot = Some(slot as usize);
                }
                if flags & FLAG_PRUNED == 0 && self.attrs[i] & super::INCOMPLETE == 0 {
                    return Some((slot, change));
                }
                // Counted while building from a listing (a skipped build folder), or walked.
                if let Some(c) = change {
                    trie.nodes[c].excluded = true;
                }
                let child = &mut out[slot as usize];
                let path = self.path_of(id);
                match self.skipped_usage(id) {
                    Some(usage) => child.skipped.push((path, usage)),
                    None => child.unindexed.push(path),
                }
                None
            },
        )?;
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        trie.add_files(detail, &mut direct, &mut out, cancel)?;
        Some((direct, out))
    }

    /// Pass the parent's output slot and overlay trie position to each node. Only folders
    /// whose contents count return a state for their children.
    #[inline]
    fn visit_size_nodes(
        &self,
        target: u32,
        cancel: &AtomicBool,
        simple: bool,
        out: &mut Vec<IndexedDirSize>,
        mut visit: impl FnMut(
            u32,
            u32,
            Option<usize>,
            &mut Vec<IndexedDirSize>,
        ) -> Option<(u32, Option<usize>)>,
    ) -> Option<()> {
        const NONE: u32 = u32::MAX;
        // For a subfolder, skip unrelated branches and keep only the current ancestry.
        if let Some(children) = &self.children
            && (simple || self.nodes[target as usize].parent() != NO_PARENT)
        {
            let totals = simple.then(|| children.totals());
            let mut stack = vec![(
                children.of_folder(target).iter(),
                NONE,
                Some(0),
                None::<Start>,
            )];
            let mut visited = 0usize;
            while let Some((items, slot, change, start)) = stack.last_mut() {
                let Some(&id) = items.next() else {
                    if let (Some(before), Some(totals)) = (start, totals) {
                        let row = &out[*slot as usize];
                        // Skipped subtrees depend on a separate change log. Never memoize them.
                        if row.skipped.len() + row.unindexed.len() == before.skipped {
                            totals.publish(
                                before.at,
                                DirSize {
                                    bytes: row.size.bytes - before.size.bytes,
                                    files: row.size.files - before.size.files,
                                    partial: false,
                                },
                            );
                        }
                    }
                    stack.pop();
                    continue;
                };
                visited += 1;
                if visited.is_multiple_of(4096) && cancel.load(Ordering::Relaxed) {
                    return None;
                }
                let Some((slot, change)) = visit(id, *slot, *change, out) else {
                    continue;
                };
                let Some(at) = children.slot(id) else {
                    continue;
                };
                // Journal changes mark just their ancestry in the trie. Reuse all clean siblings.
                let start = if let (Some(totals), None) = (totals, change) {
                    let row = &mut out[slot as usize];
                    if let Some(size) = totals.get(at) {
                        row.size += size;
                        continue;
                    }
                    Some(Start {
                        at,
                        size: row.size,
                        skipped: row.skipped.len() + row.unindexed.len(),
                    })
                } else {
                    None
                };
                stack.push((children.of_folder(id).iter(), slot, change, start));
            }
            return Some(());
        }

        // Whole volumes benefit from sequential reads. Also works before index_children().
        let first = target as usize + 1;
        let mut slots = vec![NONE; self.nodes.len() - first];
        let mut matched = HashMap::new();
        for (i, node) in self.nodes.iter().enumerate().skip(first) {
            if i.is_multiple_of(4096) && cancel.load(Ordering::Relaxed) {
                return None;
            }
            let p = node.parent();
            let (slot, change) = if p == target {
                (NONE, Some(0))
            } else if p != NO_PARENT && p > target && slots[p as usize - first] != NONE {
                (slots[p as usize - first], matched.get(&p).copied())
            } else {
                continue;
            };
            let id = u32::try_from(i).ok()?;
            if let Some((slot, change)) = visit(id, slot, change, out) {
                slots[i - first] = slot;
                if let Some(c) = change {
                    matched.insert(id, c);
                }
            }
        }
        Some(())
    }

    /// The totals of skipped folder `id` (`skipped`), if the index has them.
    pub(super) fn skipped_usage(&self, id: u32) -> Option<crate::dirsize::Usage> {
        if self.attrs.get(id as usize)? & super::INCOMPLETE != 0 {
            return None;
        }
        let k = self.skipped_ids.binary_search(&id).ok()?;
        let words = self
            .skipped
            .get(k * SKIPPED_WORDS..(k + 1) * SKIPPED_WORDS)?;
        if words[0] == SKIPPED_UNKNOWN {
            return None;
        }
        let mut usage = crate::dirsize::Usage {
            bytes: words[0],
            on_disk: words[1],
            files: words[2],
            folders: words[3],
            ..crate::dirsize::Usage::default()
        };
        usage.categories.copy_from_slice(&words[4..]);
        Some(usage)
    }
}

/// Counts a file the index knows of (`name`, `size` bytes) into `usage`, as
/// [`crate::dirsize::count_file`] counts a listed one.
fn count_indexed(usage: &mut crate::dirsize::Usage, name: &str, size: u64, cluster: u64) {
    let ext = name.rsplit_once('.').map_or_default(|(_, e)| e);
    let mut buf = [0; crate::filetype::EXT_MAX];
    let ext = crate::filetype::ext_lowercase(ext, &mut buf);
    usage.bytes += size;
    usage.on_disk += crate::dirsize::round_to_clusters(size, cluster);
    usage.files += 1;
    usage.categories[crate::dirsize::Category::of_extension(ext).index()] += size;
}

/// Overlay paths below one folder as a tree of lowercase names, to match index nodes while
/// walking the node list.
struct OverlayTrie {
    nodes: Vec<TrieNode>,
}

#[derive(Default)]
struct TrieNode {
    children: HashMap<String, usize>,
    parent: usize,
    name: String,
    slot: Option<usize>,
    added: bool,
    /// A tombstone alone must not create a new top-level folder.
    live_branch: bool,
    file: Option<u64>,
    walk: Option<Box<Path>>,
    /// Removed, a link, or already covered by a separate walk or skipped total.
    excluded: bool,
}

impl TrieNode {
    const fn replaces_base(&self) -> bool {
        self.excluded || self.file.is_some() || self.walk.is_some()
    }
}

impl OverlayTrie {
    fn new(
        dir: &Path,
        overlay: &Overlay,
        wanted: &dyn Fn(&str) -> bool,
        cancel: &AtomicBool,
        exclude: &[PathBuf],
    ) -> Option<Self> {
        let mut trie = Self {
            nodes: vec![TrieNode::default()],
        };
        let added = overlay.added.iter().map(|(p, (s, _))| (p, Some(s), false));
        let removed = overlay.removed.keys().map(|p| (p, None, false));
        let excluded = exclude.iter().map(|p| (p, None, true));
        for (i, (path, added, omit)) in added.chain(removed).chain(excluded).enumerate() {
            if i.is_multiple_of(1024) && cancel.load(Ordering::Relaxed) {
                return None;
            }
            let Some(rel) = rel_components(path, dir).filter(|r| !r.is_empty()) else {
                continue;
            };
            if !wanted(&rel[0]) {
                continue;
            }
            let mut cur = 0;
            for part in rel {
                let key = part.to_lowercase();
                cur = if let Some(&next) = trie.nodes[cur].children.get(&key) {
                    next
                } else {
                    let next = trie.nodes.len();
                    trie.nodes.push(TrieNode {
                        parent: cur,
                        name: part,
                        live_branch: added.is_some(),
                        ..TrieNode::default()
                    });
                    trie.nodes[cur].children.insert(key, next);
                    next
                };
            }
            let node = &mut trie.nodes[cur];
            if let Some(seen) = added {
                node.added = true;
                node.excluded = seen.attrs & super::SEEN_LINK != 0;
                node.file = (!seen.is_dir).then_some(seen.size);
                node.walk = (seen.incomplete() || (seen.blocked() && !node.excluded))
                    .then(|| path.clone().into_boxed_path());
                if let Some(name) = path.file_name() {
                    node.name = name.to_string_lossy().into_owned();
                }
            } else if omit || !node.added {
                // A case-only rename has both records at the same folded key.
                node.excluded = true;
            }
        }
        Some(trie)
    }

    // Parents precede children. Propagate the row assigned during the index pass down
    // each changed branch once, including folders that only exist in the overlay.
    fn add_files(
        &mut self,
        detail: Option<u64>,
        direct: &mut crate::dirsize::Usage,
        out: &mut Vec<IndexedDirSize>,
        cancel: &AtomicBool,
    ) -> Option<()> {
        for i in 1..self.nodes.len() {
            if i.is_multiple_of(1024) && cancel.load(Ordering::Relaxed) {
                return None;
            }
            let (before, rest) = self.nodes.split_at_mut(i);
            let node = &mut rest[0];
            let parent = &before[node.parent];
            node.excluded |= parent.excluded || parent.file.is_some();
            if node.excluded {
                continue;
            }
            if node.parent == 0 {
                if let Some(bytes) = node.file {
                    if let Some(cluster) = detail {
                        count_indexed(direct, &node.name, bytes, cluster);
                    }
                } else if node.slot.is_none() && node.live_branch {
                    node.slot = Some(out.len());
                    direct.folders += u64::from(detail.is_some());
                    out.push(IndexedDirSize {
                        name: std::mem::take(&mut node.name),
                        ..IndexedDirSize::default()
                    });
                }
                if let (Some(slot), Some(path)) = (node.slot, node.walk.take()) {
                    out[slot].unindexed.push(path.into_path_buf());
                    node.excluded = true;
                }
                continue;
            }
            let in_base = node.slot.is_some();
            node.slot = parent.slot;
            let Some(slot) = node.slot else { continue };
            let row = &mut out[slot];
            if let Some(bytes) = node.file {
                row.size.bytes += bytes;
                row.size.files += 1;
                if let Some(cluster) = detail {
                    count_indexed(&mut row.usage, &node.name, bytes, cluster);
                }
            } else if node.added && !in_base && detail.is_some() {
                row.usage.folders += 1;
            }
            if let Some(path) = node.walk.take() {
                row.unindexed.push(path.into_path_buf());
                node.excluded = true;
            }
        }
        Some(())
    }

    fn child(&self, parent: usize, name: &str) -> Option<usize> {
        let children = &self.nodes.get(parent)?.children;
        if children.is_empty() {
            return None;
        }
        children.get(&name.to_lowercase()).copied()
    }
}
