//! Folding the overlay into a new index ([`Index::merged`]) without walking again.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use super::storage::{NAME_CHUNK, entry_name, push_name};
use super::{
    BuildRules, FLAG_CLOUD, FLAG_DIR, FLAG_HIDDEN, FLAG_LINK, FLAG_PRUNED, Index, NAME_MAX,
    NO_PARENT, Node, Overlay, SKIPPED_WORDS, Seen, is_named_build_dir, is_skipped_dir,
    rel_components,
};

/// Output of [`Index::merged`].
pub struct Merged {
    /// The index with the changes folded in.
    pub index: Index,
    /// Recorded paths whose folder isn't in the index; they stay overlay records.
    pub unplaced: Vec<PathBuf>,
}

impl Index {
    /// A new index with `overlay` folded in, without walking or reading the MFT again: removed
    /// paths are dropped with everything below them, changed ones get their new size and time,
    /// and added ones are appended under their folder (parents stay before children). Paths
    /// whose folder isn't in the index come back in [`Merged::unplaced`] (keep them in the
    /// overlay). `None` if cancelled.
    ///
    /// The result keeps the walk time plus one second: it stays as stale as the walk for volumes
    /// that miss changes while Iris is closed, yet sorts after the index it came from, so the
    /// newer file is loaded and old checkpoints don't apply to it.
    pub fn merged(
        &self,
        overlay: &Overlay,
        rules: &BuildRules,
        cancel: &AtomicBool,
    ) -> Option<Merged> {
        let (plan, unplaced, _) = self.plan_merge(overlay, rules, cancel)?;
        Some(Merged {
            index: plan.materialize(),
            unplaced,
        })
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one pass over the index, then one over the adds"
    )]
    pub(crate) fn plan_merge(
        &self,
        overlay: &Overlay,
        rules: &BuildRules,
        cancel: &AtomicBool,
    ) -> Option<(MergePlan<'_>, Vec<PathBuf>, usize)> {
        if self.spelling != rules.spelling {
            return None;
        }
        let tries: Vec<MergeTrie> = self
            .roots
            .iter()
            .map(|r| MergeTrie::new(r, overlay))
            .collect();
        let mut changed = 0usize;
        let added = overlay.added.len();
        let mut out = Self {
            roots: self.roots.clone(),
            built_at: self.built_at + 1,
            cursors: self.cursors.clone(),
            skipped_build_dirs: self.skipped_build_dirs,
            excluded_hash: rules.fingerprint(),
            spelling: self.spelling,
            ..Self::default()
        };
        out.nodes.owned().reserve(self.nodes.len() + added);
        out.sizes.owned().reserve(self.nodes.len() + added);
        out.mtimes.owned().reserve(self.nodes.len() + added);
        out.attrs.owned().reserve(self.nodes.len() + added);
        // Old id -> new id (NO_PARENT: dropped).
        let mut new_id = vec![NO_PARENT; self.nodes.len()];
        // Old ids on an overlay path -> (root, trie node).
        let mut on_trie: HashMap<u32, (usize, usize)> = HashMap::new();
        // Per root and trie node: the new id it got.
        let mut placed: Vec<Vec<u32>> = tries
            .iter()
            .map(|t| vec![NO_PARENT; t.nodes.len()])
            .collect();
        // Kept items whose contents go (a folder replaced by a file).
        let mut barren: HashSet<u32> = HashSet::new();
        for (i, node) in self.nodes.iter().enumerate() {
            if i % (64 * 1024) == 0 && cancel.load(Ordering::Relaxed) {
                return None;
            }
            let id = u32::try_from(i).ok()?;
            let name = self.name(node);
            let (parent, here) = if node.parent() == NO_PARENT {
                let root = self
                    .roots
                    .iter()
                    .position(|r| *r.to_string_lossy() == *name);
                (NO_PARENT, root.map(|r| (r, 0)))
            } else {
                let parent = new_id[node.parent() as usize];
                if parent == NO_PARENT || (!barren.is_empty() && barren.contains(&node.parent())) {
                    continue;
                }
                let here = on_trie
                    .get(&node.parent())
                    .and_then(|&(r, t)| tries[r].child(t, name).map(|c| (r, c)));
                (parent, here)
            };
            if node.parent() == NO_PARENT
                && rules.hide_excluded
                && here.is_some_and(|(r, _)| rules.is_inside_excluded(&self.roots[r]))
            {
                continue;
            }
            let (mut flags, mut size, mut mtime) = (node.flags(), self.size(i), self.mtimes[i]);
            let mut attrs = self.attrs[i];
            let mut name_start = node.name;
            let mut drop_children = false;
            if let Some((r, c)) = here.filter(|&(_, c)| c != 0) {
                let t = &tries[r].nodes[c];
                match &t.seen {
                    None if t.removed => {
                        changed += 1;
                        continue;
                    }
                    None => {}
                    Some(seen) => {
                        let was_dir = flags & FLAG_DIR != 0;
                        flags = seen_flags(seen);
                        if seen.is_dir
                            && (rules.excludes(&t.path)
                                || (rules.skip_build_dirs
                                    && (is_named_build_dir(&name.to_lowercase())
                                        || (name.eq_ignore_ascii_case("target")
                                            && node.flags() & FLAG_PRUNED != 0))))
                        {
                            flags |= FLAG_PRUNED;
                        }
                        size = seen.size;
                        mtime = u32::try_from(seen.modified).unwrap_or(u32::MAX);
                        attrs = seen.stored_attrs();
                        // A stat of the folder does not establish coverage of its children.
                        if seen.is_dir {
                            attrs |= self.attrs[i] & super::INCOMPLETE;
                        }
                        drop_children =
                            was_dir && flags & (FLAG_DIR | FLAG_LINK | FLAG_PRUNED) != FLAG_DIR;
                        if flags != node.flags()
                            || size != self.size(i)
                            || mtime != self.mtimes[i]
                            || attrs != self.attrs[i]
                            || t.name != name
                        {
                            changed += 1;
                        }
                        if t.name != name {
                            // Renamed in letter case only.
                            if t.name.len() > NAME_MAX {
                                return None;
                            }
                            // Old offsets are four-byte aligned. Tag the new pool until
                            // the old references have been relocated.
                            name_start = u32::try_from(out.names.len()).ok()? | 1;
                            push_name(
                                &mut out.names,
                                &mut out.name_marks,
                                &mut out.name_count,
                                &t.name,
                                out.spelling,
                            );
                        }
                    }
                }
            }
            let new = u32::try_from(out.nodes.len()).ok()?;
            out.nodes.push(Node::new(parent, name_start, flags));
            out.push_size(new, size);
            out.mtimes.push(mtime);
            out.attrs.push(attrs);
            new_id[i] = new;
            if drop_children {
                barren.insert(id);
            }
            if let Some((r, c)) = here {
                on_trie.insert(id, (r, c));
                placed[r][c] = new;
            }
        }
        // Skipped folders still there, and still folders, keep their totals (what changed inside
        // them since is the index service's to follow).
        for (k, &id) in self.skipped_ids.iter().enumerate() {
            let new = new_id.get(id as usize).copied().unwrap_or(NO_PARENT);
            let still = out.nodes.get(new as usize).is_some_and(|n| {
                n.flags() & (FLAG_DIR | FLAG_PRUNED | FLAG_LINK) == FLAG_DIR | FLAG_PRUNED
            });
            if still
                && let Some(words) = self.skipped.get(k * SKIPPED_WORDS..(k + 1) * SKIPPED_WORDS)
            {
                out.skipped_ids.push(new);
                for &word in words {
                    out.skipped.push(word);
                }
            }
        }
        drop(new_id);
        drop(on_trie);
        let retained = out.nodes.len();
        // Added paths not in the index yet, in trie order (a folder before its contents).
        let mut unplaced = Vec::new();
        for (r, trie) in tries.iter().enumerate() {
            for (c, t) in trie.nodes.iter().enumerate().skip(1) {
                if c % 4096 == 0 && cancel.load(Ordering::Relaxed) {
                    return None;
                }
                let Some(seen) = &t.seen else { continue };
                if placed[r][c] != NO_PARENT {
                    continue;
                }
                let parent = placed[r][t.parent];
                let parent_ok = parent != NO_PARENT
                    && out.nodes[parent as usize].flags() & (FLAG_DIR | FLAG_PRUNED | FLAG_LINK)
                        == FLAG_DIR;
                if !parent_ok {
                    // Under a folder that's gone: gone too. Otherwise its folder isn't indexed
                    // (yet); it stays an overlay record.
                    if !trie.under_removed(c) {
                        unplaced.push(t.path.clone());
                    }
                    continue;
                }
                let mut flags = seen_flags(seen);
                let lower = t.name.to_lowercase();
                if seen.is_dir
                    && (is_skipped_dir(&lower)
                        || (rules.skip_build_dirs && is_named_build_dir(&lower))
                        || rules.excludes(&t.path))
                {
                    flags |= FLAG_PRUNED;
                }
                let mtime = u32::try_from(seen.modified).unwrap_or(u32::MAX);
                let Some(new) = out.push_item(
                    parent,
                    &t.name,
                    flags,
                    seen.size,
                    mtime,
                    seen.stored_attrs(),
                ) else {
                    unplaced.push(t.path.clone());
                    continue;
                };
                placed[r][c] = new;
                changed += 1;
            }
        }
        Some((
            MergePlan::new(&self.names, out, retained, cancel)?,
            unplaced,
            changed,
        ))
    }
}

