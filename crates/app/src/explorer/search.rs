//! The search box's search below the folder shown (subfolders) or across the PC (the index):
//! whether one is on, the walk it runs, its results and their order.
//!
//! The scopes and the search panel are in `scope.rs`, what is selected in the results in
//! `search_select.rs`, and the similar results in `similar.rs`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{Context, ScrollStrategy, UniformListScrollHandle};
use iris_core::{SearchHit, SearchResults, SearchService, SearchSort};

use super::{Explorer, similar};

type TagCandidate = (PathBuf, Option<iris_core::tags::FileId>);

fn collect_tags(
    paths: impl Iterator<Item = TagCandidate>,
    fs: &dyn iris_core::Fs,
    hidden: bool,
    generation: iris_core::Gen,
    root: PathBuf,
    cancelled: impl Fn() -> bool,
) -> Option<SearchResults> {
    let mut hits = Vec::new();
    let mut errors = 0;
    let mut truncated = false;
    let mut scanned = 0;
    for (path, expected) in paths {
        if cancelled() {
            return None;
        }
        if iris_core::fs::is_network_path(&path) || iris_core::remote::is_remote(&path) {
            errors += 1;
            continue;
        }
        scanned += 1;
        if let Some(expected) = expected
            && let Some(actual) = crate::platform::sys::tag_identity(&path)
            && actual != expected
        {
            continue;
        }
        let Ok(entry) = fs.stat(&path) else {
            errors += 1;
            continue;
        };
        if entry.concealed(hidden) {
            continue;
        }
        if hits.len() == iris_core::search::MAX_HITS {
            truncated = true;
            break;
        }
        let rel = path.strip_prefix(&root).unwrap_or(&path).to_string_lossy();
        hits.push(Arc::new(SearchHit {
            rel: rel.as_ref().into(),
            entry,
            snippet: None,
        }));
    }
    Some(SearchResults {
        generation,
        root,
        matched: hits.len() as u32,
        hits: Arc::new(hits),
        scanned,
        errors,
        searching: false,
        truncated,
        contents: false,
        index_scope: iris_core::search::IndexScope::Requested,
        read: 0,
        unread: 0,
        similar: 0,
    })
}

/// A pane's search: its mode, the walk and what it found. The search ends with
/// [`Search::end`], which drops all of it at once.
pub(crate) struct Search {
    /// Walks the folders below the root and reports results.
    pub(super) service: SearchService,
    pub(super) tag_task: Option<gpui::Task<()>>,
    pub(super) hint_delay: Option<gpui::Task<()>>,
    pub(super) parts: super::search_parts::SearchParts,
    /// The filter box is in search mode (subfolders or this PC).
    pub(crate) mode: bool,
    /// A scope chosen with nothing typed yet (Ctrl+F with subfolders as the default, the scope
    /// panel): shown in the box, applied with the first character, so until then the list stays
    /// the folder's (#795). `mode` is off meanwhile.
    pub(crate) waiting: Option<super::scope::Scope>,
    /// Search scope is the whole PC (`mode` is also true; results come from the index).
    pub(super) global: bool,
    /// Root and include-hidden flag of the running walk. If neither changes, only the query is
    /// updated.
    pub(super) root: Option<(PathBuf, bool)>,
    /// "Search in this folder": the subfolder search walks this folder (below the one shown)
    /// instead of the folder shown. Cleared when search mode ends.
    pub(super) within: Option<PathBuf>,
    /// What the search found, in the order shown.
    pub(crate) results: Option<SearchResults>,
    /// The order a header click chose for the results (#55); `None` keeps the relevance order.
    /// Ends with search mode.
    pub(crate) sort: Option<SearchSort>,
    /// The hits of `results` in relevance order, kept while `sort` reorders them (a click back
    /// to relevance doesn't search again).
    pub(super) relevance: Option<Arc<Vec<Arc<SearchHit>>>>,
    /// Deleted or moved away since the walk started: the walk doesn't watch for changes, so
    /// hits at or below these are left out of every result until the next fresh walk.
    pub(super) gone: Vec<PathBuf>,
    /// A running walk can still send the pre-rename path until the query changes.
    renamed: Vec<(PathBuf, PathBuf)>,
    /// The keyboard cursor in the results.
    pub(crate) cursor: Option<usize>,
    /// The results list's scroll position.
    pub(super) scroll: UniformListScrollHandle,
}

