//! The overlay: changes recorded since the build, saved with journal checkpoints and merged into
//! query results.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, HashMap, HashSet};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use nucleo::{Matcher, Utf32Str};

use super::persist::bad_format;
use super::search::{ExactMatch, Needle, char_mask, dir_pattern, name_pattern, split_query};
use super::{IndexHit, Overlay, Seen, rel_components};
use crate::index_query::{NameMatch, Query};

#[derive(Clone, Debug)]
pub(super) enum Masks {
    Linear(std::sync::Arc<[u32]>),
    Blocks(std::sync::Arc<[[u64; 32]]>),
}

type Buckets = BTreeMap<(String, u8), Vec<(bool, usize)>>;

/// Slots are stable across updates and appends. Repair swapped slots in place.
/// Bulk pruning and copy-on-write snapshots discard this derived table.
#[derive(Default, Debug)]
pub(super) struct ByParent(std::sync::OnceLock<Buckets>);

impl Clone for ByParent {
    fn clone(&self) -> Self {
        Self::default()
    }
}

fn prefix(dir: &Path) -> String {
    let mut key = crate::path::key(dir);
    #[cfg(not(windows))]
    {
        key = key.to_lowercase();
    }
    if !key.ends_with(std::path::MAIN_SEPARATOR) {
        key.push(std::path::MAIN_SEPARATOR);
    }
    key
}

// A large batch may consist entirely of siblings of the folder being queried.
// Split each parent into small groups. Collisions are checked against the full key.
fn bucket(path: &Path) -> (String, u8) {
    let parent = path.parent().map_or_else(String::new, prefix);
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let group = name
        .to_lowercase()
        .bytes()
        .fold(0u8, |h, byte| h.wrapping_mul(31).wrapping_add(byte));
    (parent, group)
}

impl ByParent {
    fn append(&mut self, path: &Path, added: bool, slot: usize) {
        if let Some(map) = self.0.get_mut() {
            map.entry(bucket(path)).or_default().push((added, slot));
        }
    }

    // Keep a delete/recreate pair from rebuilding the whole volume's lookup.
    fn swapped<T>(
        &mut self,
        paths: &indexmap::IndexMap<PathBuf, T>,
        path: &Path,
        added: bool,
        slot: usize,
    ) {
        let Some(map) = self.0.get_mut() else { return };
        let group = bucket(path);
        if let Some(items) = map.get_mut(&group) {
            items.retain(|&item| item != (added, slot));
            if items.is_empty() {
                map.remove(&group);
            }
        }
        if let Some((moved, _)) = paths.get_index(slot) {
            if let Some(pair) = map
                .get_mut(&bucket(moved))
                .and_then(|v| v.iter_mut().find(|p| **p == (added, paths.len())))
            {
                pair.1 = slot;
            } else {
                self.reset();
            }
        }
    }

    fn reset(&mut self) {
        self.0.take();
    }
}

fn mask(path: &Path) -> u32 {
    char_mask(&path.file_name().map_or_default(|n| n.to_string_lossy()))
}

struct Candidates<'a> {
    count: usize,
    offset: usize,
    bits: u64,
    masks: Option<(&'a Masks, Needle)>,
}
impl<'a> Candidates<'a> {
    fn new(count: usize, masks: Option<(&'a Masks, Needle)>) -> Self {
        Self {
            count,
            offset: 0,
            bits: 0,
            masks,
        }
    }
}
impl Iterator for Candidates<'_> {
    type Item = usize;
    fn next(&mut self) -> Option<usize> {
        if let Some((Masks::Blocks(blocks), needle)) = self.masks {
            while self.bits == 0 {
                self.bits = needle.matching_bits(blocks.get(self.offset / 64)?);
                self.offset += 64;
            }
            let i = self.offset - 64 + self.bits.trailing_zeros() as usize;
            self.bits &= self.bits - 1;
            return (i < self.count).then_some(i);
        }
        while self.offset < self.count {
            let i = self.offset;
            self.offset += 1;
            if let Some((Masks::Linear(masks), needle)) = self.masks
                && !needle.may_match(masks[i])
            {
                continue;
            }
            return Some(i);
        }
        None
    }
}