/// The new names come first. Existing names stay in the source mapping until
/// the cache writer emits them. The private index cannot be queried until
/// those names have been appended or the completed file has been mapped.
pub(crate) struct MergePlan<'a> {
    index: Index,
    source: &'a str,
    live: Vec<u64>,
    bytes: usize,
}

impl<'a> MergePlan<'a> {
    fn new(
        source: &'a str,
        mut index: Index,
        retained: usize,
        cancel: &AtomicBool,
    ) -> Option<Self> {
        // One bit per possible name offset. A rank directory needs just one
        // word per 256 bytes, even when many nodes share the same spelling.
        let mut live = vec![0u64; source.len().div_ceil(256)];
        for node in &index.nodes[..retained] {
            if node.name & 1 == 0 {
                let offset = node.name as usize;
                live[offset / 256] |= 1 << (offset / 4 % 64);
            }
        }
        let mut ranks = Vec::with_capacity(live.len());
        let count = live.iter().map(|block| block.count_ones() as usize).sum();
        let mut offsets = Vec::with_capacity(count);
        let mut bytes = index.names.len();
        for (block, &bits) in live.iter().enumerate() {
            if block.is_multiple_of(4096) && cancel.load(Ordering::Relaxed) {
                return None;
            }
            ranks.push(u32::try_from(offsets.len()).ok()?);
            for start in starts(block, bits) {
                let next = entry_name(source, start)?.1;
                let offset = u32::try_from(bytes).ok()?;
                offsets.push(offset);
                if index.name_count.is_multiple_of(NAME_CHUNK) {
                    index.name_marks.push(offset);
                }
                index.name_count += 1;
                bytes = bytes.checked_add(next - start)?;
            }
        }
        for node in &mut index.nodes.owned()[..retained] {
            if node.name & 1 != 0 {
                node.name &= !1;
            } else {
                let offset = node.name as usize;
                let block = offset / 256;
                let earlier = (1u64 << (offset / 4 % 64)) - 1;
                let rank = ranks[block] + (live[block] & earlier).count_ones();
                node.name = offsets[rank as usize];
            }
        }
        // Without deletions the old pool is already contiguous. Stream it
        // in a single write, without parsing each name again.
        if bytes - index.names.len() == source.len() {
            live = Vec::new();
        }
        Some(Self {
            index,
            source,
            live,
            bytes,
        })
    }

