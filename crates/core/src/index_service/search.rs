//! Queries: narrowing from the previous query's matches, and visited items resolved from the index.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Weak};

struct Active<'a>(&'a AtomicUsize);
impl Drop for Active<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

use super::IndexService;
use crate::frecency::FrecencySnapshot;
use crate::index::{Index, IndexHit, Search, is_indexable};
use crate::index_query::{Clock, NameMatch, Query, Wanted};

struct Narrow {
    /// Which index these belong to (invalid once the index is replaced).
    index: Weak<Index>,
    input: String,
    show_hidden: bool,
    ids: Arc<Vec<u32>>,
}

impl Narrow {
    /// The ids if `input` can be searched within them.
    fn for_input(
        &self,
        index: &Arc<Index>,
        show_hidden: bool,
        input: &str,
    ) -> Option<&Arc<Vec<u32>>> {
        (Weak::ptr_eq(&self.index, &Arc::downgrade(index))
            && self.show_hidden == show_hidden
            && refines(&self.input, input))
        .then_some(&self.ids)
    }
}

/// Matches kept for narrowing, one set per kind of search (#396): the last exact search's, and
/// the last fuzzy one's ([`NameMatch::Any`] or [`NameMatch::Similar`], exact names included).
/// An exact search can search within either (an exact match is a fuzzy match too), a fuzzy one
/// only within fuzzy matches. Kept apart, typing on narrows both kinds when nothing matches as
/// typed and each keystroke runs both.
#[derive(Default)]
pub(super) struct Narrows {
    exact: Option<Narrow>,
    fuzzy: Option<Narrow>,
}

/// Plain name query (no filters, folders, exclusions or other syntax): can search within the
/// previous results.
pub(super) fn can_narrow(input: &str) -> bool {
    !input.trim().is_empty()
        && !input.contains(['!', '^', '$', '\'', '\\', '/', ':', '*', '?', '|'])
}

/// Whether results can be kept for narrowing: every alphanumeric term has at least 3 chars
/// (CJK terms are always fuzzy).
///
/// Terms of 1-2 chars match as substrings, 3+ fuzzily; `re` (substring) -> `rep` (fuzzy) can
/// match things `re` didn't, so it can't narrow. With all terms fuzzy, typing more only
/// tightens. It also skips short queries with millions of matches, where storing is slower.
pub(super) fn can_store(input: &str) -> bool {
    can_narrow(input)
        && input
            .split_whitespace()
            .all(|w| !w.is_ascii() || w.len() >= 3)
}

/// `next` extends `prev`: anything matching `next` also matches `prev` (fuzzy is subsequence
/// matching, so more input only tightens).
pub(super) fn refines(prev: &str, next: &str) -> bool {
    let prev = prev.trim();
    !prev.is_empty() && next.trim_start().starts_with(prev)
}

impl Narrows {
    fn remember(
        &mut self,
        index: &Arc<Index>,
        input: &str,
        show_hidden: bool,
        names: NameMatch,
        ids: Vec<u32>,
    ) {
        let kept = Some(Narrow {
            index: Arc::downgrade(index),
            input: input.trim().to_string(),
            show_hidden,
            ids: Arc::new(ids),
        });
        if names == NameMatch::Exact {
            self.exact = kept;
        } else {
            self.fuzzy = kept;
        }
    }
}

impl IndexService {
    /// Runs a query (on a background thread), fuzzy with exact matches included
    /// ([`NameMatch::Any`]). `clock` is for date filters like `dm:today`.
    pub fn search(
        &self,
        input: &str,
        clock: Clock,
        limit: usize,
        show_hidden: bool,
    ) -> Vec<IndexHit> {
        self.search_until(
            input,
            clock,
            NameMatch::Any,
            limit,
            show_hidden,
            &AtomicBool::new(false),
        )
        .unwrap_or_default()
    }

    /// [`IndexService::search`] with the names matching and the hits picked as `wanted` says, that
    /// gives up once `cancel` is set (the user typed on and a newer query replaced this one):
    /// `None`, and the scan stops within one chunk.
    pub fn search_until(
        &self,
        input: &str,
        clock: Clock,
        wanted: impl Into<Wanted>,
        limit: usize,
        show_hidden: bool,
        cancel: &AtomicBool,
    ) -> Option<Vec<IndexHit>> {
        self.search_until_counted(input, clock, wanted, limit, show_hidden, cancel, None)
            .map(|(hits, _)| hits)
    }