impl Search {
    pub(super) fn new(service: SearchService, parts: super::search_parts::SearchParts) -> Self {
        Self {
            service,
            tag_task: None,
            hint_delay: None,
            parts,
            mode: false,
            waiting: None,
            global: false,
            root: None,
            within: None,
            results: None,
            sort: None,
            relevance: None,
            gone: Vec::new(),
            renamed: Vec::new(),
            cursor: None,
            scroll: UniformListScrollHandle::new(),
        }
    }

    /// Search mode ended: the walk stops and its root, results and order go; the next search
    /// starts with subfolders again.
    pub(super) fn end(&mut self) {
        self.tag_task = None;
        self.hint_delay = None;
        self.service.stop();
        self.parts.stop();
        self.parts.active = false;
        self.parts.virtual_page = false;
        self.root = None;
        self.within = None;
        self.results = None;
        self.sort = None;
        self.relevance = None;
        self.gone.clear();
        self.renamed.clear();
        self.cursor = None;
        self.global = false;
    }
}

impl Explorer {
    /// Do not flash a progress label for a warm index hit. Replacing the
    /// task also cancels the previous keystroke's pending wake-up.
    pub(super) fn delay_search_hint(&mut self, cx: &mut Context<Self>) {
        self.search.hint_delay = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(150))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.search.hint_delay = None;
                if this
                    .top_row
                    .draft
                    .as_ref()
                    .is_some_and(|d| d.pending.contains(&true))
                    || this.search.results.as_ref().is_some_and(|r| r.searching)
                {
                    cx.notify();
                }
            });
        }));
    }

    #[cfg(test)]
    pub(crate) fn scroll_search_by_rows_for_test(&self, rows: f32, cx: &mut Context<Self>) {
        let handle = &self.search.scroll.0.borrow().base_handle;
        handle.set_offset(gpui::point(gpui::px(0.), -self.row_height() * rows));
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn scroll_search_row_for_test(&mut self, row: usize, cx: &mut Context<Self>) {
        self.search
            .scroll
            .scroll_to_item(row, ScrollStrategy::Bottom);
        cx.notify();
    }

    pub(super) fn set_search_mode(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.search.mode == on {
            return;
        }
        self.search.mode = on;
        self.refresh_placeholders(&rust_i18n::locale(), cx);
        if on {
            self.update_search(cx);
        } else {
            self.search.end();
            self.reset_search_pick();
            self.pc_query.cancel();
        }
        self.ensure_filtered(cx);
        self.resolve_cursor();
        cx.notify();
    }

    /// Updates the subfolder search for the current query and folder. Rewalks only when the root or
    /// hidden setting changes.
    pub(super) fn update_search(&mut self, cx: &mut Context<Self>) {
        self.search.renamed.clear();
        // A new query starts a new selection.
        self.reset_search_pick();
        self.search.tag_task = None;
        if self.query.trim().starts_with("tag:") {
            // A tag query has one source even from the combined search box.
            if self.search.parts.active {
                self.search.parts.stop();
                self.search.parts.active = false;
            }
            self.find_tag(cx);
            return;
        }
        if self.search.parts.active {
            self.run_combined_search(cx);
            return;
        }
        if self.search.global {
            self.search.results = None;
            self.search.cursor = None;
            self.run_global(cx);
            return;
        }
        self.pc_query.cancel();
        if self.nothing_to_search() {
            // No query means no walk; keep an existing walk so typing again doesn't restart it.
            self.search.results = None;
            self.search.cursor = None;
            if self.search.root.is_some() {
                self.search
                    .service
                    .set_query("", crate::platform::sys::clock());
            }
            cx.notify();
            return;
        }
        let Some(root) = self
            .search
            .within
            .clone()
            .or_else(|| self.current_path().map(Path::to_path_buf))
        else {
            return;
        };
        let key = (root.clone(), self.display.show_hidden);
        crate::global_search::GlobalSearch::ensure_query_index(cx);
        self.watch_global(cx);
        self.pc_query.remember_index_ready(Self::computer_ready(cx));
        self.search.results = None;
        self.similar.restart_search();
        // Names as typed first; similar ones once asked for (#396, `explorer/similar.rs`).
        let query = self.search_query();
        if self.indexed_subfolders(cx) {
            self.search.service.stop();
            if self.search.root.as_ref() != Some(&key) {
                self.search.gone.clear();
            }
            self.search.root = Some(key);
            self.query_index(cx);
        } else if self.search.root.as_ref() == Some(&key) && query.content_needle().is_none() {
            self.search.service.set_parsed(query);
        } else {
            if crate::global_search::GlobalSearch::allowed(cx) {
                self.search
                    .service
                    .start_parsed(root, self.display.show_hidden, query);
            } else {
                self.search
                    .service
                    .start_recursive(root, self.display.show_hidden, query);
            }
            self.search.root = Some(key);
            self.search.gone.clear();
        }
        self.search.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.search.cursor = None;
        self.similar.unfocus();
    }

    // Only copy a bounded page from the UI-owned catalogue, after the debounce.
    // Invalid and hidden candidates do not count towards the result limit.
    fn tagged_paths(
        id: Option<iris_core::tags::TagId>,
        scope: Option<&str>,
        cursor: &mut Option<String>,
        cx: &gpui::App,
    ) -> (Vec<TagCandidate>, bool) {
        const PAGE: usize = 512;
        let (Some(tags), Some(id)) = (cx.try_global::<crate::tags::Tags>(), id) else {
            return (Vec::new(), true);
        };
        let mut paths = Vec::new();
        let mut last = None;
        let mut count = 0;
        for (key, item) in tags.items.after(cursor.as_deref()).take(PAGE) {
            count += 1;
            last = Some(key);
            if !item.gone
                && item.tags.contains(&id)
                && scope.is_none_or(|root| key != root && iris_core::path::key_within(key, root))
            {
                paths.push((item.path.clone(), item.file));
            }
        }
        *cursor = last.map(str::to_owned);
        (paths, count < PAGE)
    }

    fn find_tag(&mut self, cx: &mut Context<Self>) {
        self.pc_query.cancel();
        self.search.service.stop();
        self.search.root = None;
        self.search.results = None;
        self.search.cursor = None;
        self.search.gone.clear();
        self.similar.restart_search();
        self.search.scroll.scroll_to_item(0, ScrollStrategy::Top);
        let root = if self.search.global {
            PathBuf::new()
        } else {
            let Some(root) = self
                .search
                .within
                .clone()
                .or_else(|| self.current_path().map(Path::to_owned))
            else {
                return;
            };
            root
        };
        let name = self.query.trim()[4..].trim().trim_matches('"');
        let scope = (!self.search.global).then(|| iris_core::path::key(&root));
        let id = cx
            .try_global::<crate::tags::Tags>()
            .and_then(|s| iris_core::tags::named(&s.list, name))
            .map(|tag| tag.id);
        let fs = Arc::clone(&self.services.fs);
        let hidden = self.display.show_hidden;
        let generation = self.search.service.current_gen();
        self.search.tag_task = Some(cx.spawn(async move |this, cx| {
            let (tx, rx) = flume::bounded(1);
            {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(90))
                    .await;
            }
            let (feed, pages) = flume::bounded::<Vec<TagCandidate>>(1);
            super::spawn_thread("tag-search", move || {
                if let Some(results) = collect_tags(
                    pages.into_iter().flatten(),
                    fs.as_ref(),
                    hidden,
                    generation,
                    root,
                    || tx.is_disconnected(),
                ) {
                    let _ = tx.send(results);
                }
            });
            let mut cursor = None;
            loop {
                let (batch, done) =
                    cx.update(|cx| Self::tagged_paths(id, scope.as_deref(), &mut cursor, cx));
                if feed.send_async(batch).await.is_err() || done {
                    break;
                }
                // Yield between pages even when a sparse tag has no match in them.
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(1))
                    .await;
            }
            drop(feed);
            if let Ok(results) = rx.recv_async().await {
                let _ = this.update(cx, |this, cx| {
                    let results = this.arrange_results(results);
                    this.show_search_results(results);
                    cx.notify();
                });
            }
        }));
    }

    pub(super) fn handle_search(&mut self, results: SearchResults, cx: &mut Context<Self>) {
        if !self.search.mode
            || self.search.global
            || self.search.tag_task.is_some()
            || self.indexed_subfolders(cx)
            || results.generation != self.search.service.current_gen()
        {
            return;
        }
        if self.fall_back_to_similar(&results) {
            self.search.results = None;
            self.search.cursor = None;
            self.reset_search_pick();
            cx.notify();
            return;
        }
        let mut results = self.without_gone(results);
        self.keep_requested_hits(&mut results);
        let results = self.arrange_results(results);
        self.show_search_results(results);
        cx.notify();
    }

    /// Fresh results in the order the header chose (they arrive in relevance order). Sorting a
    /// few thousand hits takes about a millisecond, and only happens once a header was clicked.
    pub(crate) fn arrange_results(&mut self, mut results: SearchResults) -> SearchResults {
        self.search.relevance = None;
        if let Some(sort) = self.search.sort {
            self.search.relevance = Some(Arc::clone(&results.hits));
            results.hits = Arc::new(similar::sort_hits(&results.hits, results.similar, sort));
        }
        results
    }

    /// A search results header was clicked: sort by that column, flip it, or (a third click) go
    /// back to relevance. The results on screen are reordered without searching again, and the
    /// cursor stays on its hit.
    pub(crate) fn click_search_header(
        &mut self,
        column: iris_core::SearchColumn,
        cx: &mut Context<Self>,
    ) {
        let previous = iris_core::index_query::BestBy::from(self.search.sort);
        self.search.sort = iris_core::SearchSort::after_click(self.search.sort, column);
        if previous != self.search.sort.into() && self.needs_index_resort() {
            self.query_index(cx);
        }
        if self.search.parts.active {
            self.reorder_search_parts(cx);
            return;
        }
        let Some(results) = self.search.results.as_mut() else {
            cx.notify();
            return;
        };
        let at = self
            .search
            .cursor
            .and_then(|ix| results.hits.get(ix).cloned());
        let relevance = self
            .search
            .relevance
            .take()
            .unwrap_or_else(|| Arc::clone(&results.hits));
        match self.search.sort {
            Some(sort) => {
                results.hits = Arc::new(similar::sort_hits(&relevance, results.similar, sort));
                self.search.relevance = Some(relevance);
            }
            None => results.hits = relevance,
        }
        if let Some(hit) = at
            && let Some(ix) = results.hits.iter().position(|h| Arc::ptr_eq(h, &hit))
        {
            self.search.cursor = Some(ix);
            self.reveal_search_hit(ix);
        } else {
            self.search.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
        cx.notify();
    }

    pub(super) fn reveal_search_hit(&self, ix: usize) {
        self.search.scroll.scroll_to_item_with_offset(
            self.search_row_of(ix),
            ScrollStrategy::Nearest,
            usize::from(self.search.parts.has_section_headers()),
        );
    }

    fn gone_keys(&self) -> Vec<String> {
        self.search
            .gone
            .iter()
            .map(|g| iris_core::path::key(g))
            .collect()
    }

    /// Whether the hit (below `root`) was deleted or moved away using precomputed keys.
    fn hit_gone_with_keys(gone_keys: &[String], root: &Path, hit: &iris_core::SearchHit) -> bool {
        let path = root.join(&*hit.rel);
        let key = iris_core::path::key(&path);
        gone_keys.iter().any(|root_key| {
            key == *root_key
                || (key.len() > root_key.len()
                    && key.starts_with(root_key.as_str())
                    && (root_key.ends_with('\\') || key.as_bytes()[root_key.len()] == b'\\'))
        })
    }

    /// `results` without hits that were deleted or moved away (see `Search::gone`).
    pub(crate) fn without_gone(&self, mut results: SearchResults) -> SearchResults {
        for (from, to) in &self.search.renamed {
            rename_hits(&mut results.hits, &results.root, from, to);
        }
        if self.search.gone.is_empty() {
            return results;
        }
        let gone_keys = self.gone_keys();
        let split = results.hits.len().saturating_sub(results.similar);
        let mut kept = Vec::with_capacity(results.hits.len());
        let mut dropped = 0usize;
        let mut dropped_similar = 0usize;
        for (ix, hit) in results.hits.iter().enumerate() {
            if Self::hit_gone_with_keys(&gone_keys, &results.root, hit) {
                dropped += 1;
                if ix >= split {
                    dropped_similar += 1;
                }
            } else {
                kept.push(Arc::clone(hit));
            }
        }
        if dropped > 0 {
            results.similar = results.similar.saturating_sub(dropped_similar);
            results.matched = results
                .matched
                .saturating_sub(u32::try_from(dropped).unwrap_or(u32::MAX));
            results.hits = Arc::new(kept);
        }
        results
    }

    /// Keep the current snapshot in place, including when the new name no longer
    /// matches. The next query starts a fresh walk and applies its own filter.
    pub(super) fn rename_search_hit(&mut self, from: &Path, to: &Path, cx: &mut Context<Self>) {
        if !self.search.mode {
            return;
        }
        let Some(results) = self.search.results.as_mut() else {
            return;
        };
        let root = &results.root;
        let selected = self
            .search_pick
            .selection
            .names()
            .cloned()
            .collect::<Vec<_>>();
        let mut changed = rename_hits(&mut results.hits, root, from, to);
        if let Some(relevance) = &mut self.search.relevance {
            rename_hits(relevance, root, from, to);
        }
        if self.search.parts.active {
            changed |= self.search.parts.rename_hits(from, to);
        }
        if !changed {
            return;
        }
        if self.search_pick.picked && !selected.is_empty() {
            let selection = &mut self.search_pick.selection;
            let rebase = |name: Arc<str>| renamed_rel(root, &name, from, to).unwrap_or(name);
            let cursor = selection.cursor_name().cloned().map(rebase);
            selection.select_names(selected.into_iter().map(rebase));
            selection.set_cursor_name(cursor);
        }
        self.search.renamed.push((from.to_owned(), to.to_owned()));
        self.search.root = None;
        self.search.parts.invalidate_walk();
        self.sync_search_pick();
        cx.notify();
    }

    /// Items an operation deleted or moved away leave the search results now, and stay out of
    /// later results of the same walk.
    pub(crate) fn forget_search_hits(&mut self, removed: &[PathBuf], cx: &mut Context<Self>) {
        if removed.is_empty() || !self.search.mode {
            return;
        }
        self.search.gone.extend(removed.iter().cloned());
        if self.search.parts.active {
            self.forget_partition_hits(cx);
            return;
        }
        if let Some(results) = self.search.results.take() {
            let results = self.without_gone(results);
            // The relevance order loses them too.
            if let Some(relevance) = self.search.relevance.take() {
                let gone_keys = self.gone_keys();
                let kept: Vec<_> = relevance
                    .iter()
                    .filter(|hit| !Self::hit_gone_with_keys(&gone_keys, &results.root, hit))
                    .cloned()
                    .collect();
                self.search.relevance = Some(Arc::new(kept));
            }
            let len = results.hits.len();
            self.search.cursor = self
                .search
                .cursor
                .filter(|_| len > 0)
                .map(|ix| ix.min(len.saturating_sub(1)));
            self.search.results = Some(results);
            self.sync_search_pick();
        }
        cx.notify();
    }
}