    pub(crate) fn len(&self) -> usize {
        self.index.len()
    }

    pub(crate) fn with_cursors(mut self, cursors: Vec<Option<crate::journal::Cursor>>) -> Self {
        self.index = self.index.with_cursors(cursors);
        self
    }

    pub(crate) fn materialize(mut self) -> Index {
        self.index
            .names
            .reserve_exact(self.bytes - self.index.names.len());
        for part in parts(self.source, &self.live) {
            self.index.names.push_str(part);
        }
        self.index
    }

    pub(crate) fn write_to(&self, writer: &mut impl std::io::Write) -> std::io::Result<()> {
        self.index
            .write_with_names(writer, self.bytes, parts(self.source, &self.live))
    }
}

fn starts(block: usize, mut bits: u64) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        if bits == 0 {
            return None;
        }
        let at = bits.trailing_zeros() as usize;
        bits &= bits - 1;
        Some(block * 256 + at * 4)
    })
}

#[expect(
    clippy::expect_used,
    reason = "each bit was checked against this immutable source in MergePlan::new"
)]
fn parts<'a>(source: &'a str, live: &'a [u64]) -> impl Iterator<Item = &'a str> {
    live.is_empty().then_some(source).into_iter().chain(
        live.iter()
            .enumerate()
            .flat_map(|(block, &bits)| starts(block, bits))
            .map(move |at| {
                let end = entry_name(source, at)
                    .expect("validated during merge planning")
                    .1;
                &source[at..end]
            }),
    )
}