    /// Counts matching names and takes the best hits outside the optional folder.
    pub fn search_until_counted(
        &self,
        input: &str,
        clock: Clock,
        wanted: impl Into<Wanted>,
        limit: usize,
        show_hidden: bool,
        cancel: &AtomicBool,
        outside: Option<&std::path::Path>,
    ) -> Option<(Vec<IndexHit>, usize)> {
        self.search_sections(input, clock, wanted, limit, show_hidden, cancel, outside)
            .map(|[other, _]| (other.hits, other.total))
    }

    /// Other locations and descendants, independently capped, from the same revision.
    pub fn search_sections(
        &self,
        input: &str,
        clock: Clock,
        wanted: impl Into<Wanted>,
        limit: usize,
        show_hidden: bool,
        cancel: &AtomicBool,
        outside: Option<&std::path::Path>,
    ) -> Option<[crate::index::SearchResult; 2]> {
        if self
            .shared
            .stopped
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return None;
        }
        self.shared.queries.fetch_add(1, Ordering::Relaxed);
        let _active = Active(&self.shared.queries);
        // Before the first build ends: what it has walked so far.
        let (index, snapshot) = self.shared.query_snapshot();
        let Some(index) = index else {
            return Some(Default::default());
        };
        let Wanted { names, best } = wanted.into();
        let query = Query {
            names,
            best,
            ..Query::parse(input, clock)
        };
        let low_memory = matches!(crate::index::free_memory(), 1..=536_870_912);
        if low_memory {
            *self.shared.narrow.lock() = Narrows::default();
        }
        let narrowable = !low_memory && outside.is_none() && can_narrow(input);
        let within = if narrowable {
            let narrows = self.shared.narrow.lock();
            let fuzzy = narrows
                .fuzzy
                .as_ref()
                .and_then(|n| n.for_input(&index, show_hidden, input));
            let exact = narrows
                .exact
                .as_ref()
                .filter(|_| names == NameMatch::Exact)
                .and_then(|n| n.for_input(&index, show_hidden, input));
            // The fewer to look through, the better.
            let within = match (exact, fuzzy) {
                (Some(e), Some(f)) if f.len() < e.len() => Some(Arc::clone(f)),
                (Some(e), _) => Some(Arc::clone(e)),
                (None, f) => f.map(Arc::clone),
            };
            drop(narrows);
            within
        } else {
            None
        };
        let threads = std::thread::available_parallelism()
            .map_or(4, std::num::NonZero::get)
            .div_ceil(self.shared.queries.load(Ordering::Relaxed).max(1));
        let request = Search {
            query: &query,
            limit,
            show_hidden,
            threads,
            within: within.as_deref().map(Vec::as_slice),
            collect_matched: narrowable && can_store(input),
            cancel: Some(cancel),
        };
        let mut below = crate::index::SearchResult::default();
        let mut result = index.search_sections(&request, outside, Some(&snapshot), &mut below);
        if result.cancelled
            || self
                .shared
                .stopped
                .load(std::sync::atomic::Ordering::Acquire)
        {
            return None;
        }
        // Keep at most 4 MiB of ids per spelling mode per volume. A partial
        // set would lose hits, so discard an oversized match set as a whole.
        if let Some(ids) = result
            .matched
            .take()
            .filter(|ids| ids.capacity() <= 1_048_576)
        {
            self.shared
                .narrow
                .lock()
                .remember(&index, input, show_hidden, names, ids);
        }
        let mut sections = [result, below];
        snapshot.merge_sections(&mut sections, &request, index.spelling(), outside);
        (!cancel.load(Ordering::Relaxed)).then_some(sections)
    }

    /// Visited items matching `input` resolved from the same index and its changes: the index's top hits
    /// may not include the copy the user opens (see [`crate::rank::frecent_hits`]). Background
    /// threads only.
    pub fn frecent_hits(
        &self,
        input: &str,
        clock: Clock,
        names: NameMatch,
        show_hidden: bool,
        snapshot: &FrecencySnapshot,
        max: usize,
    ) -> Vec<IndexHit> {
        let query = Query {
            names,
            ..Query::parse(input, clock)
        };
        let shared = &self.shared;
        let (index, changes) = shared.read_snapshot();
        let Some(index) = index else {
            return Vec::new();
        };
        crate::rank::frecent_hits_with_spelling(
            snapshot,
            &query,
            show_hidden,
            max,
            |path| is_indexable(&shared.opts.roots, path) && !shared.rules.is_inside_excluded(path),
            |path| index.ranked_stat(path, &changes),
            shared.opts.spelling,
        )
    }
}