/// Local walks use relative paths, indexed results use absolute paths. Preserve
/// that representation so an identically named hit in another directory stays distinct.
fn renamed_rel(root: &Path, rel: &str, from: &Path, to: &Path) -> Option<Arc<str>> {
    let path = Path::new(rel);
    let (from, to) = if path.is_absolute() {
        (from, to)
    } else {
        (from.strip_prefix(root).ok()?, to.strip_prefix(root).ok()?)
    };
    let tail = path.strip_prefix(from).ok()?;
    let new = if tail.as_os_str().is_empty() {
        to.to_owned()
    } else {
        to.join(tail)
    };
    Some(Arc::from(new.to_str()?))
}

pub(super) fn rename_hits(
    hits: &mut Arc<Vec<Arc<SearchHit>>>,
    root: &Path,
    from: &Path,
    to: &Path,
) -> bool {
    let mut changed = false;
    for ix in 0..hits.len() {
        let hit = &hits[ix];
        let Some(rel) = renamed_rel(root, &hit.rel, from, to) else {
            continue;
        };
        let entry = hit.entry.renamed(iris_core::tree::leaf(&rel));
        let snippet = hit.snippet.clone();
        Arc::make_mut(hits)[ix] = Arc::new(SearchHit {
            rel,
            entry,
            snippet,
        });
        changed = true;
    }
    changed
}

#[test]
fn tag_limit_counts_only_reachable_matches() {
    let fs = iris_core::fake::FakeFs::new();
    let dir = PathBuf::from(r"C:\tag-limit");
    fs.insert_many(&dir, 1);
    let limit = iris_core::search::MAX_HITS;
    // Repeat the candidate to keep the fake filesystem's linear lookup cheap.
    for extra in [0, 1] {
        let paths = std::iter::repeat_n((dir.join("absent"), None), 2).chain(std::iter::repeat_n(
            (dir.join("file_000000.txt"), None),
            limit + extra,
        ));
        let results = collect_tags(paths, fs.as_ref(), false, 1, dir.clone(), || false).unwrap();
        assert_eq!(results.hits.len(), limit);
        assert_eq!(results.truncated, extra == 1);
        assert_eq!(results.errors, 2);
    }
}
