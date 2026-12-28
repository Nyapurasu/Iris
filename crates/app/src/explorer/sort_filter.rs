//! What the list shows and in which order: sorting (inline, or in the background for large
//! folders) and the filter box and search on top of it.

use rust_i18n::t;
use std::sync::Arc;

use gpui::{Context, ScrollStrategy, Window};
use iris_core::filter::filter_by_query;
use iris_core::index_query::{Clock, Query};
use iris_core::service::resort;
use iris_core::{Entry, SortColumn, SortSpec};

use super::filters::{FilterKey, Filtered};
use super::{
    Explorer, FocusComputerSearch, FocusFilter, FocusSearch, INLINE_FILTER_MAX, ToggleSearchMode,
    ViewMode, groups,
};

/// When only folder sizes changed and the list is this small, resort inline (about 10k comparisons,
/// well under 1 ms).
const INLINE_SORT_MAX: usize = 1_000;

/// Returns a sorted copy. When sorting by size, `dir_sizes` supplies folder sizes.
fn sort_entries(
    entries: &[Entry],
    spec: SortSpec,
    dir_sizes: Option<&std::collections::HashMap<Arc<str>, u64>>,
) -> Vec<Entry> {
    match dir_sizes {
        Some(sizes) => spec.sorted_with_dir_sizes(entries, sizes),
        None => resort(entries, spec),
    }
}

impl Explorer {
    /// The user picked a sort (column header): show it and remember it for this folder.
    pub(crate) fn set_sort(&mut self, sort: SortSpec, cx: &mut Context<Self>) {
        if self.archive_location.is_some() {
            cx.emit(crate::workspace::archive_page::ListAction::Sort(sort));
            return;
        }
        self.apply_sort(sort, cx);
        self.remember_folder_view(cx);
    }

    /// The order the list is kept in: the chosen sort, plus the date sections while the list is
    /// grouped by a date with folders kept apart, so folders go into their date's section (#286).
    pub(crate) fn list_sort(&self) -> SortSpec {
        let grouped = self.display.group_rows && self.view_mode != ViewMode::Columns;
        let spec = SortSpec {
            sections: grouped.then(|| groups::day_buckets(self.services.shell.as_ref())),
            ..self.sort
        };
        if grouped && spec.mixed && spec.column == iris_core::sort::SortColumn::Size {
            SortSpec {
                mixed: false,
                always_first: true,
                ..self.sort
            }
        } else if spec.date_sections().is_some() {
            spec
        } else {
            self.sort
        }
    }

    /// Shows the list in `sort` without recording it anywhere (defaults, remembered views).
    pub(super) fn apply_sort(&mut self, sort: SortSpec, cx: &mut Context<Self>) {
        self.sort = sort;
        self.tree_resort();
        self.parent_resort();
        self.ensure_sorted(cx);
        cx.notify();
    }