impl Overlay {
    pub(super) fn candidates(&self, needle: Option<Needle>) -> impl Iterator<Item = usize> + '_ {
        // Retain only four bytes per name. A large overlay tests 64 names at
        // once; Unicode always falls back to the actual spelling matcher.
        let count = self.added.len();
        if let Some(needle) = needle
            && count >= 2000
        {
            let masks = self.masks.get_or_init(|| {
                if count < 20_000 {
                    return Masks::Linear(self.added.keys().map(|p| mask(p)).collect());
                }
                let mut blocks = vec![[0u64; 32]; count.div_ceil(64)];
                for (i, p) in self.added.keys().enumerate() {
                    let mut letters = mask(p);
                    while letters != 0 {
                        blocks[i / 64][letters.trailing_zeros() as usize] |= 1u64 << (i % 64);
                        letters &= letters - 1;
                    }
                }
                Masks::Blocks(blocks.into())
            });
            return Candidates::new(count, Some((masks, needle)));
        }
        Candidates::new(count, None)
    }

    /// Number of recorded paths (added plus removed).
    pub fn len(&self) -> usize {
        self.added.len() + self.removed.len()
    }

    /// No changes recorded.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Current sequence number (taken when a rebuild starts, then passed to
    /// [`Overlay::prune_before`]).
    pub const fn seq(&self) -> u64 {
        self.seq
    }

    /// Reports the result of a background stat: still there (`Some`) or gone (`None`).
    pub fn record(&mut self, path: PathBuf, seen: Option<Seen>) {
        self.rolling
            .changing(&path, self.seen(&path), self.removed.contains_key(&path));
        self.seq += 1;
        if let Some(mut seen) = seen {
            if seen.is_dir && self.seen(&path).is_some_and(Seen::incomplete) {
                seen.attrs |= super::INCOMPLETE;
            }
            if let Some((slot, _, _)) = self.removed.swap_remove_full(&path) {
                self.by_parent.swapped(&self.removed, &path, false, slot);
            }
            let (slot, old) = self.added.insert_full(path, (seen, self.seq));
            if old.is_none() {
                self.masks.take();
                if let Some((p, _)) = self.added.get_index(slot) {
                    self.by_parent.append(p, true, slot);
                }
            }
        } else {
            if let Some((slot, _, _)) = self.added.swap_remove_full(&path) {
                self.masks.take();
                self.by_parent.swapped(&self.added, &path, true, slot);
            }
            let (slot, old) = self.removed.insert_full(path, self.seq);
            if old.is_none()
                && let Some((p, _)) = self.removed.get_index(slot)
            {
                self.by_parent.append(p, false, slot);
            }
        }
    }

    pub(crate) fn mark_incomplete(&mut self, dir: &Path) {
        self.rolling.changing(dir, self.seen(dir), false);
        if let Some((seen, seq)) = self.added.get_mut(dir)
            && seen.is_dir
        {
            self.seq += 1;
            *seq = self.seq;
            seen.attrs |= super::INCOMPLETE;
        }
    }

    pub(crate) fn exclude(&mut self, rules: &super::BuildRules) {
        self.masks.take();
        self.by_parent.reset();
        self.rolling.reset();
        self.added.retain(|path, _| !rules.is_inside_excluded(path));
        for path in &rules.excluded {
            self.record(crate::path::unverbatim(path), None);
        }
    }

    /// Folders changes were recorded in, and recorded folders themselves: an incremental rewalk
    /// lists these again whatever their times say (the times came from separate looks at the
    /// server and may not match a listing's).
    pub fn folders_touched(&self) -> Vec<PathBuf> {
        let mut out: HashSet<&Path> = HashSet::new();
        for (path, (seen, _)) in &self.added {
            out.extend(path.parent());
            if seen.is_dir {
                out.insert(path);
            }
        }
        for path in self.removed.keys() {
            out.extend(path.parent());
        }
        out.into_iter().map(Path::to_path_buf).collect()
    }

    /// Names recorded as added directly inside each of `dirs`. One pass over the records
    /// whatever the number of folders: after a large install both run in the tens of thousands.
    #[must_use]
    pub fn added_names_in<'a>(&self, dirs: &'a [PathBuf]) -> HashMap<&'a Path, Vec<String>> {
        let wanted: HashSet<&'a Path> = dirs.iter().map(PathBuf::as_path).collect();
        let mut out: HashMap<&'a Path, Vec<String>> = HashMap::new();
        for path in self.added.keys() {
            let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
                continue;
            };
            if let Some(&dir) = wanted.get(parent) {
                out.entry(dir)
                    .or_default()
                    .push(name.to_string_lossy().into_owned());
            }
        }
        out
    }

    /// Drops records before `seq` (the new index includes them).
    pub fn prune_before(&mut self, seq: u64) {
        self.prune_before_outside(seq, &[]);
    }

    /// [`Self::prune_before`], keeping every record below `roots`: the new index has those from
    /// the one before it, without the changes since.
    pub fn prune_before_outside(&mut self, seq: u64, roots: &[PathBuf]) {
        let kept = |path: &Path| roots.iter().any(|root| path.starts_with(root));
        self.masks.take();
        self.by_parent.reset();
        self.rolling.reset();
        self.added.retain(|p, (_, s)| *s > seq || kept(p));
        self.removed.retain(|p, s| *s > seq || kept(p));
        self.shrink();
    }

    /// Paths recorded as gone.
    pub fn removed_count(&self) -> usize {
        self.removed.len()
    }

    /// Removal records that change nothing if the index doesn't have their path: all but those
    /// of folders that hold an added path (a folder made after the index and removed again
    /// still hides what was recorded inside it).
    pub fn removed_hiding_nothing_added(&self) -> Vec<PathBuf> {
        let mut holding: HashSet<String> = HashSet::new();
        for path in self.added.keys() {
            let mut up = path.parent();
            while let Some(dir) = up {
                if !holding.insert(crate::path::key(dir)) {
                    break;
                }
                up = dir.parent();
            }
        }
        self.removed
            .keys()
            .filter(|p| !holding.contains(&crate::path::key(p)))
            .cloned()
            .collect()
    }

    /// Drops the removal records of `paths`, which the index doesn't have.
    pub fn forget_removed(&mut self, paths: &[PathBuf]) {
        if !paths.is_empty() {
            self.by_parent.reset();
            self.reset_serialization();
        }
        for path in paths {
            self.removed.swap_remove(path);
        }
        self.removed.shrink_to_fit();
    }

    /// Gives back the room of pruned records: up to 100,000 of them pile up between merges,
    /// and a map keeps its size when emptied.
    fn shrink(&mut self) {
        self.added.shrink_to_fit();
        self.removed.shrink_to_fit();
    }

    /// After [`Index::merged`]: drops records up to `seq` except `keep` (the ones it couldn't
    /// place).
    ///
    /// [`Index::merged`]: super::Index::merged
    pub fn prune_merged(&mut self, seq: u64, keep: &[PathBuf]) {
        let keep: HashSet<&PathBuf> = keep.iter().collect();
        self.masks.take();
        self.by_parent.reset();
        self.rolling.reset();
        self.added.retain(|p, (_, s)| *s > seq || keep.contains(p));
        self.removed.retain(|_, s| *s > seq);
        self.shrink();
    }

    pub(crate) fn reset_serialization(&mut self) {
        self.rolling.reset();
        self.seq += 1;
        self.reset_at = self.seq;
    }

    pub(crate) fn reset_since(&self, seq: u64) -> bool {
        self.reset_at > seq
    }

    pub(crate) fn count_since(&self, seq: u64) -> usize {
        if seq == 0 {
            return self.len();
        }
        self.added.values().filter(|(_, s)| *s > seq).count()
            + self.removed.values().filter(|s| **s > seq).count()
    }

    pub(crate) fn replay(&mut self, newer: Self) {
        if self.seq == 0 && self.is_empty() {
            *self = newer;
            return;
        }
        for (p, (seen, _)) in newer.added {
            self.record(p, Some(seen));
        }
        for p in newer.removed.into_keys() {
            self.record(p, None);
        }
    }

    pub(crate) fn paths(&self) -> impl Iterator<Item = &Path> {
        self.added
            .keys()
            .chain(self.removed.keys())
            .map(PathBuf::as_path)
    }

    pub(crate) fn seen(&self, path: &Path) -> Option<Seen> {
        self.added.get(path).map(|(s, _)| *s)
    }

    pub(crate) fn forget_paths(&mut self, paths: &[PathBuf], through: u64) {
        self.masks.take();
        self.by_parent.reset();
        for path in paths {
            if self.added.get(path).is_some_and(|(_, s)| *s <= through) {
                self.added.swap_remove(path);
            }
            if self.removed.get(path).is_some_and(|s| *s <= through) {
                self.removed.swap_remove(path);
            }
        }
        if !paths.is_empty() {
            self.reset_serialization();
        }
    }

    /// Saves to a small file (for journal checkpoints, see index_service): added paths with their
    /// info, and removed paths.
    pub fn write_to(&self, w: &mut impl Write) -> io::Result<()> {
        let path_bytes = |p: &Path| p.to_string_lossy().into_owned().into_bytes();
        w.write_all(
            &u32::try_from(self.added.len())
                .map_err(io::Error::other)?
                .to_le_bytes(),
        )?;
        for (path, (seen, _)) in &self.added {
            let bytes = path_bytes(path);
            w.write_all(
                &u32::try_from(bytes.len())
                    .map_err(io::Error::other)?
                    .to_le_bytes(),
            )?;
            w.write_all(&bytes)?;
            // Hidden in the low bit, cloud placeholder in the next, the attribute byte above.
            let attrs = u8::from(seen.hidden) | (u8::from(seen.cloud) << 1) | (seen.attrs << 2);
            w.write_all(&[seen.stored_kind(), attrs])?;
            w.write_all(&seen.size.to_le_bytes())?;
            w.write_all(&seen.modified.to_le_bytes())?;
        }
        w.write_all(
            &u32::try_from(self.removed.len())
                .map_err(io::Error::other)?
                .to_le_bytes(),
        )?;
        for path in self.removed.keys() {
            let bytes = path_bytes(path);
            w.write_all(
                &u32::try_from(bytes.len())
                    .map_err(io::Error::other)?
                    .to_le_bytes(),
            )?;
            w.write_all(&bytes)?;
        }
        Ok(())
    }

    /// Reads what [`Overlay::write_to`] saved (sequence numbers are reassigned).
    pub fn read_from(r: &mut impl Read) -> io::Result<Self> {
        fn u32_of(r: &mut impl Read) -> io::Result<usize> {
            let mut b = [0u8; 4];
            r.read_exact(&mut b)?;
            Ok(u32::from_le_bytes(b) as usize)
        }
        fn u64_of(r: &mut impl Read) -> io::Result<u64> {
            let mut b = [0u8; 8];
            r.read_exact(&mut b)?;
            Ok(u64::from_le_bytes(b))
        }
        fn path_of(r: &mut impl Read) -> io::Result<PathBuf> {
            let len = u32_of(r)?;
            if len > 64 * 1024 {
                return Err(bad_format());
            }
            let mut b = vec![0u8; len];
            r.read_exact(&mut b)?;
            Ok(PathBuf::from(
                String::from_utf8(b).map_err(|_not_utf8| bad_format())?,
            ))
        }
        let mut overlay = Self::default();
        for _ in 0..u32_of(r)? {
            let path = path_of(r)?;
            let mut flags = [0u8; 2];
            r.read_exact(&mut flags)?;
            let seen = Seen {
                is_dir: flags[0] != 0,
                hidden: flags[1] & 1 != 0,
                cloud: flags[1] & 2 != 0,
                attrs: (flags[1] >> 2) | if flags[0] == 2 { super::INCOMPLETE } else { 0 },
                size: u64_of(r)?,
                modified: u64_of(r)?,
            };
            overlay.record(path, Some(seen));
        }
        for _ in 0..u32_of(r)? {
            let path = path_of(r)?;
            overlay.record(path, None);
        }
        Ok(overlay)
    }

    pub(crate) fn is_removed(&self, path: &Path) -> bool {
        !self.removed.is_empty() && path.ancestors().any(|p| self.removed.contains_key(p))
    }

    /// The records at or below `dir` (copied, so a long size pass doesn't hold the overlay's
    /// lock).
    #[must_use]
    pub fn under(&self, dir: &Path) -> Self {
        if self.len() >= 1024 {
            return self.scoped_by_parent(dir);
        }
        let removed_above = dir
            .ancestors()
            .filter_map(|p| self.removed.get_key_value(p))
            .map(|(p, s)| (p.clone(), *s));
        Self {
            added: self
                .added
                .iter()
                .filter(|(p, _)| rel_components(p, dir).is_some())
                .map(|(p, v)| (p.clone(), *v))
                .collect(),
            removed: self
                .removed
                .iter()
                .filter(|(p, _)| rel_components(p, dir).is_some())
                .map(|(p, s)| (p.clone(), *s))
                .chain(removed_above)
                .collect(),
            seq: self.seq,
            reset_at: self.reset_at,
            masks: std::sync::OnceLock::default(),
            by_parent: ByParent::default(),
            rolling: super::rolling::Rolling::default(),
        }
    }

    fn buckets(&self) -> &Buckets {
        self.by_parent.0.get_or_init(|| {
            let mut map = Buckets::new();
            for (i, path) in self.added.keys().enumerate() {
                map.entry(bucket(path)).or_default().push((true, i));
            }
            for (i, path) in self.removed.keys().enumerate() {
                map.entry(bucket(path)).or_default().push((false, i));
            }
            map
        })
    }

    pub(super) fn has_size_alias(&self, path: &Path) -> bool {
        let Some(siblings) = self.buckets().get(&bucket(path)) else {
            return false;
        };
        let Some(name) = path.file_name() else {
            return true;
        };
        siblings.iter().any(|&(added, slot)| {
            let other = if added {
                self.added.get_index(slot).map(|(p, _)| p)
            } else {
                self.removed.get_index(slot).map(|(p, _)| p)
            };
            other.is_some_and(|p| {
                p != path
                    && p.file_name().is_some_and(|n| {
                        super::eq_ignore_case(&n.to_string_lossy(), &name.to_string_lossy())
                    })
            })
        })
    }

    fn scoped_by_parent(&self, dir: &Path) -> Self {
        let map = self.buckets();
        let key = prefix(dir);
        let mut slots = Vec::new();
        // The record for dir itself belongs to its parent, unlike its descendants.
        if let Some(siblings) = map.get(&bucket(dir)) {
            for &(added, slot) in siblings {
                let path = if added {
                    self.added.get_index(slot).map(|(p, _)| p)
                } else {
                    self.removed.get_index(slot).map(|(p, _)| p)
                };
                if path.is_some_and(|p| prefix(p) == key) {
                    slots.push((added, slot));
                }
            }
        }
        for (_, items) in map
            .range((key.clone(), 0)..)
            .take_while(|((k, _), _)| k.starts_with(&key))
        {
            slots.extend_from_slice(items);
        }
        // Keep insertion order within each map (in particular for case-only renames).
        slots.sort_unstable();
        let mut out = Self {
            seq: self.seq,
            reset_at: self.reset_at,
            ..Self::default()
        };
        for (added, slot) in slots {
            if added {
                if let Some((path, record)) = self.added.get_index(slot) {
                    out.added.insert(path.clone(), *record);
                }
            } else if let Some((path, seq)) = self.removed.get_index(slot) {
                out.removed.insert(path.clone(), *seq);
            }
        }
        for ancestor in dir.ancestors().skip(1) {
            if let Some((path, seq)) = self.removed.get_key_value(ancestor) {
                out.removed.insert(path.clone(), *seq);
            }
        }
        out
    }

    /// Merges index results with added paths, dropping removed and duplicate ones. Modified
    /// items get the new size and time.
    pub fn apply(
        &self,
        hits: Vec<IndexHit>,
        query: &Query,
        limit: usize,
        show_hidden: bool,
    ) -> Vec<IndexHit> {
        self.apply_with_spelling(
            hits,
            query,
            limit,
            show_hidden,
            crate::Transliteration::new(Some(crate::SearchSpelling::Pinyin), false, false),
            None,
        )
    }

    fn retained_hits(&self, hits: Vec<IndexHit>) -> Vec<IndexHit> {
        let mut seen = HashSet::new();
        hits.into_iter()
            .filter(|h| {
                !self.is_removed(&h.path)
                    && !self.added.contains_key(&h.path)
                    && seen.insert(h.path.clone())
            })
            .collect()
    }

    pub(crate) fn apply_with_spelling(
        &self,
        hits: Vec<IndexHit>,
        query: &Query,
        limit: usize,
        show_hidden: bool,
        spelling: crate::Transliteration,
        cancel: Option<&std::sync::atomic::AtomicBool>,
    ) -> Vec<IndexHit> {
        let request = super::Search {
            query,
            limit,
            show_hidden,
            threads: 1,
            within: None,
            collect_matched: false,
            cancel,
        };
        let mut sections = [
            super::SearchResult {
                hits,
                ..super::SearchResult::default()
            },
            super::SearchResult::default(),
        ];
        self.merge_sections(&mut sections, &request, spelling, None);
        std::mem::take(&mut sections[0].hits)
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Share one matcher, scratch buffers and candidate pass across both bounded heaps."
    )]
    pub(crate) fn merge_sections(
        &self,
        sections: &mut [super::SearchResult; 2],
        request: &super::Search,
        spelling: crate::Transliteration,
        folder: Option<&Path>,
    ) {
        let super::Search {
            query,
            limit,
            show_hidden,
            cancel,
            ..
        } = *request;
        if limit == 0 || cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed)) {
            for section in sections {
                section.hits.clear();
            }
            return;
        }
        for section in &mut *sections {
            section.hits = self.retained_hits(std::mem::take(&mut section.hits));
            section.hits.truncate(limit);
        }
        let (dir_part, name_part) = split_query(query.text.trim());
        if self.added.is_empty()
            || (name_part.is_empty() && (!query.has_filters() || query.names == NameMatch::Similar))
        {
            return;
        }
        let pattern = (!name_part.is_empty()).then(|| name_pattern(name_part, query.names));
        let dir_pattern = dir_part.map(|d| dir_pattern(d, query.names));
        let exact = ExactMatch::of(dir_part, name_part, query.names, spelling);
        let needle = (!name_part.is_empty()).then(|| Needle::new(name_part));
        let mut matcher = Matcher::new(nucleo::Config::DEFAULT.match_paths());
        let mut buf = Vec::new();
        let mut queues = [BinaryHeap::new(), BinaryHeap::new()];
        let small = self.added.len() < 2000;
        for (rank, i) in self.candidates(needle).enumerate() {
            if rank % 256 == 0
                && cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed))
            {
                return;
            }
            let Some((path, (info, _))) = self.added.get_index(i) else {
                continue;
            };
            // Index hits present in added were already excluded above.
            if !show_hidden && info.hidden {
                continue;
            }
            // Borrowed unless the name isn't valid Unicode.
            let name = path.file_name().map_or_default(|n| n.to_string_lossy());
            // Char mask, as in the index's scan: a name missing a letter the query needs can't
            // match.
            if small && needle.is_some_and(|needle| !needle.may_match(char_mask(&name))) {
                continue;
            }
            let modified = i64::try_from(info.modified).unwrap_or(i64::MAX);
            if !query.accepts(&name, info.is_dir, info.size, modified) {
                continue;
            }
            // `score` gives the same score as `indices`; the positions are only needed for the
            // names that pass every check below.
            let score = match &pattern {
                Some(p) => match spelling.score(p, &name, &mut matcher, &mut buf) {
                    Some(score) => score,
                    None => continue,
                },
                None => u32::try_from(info.modified).unwrap_or(u32::MAX),
            };
            if let Some(dp) = &dir_pattern {
                let parent = path
                    .parent()
                    .map_or_default(|p| p.to_string_lossy().into_owned());
                if dp
                    .score(Utf32Str::new(&parent, &mut buf), &mut matcher)
                    .is_none()
                {
                    continue;
                }
            }
            if let Some(exact) = &exact
                && exact.matches(
                    &name,
                    || {
                        path.parent()
                            .map_or_default(|p| p.to_string_lossy().into_owned())
                    },
                    &mut matcher,
                    &mut buf,
                )
            {
                continue;
            }
            // Inside a folder removed since (a folder made after the build, removed with what
            // it held).
            if self.is_removed(path) {
                continue;
            }
            let mut bucket = 0;
            if let Some(root) = folder
                && let Some(parent) = path.parent()
            {
                if crate::path::same(parent, root) {
                    continue;
                }
                bucket = usize::from(crate::path::is_within(parent, root));
            }
            sections[bucket].total += 1;
            let fresh = &mut queues[bucket];
            // Worst hit first. Ties prefer shorter names, then path order.
            // Journal additions compete with indexed entries on the same sort key.
            let score = query
                .best
                .place(u32::try_from(info.modified).unwrap_or(u32::MAX), info.size)
                .unwrap_or_else(|| u64::from(score));
            let rank = (Reverse(score), name.len(), path, i);
            if fresh.len() < limit {
                fresh.push(rank);
            } else if let Some(mut worst) = fresh.peek_mut()
                && rank < *worst
            {
                *worst = rank;
            }
        }
        for (fresh, section) in queues.into_iter().zip(sections) {
            if fresh.is_empty() {
                continue;
            }
            let out = &mut section.hits;
            // Construct paths and highlights only for the surviving ranks.
            let mut indices = Vec::new();
            for (Reverse(score), _, path, i) in fresh.into_sorted_vec() {
                let info = self.added[i].0;
                let name = path.file_name().map_or_default(|n| n.to_string_lossy());
                indices.clear();
                if let Some(p) = &pattern {
                    spelling.indices(p, &name, &mut matcher, &mut buf, &mut indices);
                }
                out.push(make_hit(
                    path,
                    info,
                    score,
                    crate::filter::char_ranges_to_bytes(&name, &mut indices),
                ));
            }
            // Stable: at equal scores, index hits keep their order ahead of the added ones.
            out.sort_by_key(|h| Reverse(h.score));
            out.truncate(limit);
        }
    }
}

fn make_hit(
    path: &Path,
    info: Seen,
    score: u64,
    highlights: Vec<std::ops::Range<usize>>,
) -> IndexHit {
    IndexHit {
        highlights,
        path: path.to_owned(),
        is_dir: info.is_dir,
        size: info.size,
        modified: (info.modified != 0)
            .then(|| UNIX_EPOCH.checked_add(Duration::from_secs(info.modified)))
            .flatten(),
        score,
        cloud: info.cloud,
        attrs: info.attributes(),
    }
}