/// Stat results describe the current item, including replacement of a link by a directory.
const fn seen_flags(seen: &Seen) -> u8 {
    let mut flags = if seen.attrs & super::SEEN_LINK != 0 {
        FLAG_LINK
    } else {
        0
    };
    if seen.is_dir {
        flags |= FLAG_DIR;
        if seen.blocked() && flags & FLAG_LINK == 0 {
            flags |= FLAG_PRUNED;
        }
    } else if seen.cloud && flags & FLAG_LINK == 0 {
        flags |= FLAG_CLOUD;
    }
    if seen.hidden {
        flags |= FLAG_HIDDEN;
    }
    flags
}

/// Overlay paths below one root as a tree, for [`Index::merged`].
struct MergeTrie {
    nodes: Vec<MergeNode>,
}

#[derive(Default)]
struct MergeNode {
    /// Children by lowercase name.
    children: HashMap<String, usize>,
    parent: usize,
    /// Name as recorded (the added path's letter case when there is one).
    name: String,
    /// Full path, for added records.
    path: PathBuf,
    /// Added or changed since the build.
    seen: Option<Seen>,
    /// Removed since the build.
    removed: bool,
}

impl MergeTrie {
    fn new(root: &Path, overlay: &Overlay) -> Self {
        let mut trie = Self {
            nodes: vec![MergeNode::default()],
        };
        let added = overlay.added.iter().map(|(p, (seen, _))| (p, Some(*seen)));
        let removed = overlay.removed.keys().map(|p| (p, None));
        for (path, seen) in added.chain(removed) {
            let Some(rel) = rel_components(path, root).filter(|r| !r.is_empty()) else {
                continue;
            };
            let mut cur = 0;
            for part in rel {
                let key = part.to_lowercase();
                cur = if let Some(&next) = trie.nodes[cur].children.get(&key) {
                    next
                } else {
                    let next = trie.nodes.len();
                    trie.nodes.push(MergeNode {
                        parent: cur,
                        name: part,
                        ..MergeNode::default()
                    });
                    trie.nodes[cur].children.insert(key, next);
                    next
                };
            }
            let node = &mut trie.nodes[cur];
            match seen {
                Some(seen) => {
                    node.seen = Some(seen);
                    node.path.clone_from(path);
                    if let Some(name) = path.file_name() {
                        node.name = name.to_string_lossy().into_owned();
                    }
                }
                None => node.removed = true,
            }
        }
        trie
    }

    fn child(&self, parent: usize, name: &str) -> Option<usize> {
        let children = &self.nodes.get(parent)?.children;
        if children.is_empty() {
            return None;
        }
        children.get(&name.to_lowercase()).copied()
    }

    /// Whether a folder above node `c` was removed (and not added back).
    fn under_removed(&self, mut c: usize) -> bool {
        while c != 0 {
            c = self.nodes[c].parent;
            let node = &self.nodes[c];
            if node.removed && node.seen.is_none() {
                return true;
            }
        }
        false
    }
}