    /// Resorts on the background executor if the list order doesn't match the chosen sort
    /// (100k items take tens of ms, too slow for the UI thread).
    ///
    /// Sorting by size uses the background-computed folder sizes (`explorer/sizes.rs`). Resort when
    /// sizes change or when the list changes, since listings from the service carry no folder
    /// sizes.
    pub(super) fn ensure_sorted(&mut self, cx: &mut Context<Self>) {
        let Some(model) = &self.model else { return };
        let want = self
            .sort
            .uses(SortColumn::Size)
            .then(|| self.folder_sizes.revision())
            .flatten();
        let have = self
            .resort
            .sizes
            .filter(|o| (o.0, o.1) == (model.generation, model.version))
            .map(|o| o.2);
        let want_type = self
            .sort
            .uses(SortColumn::Type)
            .then(iris_core::format::type_names_version);
        let list_sort = self.list_sort();
        let key = (model.generation, model.version, list_sort, want, want_type);
        // Column and direction already match; only folder sizes (or type names) are out of date.
        let only_sizes = model.sorted_by == list_sort;
        if (only_sizes && have == want && self.resort.type_names == want_type)
            || self.resort.inflight == Some(key)
        {
            return;
        }
        // The order was sorted by folder sizes, but for an older listing.
        let listing_changed = self
            .resort
            .sizes
            .is_some_and(|o| (o.0, o.1) != (model.generation, model.version));
        if only_sizes
            && self.sort.uses(SortColumn::Size)
            && !listing_changed
            && self.folder_sizes.computing()
        {
            // Folder sizes are still coming in: the rows keep their places (sizes fill in where
            // they are) and the list reorders once, when the last one is known. Reordering as
            // each arrived made the rows jump around under the pointer. Not when the listing
            // changed meanwhile (a fresh listing knows no folder sizes, so its folders come in
            // name order): that sorts once now with the sizes known so far.
            return;
        }
        let spec = list_sort;
        let sizes = want.map(|_| self.folder_sizes.snapshot());
        let (generation, version) = (model.generation, model.version);
        if only_sizes && model.entries.len() <= INLINE_SORT_MAX {
            // Small lists sort inline (under 1 ms) so a refresh doesn't briefly show name order.
            let sorted = sort_entries(&model.entries, spec, sizes.as_deref());
            self.apply_sorted(sorted, spec, want, want_type, cx);
            return;
        }
        self.resort.inflight = Some(key);
        let entries = Arc::clone(&model.entries);
        self.resort.task = Some(cx.spawn(async move |this, cx| {
            let sorted = cx
                .background_executor()
                .spawn(async move { sort_entries(&entries, spec, sizes.as_deref()) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.resort.inflight = None;
                if let Some(model) = this.model.as_ref()
                    && model.generation == generation
                    && model.version == version
                    && this.list_sort() == spec
                {
                    this.apply_sorted(sorted, spec, want, want_type, cx);
                    // The user changed the sort: keep the selected item on screen. Don't scroll
                    // when only folder sizes arrived.
                    if !only_sizes && let Some(ix) = this.cursor {
                        this.scroll_to_index(ix, ScrollStrategy::Nearest);
                    }
                }
                // Resort if anything changed or the sort was switched again meanwhile.
                this.ensure_sorted(cx);
            });
        }));
    }

    /// Swaps in the sorted list. `sizes_rev` is the folder size version used (`None` if unused).
    fn apply_sorted(
        &mut self,
        sorted: Vec<Entry>,
        spec: SortSpec,
        sizes_rev: Option<u64>,
        type_rev: Option<u32>,
        cx: &mut Context<Self>,
    ) {
        let Some(model) = self.model.as_mut() else {
            return;
        };
        model.replace_sorted(Arc::new(sorted), spec);
        self.resort.type_names = type_rev;
        self.resort.sizes = sizes_rev.map(|rev| (model.generation, model.version, rev));
        self.ensure_filtered(cx);
        self.resolve_cursor();
        self.keep_arrival_in_view();
        cx.notify();
    }

    /// The folder we came from was scrolled to when the list was first shown, in name order.
    /// Folder sizes then move it, so while they are still coming in each re-sort brings it back
    /// to the middle (#161). Stops once the sizes are all in, the sort no longer uses them, or
    /// the cursor moved elsewhere.
    fn keep_arrival_in_view(&mut self) {
        let Some(name) = self.arrival_focus.clone() else {
            return;
        };
        let Some(model) = self.model.as_ref() else {
            return;
        };
        let settled = !self.sort.uses(SortColumn::Size)
            || (self.folder_sizes.of(&model.path)
                && !self.folder_sizes.computing()
                && self.folder_sizes.revision().is_some());
        if settled {
            self.arrival_focus = None;
        }
        if self.selection.cursor_name() != Some(&name) {
            self.arrival_focus = None;
            return;
        }
        if let Some(ix) = self.cursor {
            self.scroll_to_index(ix, ScrollStrategy::Center);
        }
    }

    // ───────────────────────── Filter and search ─────────────────────────

    /// The displayed list: filter results when there's a query, otherwise the whole folder.
    pub(crate) fn view(&self) -> Option<Arc<Vec<Entry>>> {
        if let Some(location) = &self.archive_location {
            return Some(std::sync::Arc::clone(&location.entries));
        }
        let model = self.model.as_ref()?;
        if self.is_filtering()
            && let Some(f) = self
                .filter
                .result
                .as_ref()
                .filter(|f| f.key.0 == model.generation)
        {
            // Keep the previous result while the filter recomputes so the full list doesn't flash
            // back.
            return Some(Arc::clone(&f.entries));
        }
        if let Some(tree) = self.tree_view() {
            return Some(tree);
        }
        Some(Arc::clone(&model.entries))
    }

    /// No name and no filters to search for (blank, or `content:""` still being typed).
    pub(crate) fn nothing_to_search(&self) -> bool {
        // The clock only shifts date ranges, which doesn't change whether there are any.
        Query::parse(&self.query, Clock::default()).is_empty()
    }

    pub(super) fn is_filtering(&self) -> bool {
        !self.search.mode && !self.query.trim().is_empty()
    }

    pub(super) fn ensure_filtered(&mut self, cx: &mut Context<Self>) {
        if !self.is_filtering() {
            self.filter.clear();
            return;
        }
        let Some(model) = &self.model else { return };
        let key: FilterKey = (
            model.generation,
            model.version,
            model.sorted_by,
            self.query.clone(),
        );
        if self.filter.result.as_ref().is_some_and(|f| f.key == key)
            || self.filter.inflight.as_ref() == Some(&key)
        {
            return;
        }
        let entries = Arc::clone(&model.entries);
        let query = Query::parse(&self.query, crate::platform::sys::clock());
        if query.content_needle().is_some() {
            self.start_content_filter(key, entries, query, cx);
            return;
        }
        self.filter.content = None;
        if entries.len() <= INLINE_FILTER_MAX {
            let result = filter_by_query(&entries, &query).unwrap_or_default();
            self.filter.result = Some(Filtered {
                key,
                entries: Arc::new(result),
            });
            self.filter.inflight = None;
            self.filter.task = None;
            self.drop_filtered_out();
            return;
        }
        self.filter.inflight = Some(key.clone());
        self.filter.task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { filter_by_query(&entries, &query).unwrap_or_default() })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.filter.inflight = None;
                let current = this
                    .model
                    .as_ref()
                    .map(|m| (m.generation, m.version, m.sorted_by, this.query.clone()));
                if this.is_filtering() && current.as_ref() == Some(&key) {
                    this.filter.result = Some(Filtered {
                        key,
                        entries: Arc::new(result),
                    });
                    this.drop_filtered_out();
                    this.resolve_cursor();
                    cx.notify();
                }
                // Recompute if anything changed or the query was edited meanwhile.
                this.ensure_filtered(cx);
            });
        }));
    }

    /// A new filter result is on screen: items it hides leave the selection (and the cursor), so
    /// the selection bar, the preview and every action (delete, cut, drag, ...) only ever see
    /// visible items. They don't come back when the filter is cleared.
    pub(super) fn drop_filtered_out(&mut self) {
        if !self.is_filtering() {
            return;
        }
        if let Some(view) = self.view() {
            self.selection.retain_visible(&view);
            self.press.narrow_to = None;
        }
    }

    pub(super) fn on_query_changed(&mut self, cx: &mut Context<Self>) {
        // The first character: the scope chosen with the box empty starts searching (#795).
        if let Some(scope) = self.search.waiting
            && !self.nothing_to_search()
        {
            self.set_scope(scope, cx);
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
            cx.notify();
            return;
        }
        if self.search.mode {
            self.update_search(cx);
        } else {
            self.ensure_filtered(cx);
            self.resolve_cursor();
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
        cx.notify();
    }

    /// Clears the filter text and leaves search mode.
    pub(super) fn reset_filter(&mut self, cx: &mut Context<Self>) {
        self.top_row.draft = None;
        self.top_row.address_formats.clear();
        self.top_row.format_bar = crate::search_formats::Bar::default();
        self.clear_dropdown();
        self.query.clear();
        // A scope still waiting for the first character goes too, with its "Search in this
        // folder" root.
        if self.search.waiting.take().is_some() {
            self.search.within = None;
            self.refresh_placeholders(&rust_i18n::locale(), cx);
        }
        self.set_search_mode(false, cx);
        self.ensure_filtered(cx);
    }

    /// Input placeholders. They're set at creation, so reset them when the language or search mode
    /// changes.
    pub(super) fn refresh_placeholders(&mut self, locale: &str, cx: &mut Context<Self>) {
        let path = t!("address.placeholder", locale = locale).into_owned();
        self.path_bar
            .input
            .update(cx, |input, cx| input.set_placeholder(path, cx));
    }

    pub(crate) fn focus_filter(
        &mut self,
        _: &FocusFilter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_address_search(window, cx);
    }

    pub(crate) fn focus_search(
        &mut self,
        _: &FocusSearch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_address_search(window, cx);
    }

    pub(crate) fn focus_computer_search(
        &mut self,
        _: &FocusComputerSearch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_address_search(window, cx);
    }

    pub(super) fn toggle_search_mode(
        &mut self,
        _: &ToggleSearchMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_filter(&FocusFilter, window, cx);
    }
    pub(super) fn focus_filter_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_address_search(window, cx);
    }
}
