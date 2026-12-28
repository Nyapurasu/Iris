//! The combined search keeps each producer's snapshot and virtualizes the section controls
//! alongside the displayed hits. All item actions still use the ordinary search result list.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{AnyElement, ClickEvent, Context, Pixels, ScrollStrategy, div, prelude::*, px, svg};
use iris_core::search::{IndexScope, SearchDepth};
use iris_core::{SearchResults, SearchService};
use rust_i18n::t;

use super::scope::Scope;
use super::{AppEvent, Explorer, Services};
use crate::a11y::A11yExt as _;
use crate::assets::Icon;
use crate::keynav::KeyStop as _;
use crate::theme;

const INITIAL: usize = 200;
const PAGE: usize = 1_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Partition {
    Here,
    Below,
    Computer,
}

impl Partition {
    pub(super) const ALL: [Self; 3] = [Self::Here, Self::Below, Self::Computer];

    pub(super) const fn index(self) -> usize {
        match self {
            Self::Here => 0,
            Self::Below => 1,
            Self::Computer => 2,
        }
    }

    pub(super) fn label(self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::Here => Scope::Here.label(),
            Self::Below => Scope::Subfolders.label(),
            Self::Computer => Scope::Computer.label(),
        }
    }
}

#[derive(Default)]
struct Section {
    result: Option<SearchResults>,
    ordered: Option<Arc<Vec<Arc<iris_core::SearchHit>>>>,
    pending: bool,
    collapsed: bool,
    limit: usize,
    /// Range in the shared list of visible hits, without header or more rows.
    hits: Range<usize>,
    /// Position of this section's header in the virtual list.
    header: Option<usize>,
    more: bool,
}

pub(super) enum PartRow {
    Header(Partition),
    Hit(usize),
    More(Partition),
    RecycleHeader,
    RecycleItem(usize),
}

type ListingVersion = (iris_core::Gen, u64);

pub(super) struct SearchParts {
    pub(super) active: bool,
    pub(super) virtual_page: bool,
    root: Option<PathBuf>,
    walk_key: Option<(PathBuf, bool, Option<ListingVersion>)>,
    below_key: Option<(PathBuf, bool)>,
    query: String,

    here: SearchService,
    below: SearchService,
    sections: [Section; 3],
    len: usize,
    recycled: Vec<crate::shell::RecycledItem>,
    recycle_header: Option<usize>,
    recycle_more: bool,
    recycle_limit: usize,
    recycle_watch: Option<gpui::Subscription>,
    recycle_task: Option<gpui::Task<()>>,
}

impl SearchParts {
    pub(super) fn new(services: &Services, events: &flume::Sender<AppEvent>) -> Self {
        let sink = |part| {
            let events = events.clone();
            Arc::new(move |results| {
                let _ = events.send(AppEvent::SearchPart(part, results));
            }) as iris_core::search::SearchSink
        };
        Self {
            active: false,
            virtual_page: false,
            root: None,
            walk_key: None,
            below_key: None,
            query: String::new(),

            here: SearchService::with_depth(
                Arc::clone(&services.fs),
                sink(Partition::Here),
                None,
                SearchDepth::Here,
            ),
            below: SearchService::with_filename_index(
                Arc::clone(&services.fs),
                sink(Partition::Below),
                Arc::new(crate::global_search::indexed_tree),
                Arc::new(crate::global_search::indexed_filenames),
                SearchDepth::Below,
            ),
            sections: std::array::from_fn(|_| Section::default()),
            len: 0,
            recycled: Vec::new(),
            recycle_header: None,
            recycle_more: false,
            recycle_limit: INITIAL,
            recycle_watch: None,
            recycle_task: None,
        }
    }

    pub(super) fn stop(&mut self) {
        self.here.stop();
        self.below.stop();
        self.root = None;
        self.walk_key = None;
        self.below_key = None;
        self.query.clear();

        self.sections = std::array::from_fn(|_| Section::default());
        self.len = 0;
        self.recycled.clear();
        self.recycle_header = None;
        self.recycle_watch = None;
        self.recycle_task = None;
    }

    fn section(&self, part: Partition) -> &Section {
        &self.sections[part.index()]
    }

    fn section_mut(&mut self, part: Partition) -> &mut Section {
        &mut self.sections[part.index()]
    }

    pub(super) const fn row_count(&self) -> usize {
        self.len
    }

    pub(super) fn computer_limit(&self) -> usize {
        self.section(Partition::Computer)
            .limit
            .max(self.section(Partition::Below).limit)
            .max(PAGE)
    }

    pub(super) fn excluded_root(&self) -> Option<PathBuf> {
        self.root.clone()
    }

    pub(super) const fn has_section_headers(&self) -> bool {
        self.active
    }
    pub(super) fn rename_hits(&mut self, from: &Path, to: &Path) -> bool {
        let mut changed = false;
        for section in &mut self.sections {
            if let Some(result) = &mut section.result {
                changed |= super::search::rename_hits(&mut result.hits, &result.root, from, to);
                if let Some(ordered) = &mut section.ordered {
                    super::search::rename_hits(ordered, &result.root, from, to);
                }
            }
        }
        changed
    }

    pub(super) fn invalidate_walk(&mut self) {
        self.walk_key = None;
        self.below_key = None;
    }

    pub(super) fn part_row(&self, row: usize) -> Option<PartRow> {
        if !self.has_section_headers() {
            return (row < self.len).then_some(PartRow::Hit(row));
        }
        if let Some(header) = self.recycle_header
            && row >= header
        {
            return if row == header {
                Some(PartRow::RecycleHeader)
            } else if row < header + 1 + self.recycle_limit.min(self.recycled.len()) {
                Some(PartRow::RecycleItem(row - header - 1))
            } else if self.recycle_more && row + 1 == self.len {
                Some(PartRow::RecycleItem(self.recycle_limit))
            } else {
                None
            };
        }
        for part in Partition::ALL {
            let section = self.section(part);
            let Some(header) = section.header else {
                continue;
            };
            if row == header {
                return Some(PartRow::Header(part));
            }
            if let Some(offset) = row.checked_sub(header + 1) {
                if offset < section.hits.len() {
                    return Some(PartRow::Hit(section.hits.start + offset));
                }
                if offset == section.hits.len() && section.more {
                    return Some(PartRow::More(part));
                }
            }
        }
        None
    }

    pub(super) fn row_of_hit(&self, hit: usize) -> usize {
        self.sections
            .iter()
            .find_map(|section| {
                let header = section.header?;
                section
                    .hits
                    .contains(&hit)
                    .then(|| header + 1 + hit - section.hits.start)
            })
            .unwrap_or(hit)
    }

    /// The last heading above the viewport stays at its top until the next
    /// heading pushes it away. At exact row boundaries the list draws its own.
    fn sticky_at(&self, offset: Pixels, height: Pixels) -> Option<(Partition, Pixels)> {
        let mut next = self.recycle_header.map(|row| height * row as f32);
        if next.is_some_and(|top| top <= offset) {
            return None;
        }
        for part in Partition::ALL.into_iter().rev() {
            let Some(row) = self.section(part).header else {
                continue;
            };
            let top = height * row as f32;
            if top == offset {
                return None;
            }
            if top < offset {
                let shift = next.map_or(px(0.), |y| (y - offset - height).min(px(0.)));
                return Some((part, shift));
            }
            next = Some(top);
        }
        None
    }
}

impl Explorer {
    pub(super) fn run_combined_search(&mut self, cx: &mut Context<Self>) {
        self.delay_search_hint(cx);
        if self.nothing_to_search() {
            self.search.parts.stop();
            self.pc_query.cancel();
            self.search.results = None;
            self.search.cursor = None;
            cx.notify();
            return;
        }
        let query = self.search_query();
        let root = (!self.search.parts.virtual_page)
            .then(|| {
                self.search
                    .within
                    .clone()
                    .or_else(|| self.current_path().map(Path::to_path_buf))
            })
            .flatten();
        let show_hidden = self.display.show_hidden;
        let parts = &mut self.search.parts;
        // Reuse the complete folder snapshot, just as the live suggestions do.
        let listing = self.model.as_ref().filter(|model| {
            model.complete
                && root
                    .as_ref()
                    .is_some_and(|path| iris_core::path::same(path, &model.path))
        });
        let version = listing.map(|model| (model.generation, model.version));
        let key = root
            .as_ref()
            .map(|root| (root.clone(), show_hidden, version));
        let new_query = parts.query != self.query;
        parts.query.clone_from(&self.query);
        for section in &mut parts.sections {
            section.result = None;
            section.ordered = None;
            section.pending = false;
            if new_query {
                section.collapsed = false;
                section.limit = INITIAL;
            }
        }
        parts.root = root;
        if let Some(root) = &parts.root {
            if parts.walk_key == key {
                parts.here.set_parsed(query);
            } else if let Some(model) = listing {
                parts.here.start_listed(
                    root.clone(),
                    show_hidden,
                    query,
                    Arc::clone(&model.entries),
                );
            } else {
                parts.here.start_parsed(root.clone(), show_hidden, query);
            }
            parts
                .here
                .set_result_limit(parts.section(Partition::Here).limit.max(PAGE));
            parts.section_mut(Partition::Here).pending = true;
        } else {
            parts.here.stop();
            parts.below.stop();
        }
        parts.walk_key = key;
        self.search.results = None;
        self.search.cursor = None;
        self.search.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.search.parts.recycle_limit = INITIAL;
        self.search.parts.recycled.clear();
        self.refresh_combined_index(cx);
        if !crate::global_search::GlobalSearch::allowed(cx) {
            self.search.parts.recycle_task = None;
            self.search.parts.recycle_watch = None;
            return;
        }
        let catalog = crate::recycle_bin::RecycleCatalog::request(
            std::sync::Arc::clone(&self.services.shell),
            cx,
        );
        if self.search.parts.recycle_watch.is_none() {
            self.search.parts.recycle_watch = Some(cx.observe(&catalog, |this, catalog, cx| {
                this.refresh_recycle_matches(&catalog, cx);
            }));
        }
        self.refresh_recycle_matches(&catalog, cx);
    }

    fn refresh_recycle_matches(
        &mut self,
        catalog: &gpui::Entity<crate::recycle_bin::RecycleCatalog>,
        cx: &mut Context<Self>,
    ) {
        if !self.search.parts.active {
            return;
        }
        let query = self.query.clone();
        let items = std::sync::Arc::clone(&catalog.read(cx).rows);
        let matches = cx
            .background_executor()
            .spawn(async move { crate::recycle_bin::recycled_matches(&items, &query) });
        self.search.parts.recycle_task = Some(cx.spawn(async move |view, cx| {
            let items = matches.await;
            let _ = view.update(cx, |this, cx| {
                this.search.parts.recycled = items;
                this.publish_parts(cx);
            });
        }));
    }

    pub(super) fn refresh_combined_index(&mut self, cx: &mut Context<Self>) {
        let query = self.search_query();
        crate::global_search::GlobalSearch::ensure_query_index(cx);
        let parts = &mut self.search.parts;
        let below = parts.section_mut(Partition::Below);
        below.result = None;
        below.ordered = None;
        below.pending = false;
        let computer = parts.section_mut(Partition::Computer);
        computer.result = None;
        computer.ordered = None;
        computer.pending = false;
        if let Some(root) = &parts.root
            && (!crate::global_search::GlobalSearch::allowed(cx)
                || query.content_needle().is_some())
        {
            let key = (root.clone(), self.display.show_hidden);
            if parts.below_key.as_ref() == Some(&key) {
                parts.below.set_parsed(query);
            } else {
                if crate::global_search::GlobalSearch::allowed(cx) {
                    parts
                        .below
                        .start_parsed(root.clone(), self.display.show_hidden, query);
                } else {
                    parts.below.start_recursive_below(
                        root.clone(),
                        self.display.show_hidden,
                        query,
                    );
                }
                parts.below_key = Some(key);
            }
            parts
                .below
                .set_result_limit(parts.section(Partition::Below).limit.max(PAGE));
            parts.section_mut(Partition::Below).pending = true;
        } else {
            parts.below.stop();
            parts.below_key = None;
        }
        self.watch_global(cx);
        self.run_global(cx);
        self.publish_parts(cx);
    }

    pub(super) fn indexed_below(&mut self, found: crate::global_search::Found) {
        let parts = &self.search.parts;
        if parts.below_key.is_none()
            && let Some(root) = parts.root.clone()
        {
            let results = super::scope::relative_results(found, parts.below.current_gen(), root);
            self.store_part(Partition::Below, results);
        }
    }

    pub(super) fn combined_computer_pending(&mut self, pending: bool, cx: &mut Context<Self>) {
        let section = self.search.parts.section_mut(Partition::Computer);
        let finished = section.pending && !pending;
        section.pending = pending && section.result.is_none();
        // When the index was disabled or has no task to return, the last
        // snapshot still says "searching" until it is explicitly republished.
        if finished {
            self.publish_parts(cx);
        }
    }

    pub(super) fn search_part_result(
        &mut self,
        part: Partition,
        results: SearchResults,
        cx: &mut Context<Self>,
    ) {
        let parts = &self.search.parts;
        if !parts.active
            || match part {
                Partition::Here => results.generation != parts.here.current_gen(),
                Partition::Below => results.generation != parts.below.current_gen(),
                Partition::Computer => false,
            }
        {
            return;
        }
        self.store_part(part, results);
        self.publish_parts(cx);
    }

    fn store_part(&mut self, part: Partition, results: SearchResults) {
        let searching = results.searching;
        let results = self.without_gone(results);
        let section = self.search.parts.section_mut(part);
        section.pending = searching;
        section.ordered = self
            .search
            .sort
            .map(|sort| Arc::new(super::similar::sort_hits(&results.hits, 0, sort)));
        section.result = Some(results);
    }

    pub(super) fn forget_partition_hits(&mut self, cx: &mut Context<Self>) {
        for part in Partition::ALL {
            if let Some(result) = self.search.parts.section_mut(part).result.take() {
                let kept = self.without_gone(result);
                self.search.parts.section_mut(part).result = Some(kept);
            }
        }
        self.reorder_search_parts(cx);
    }

    pub(super) fn reorder_search_parts(&mut self, cx: &mut Context<Self>) {
        let sort = self.search.sort;
        for section in &mut self.search.parts.sections {
            section.ordered =
                section.result.as_ref().zip(sort).map(|(result, sort)| {
                    Arc::new(super::similar::sort_hits(&result.hits, 0, sort))
                });
        }
        self.publish_parts(cx);
    }

    fn publish_parts(&mut self, cx: &mut Context<Self>) {
        let include_pc = crate::global_search::GlobalSearch::allowed(cx);
        let parts = &mut self.search.parts;
        let mut hits = Vec::new();
        let mut rows = 0;
        let mut matched = 0_u32;
        let searching = parts.sections.iter().any(|section| section.pending);
        let mut scanned = 0_u64;
        let mut errors = 0_u32;
        let mut read = 0_u64;
        let mut unread = 0_u64;
        let mut truncated = false;
        let mut contents = false;

        for (part, section) in Partition::ALL.into_iter().zip(&mut parts.sections) {
            section.hits = hits.len()..hits.len();
            section.header = None;
            section.more = false;
            if (parts.root.is_none() && part != Partition::Computer)
                || (!include_pc && part == Partition::Computer)
            {
                continue;
            }
            section.header = Some(rows);
            rows += 1;
            if let Some(result) = &section.result {
                matched = matched.saturating_add(result.matched);
                scanned = scanned.saturating_add(result.scanned);
                errors = errors.saturating_add(result.errors);
                read = read.saturating_add(result.read);
                unread = unread.saturating_add(result.unread);
                contents |= result.contents;
                truncated |= result.truncated;
                if !section.collapsed {
                    let ordered = section.ordered.as_ref().unwrap_or(&result.hits);
                    let limit = section.limit.max(INITIAL);
                    section.hits.end += limit.min(ordered.len());
                    hits.extend(ordered.iter().take(limit).cloned());
                    rows += section.hits.len();
                    section.more = section.hits.len() < result.matched as usize && !section.pending;
                    rows += usize::from(section.more);
                }
            }
        }
        if !include_pc {
            parts.recycled.clear();
        }
        let listed = parts.recycled.len().min(parts.recycle_limit);
        parts.recycle_more = listed < parts.recycled.len();
        parts.recycle_header = (listed > 0).then_some(rows);
        if listed > 0 {
            rows += 1 + listed + usize::from(parts.recycle_more);
        }
        parts.len = rows;
        let results = SearchResults {
            generation: self.search.service.current_gen(),
            root: parts.root.clone().unwrap_or_default(),
            hits: Arc::new(hits),
            matched: matched.saturating_add(parts.recycled.len() as u32),
            scanned,
            errors,
            searching,
            truncated,
            contents,
            index_scope: IndexScope::for_fallback(
                parts
                    .section(Partition::Below)
                    .result
                    .as_ref()
                    .is_some_and(SearchResults::index_unavailable),
            ),
            read,
            unread,
            similar: 0,
        };
        self.show_search_results(results);
        cx.notify();
    }

    pub(in crate::explorer) fn recycle_search_row(
        &self,
        index: Option<usize>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let parts = &self.search.parts;
        let row = div()
            .flex()
            .items_center()
            .w_full()
            .h(self.row_height())
            .gap(theme::s_8())
            .px(theme::s_8());
        let Some(index) = index else {
            return row
                .pl(theme::list_inset() + theme::s_8())
                .pr(super::layout::list_right_inset() + theme::s_8())
                .bg(theme::menu_bg())
                .when(theme::acrylic(), |d| d.backdrop_blur(theme::acrylic_blur()))
                .text_color(theme::text_muted())
                .child(
                    t!(
                        "scope.part_header",
                        name = t!("recycle.title"),
                        count = iris_core::format::format_count(parts.recycled.len())
                    )
                    .into_owned(),
                )
                .into_any_element();
        };
        if index == parts.recycle_limit {
            let label = t!(
                "scope.part_more",
                count = iris_core::format::format_count(parts.recycled.len())
            )
            .into_owned();
            return row
                .id("search-recycle-more")
                .a11y_button(label.clone())
                .key_stop()
                .child(label)
                .on_click(cx.listener(|view, _: &ClickEvent, _, cx| {
                    view.search.parts.recycle_limit += PAGE;
                    view.publish_parts(cx);
                }))
                .into_any_element();
        }
        let item = &parts.recycled[index];
        let id = item.now.clone();
        let name = item.name.clone();
        let location = t!("recycle.title").into_owned();
        let from = item.from.display().to_string();
        row.id(("search-recycle-item", index))
            .debug_selector(move || format!("search-recycle-item-{index}"))
            .a11y_button(crate::a11y::item_label(&name, &[&location, &from]))
            .key_stop()
            .cursor_pointer()
            .hover(|s| s.bg(theme::wash()))
            .child(crate::assets::tinted(
                Icon::Trash,
                theme::icon_sm(),
                theme::text_muted(),
            ))
            .child(div().flex_1().min_w_0().truncate().child(name))
            .child(div().text_color(theme::text_muted()).child(location))
            .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                cx.emit(super::ExplorerEvent::OpenRecycledItem(id.clone()));
            }))
            .into_any_element()
    }

    fn activate_part(&mut self, part: Partition, more: bool, cx: &mut Context<Self>) {
        let target = self.search.parts.section_mut(part);
        let header = target.header;
        if more {
            let count = target
                .result
                .as_ref()
                .map_or(0, |result| result.matched as usize);
            target.limit = (target.limit.saturating_add(PAGE)).min(count);
            let limit = target.limit;
            if target
                .result
                .as_ref()
                .is_some_and(|result| result.hits.len() < limit)
            {
                target.pending = true;
                match part {
                    Partition::Here => self.search.parts.here.set_result_limit(limit),
                    Partition::Below if self.search.parts.below_key.is_none() => {
                        self.run_global(cx);
                    }
                    Partition::Below => self.search.parts.below.set_result_limit(limit),
                    Partition::Computer => self.run_global(cx),
                }
            }
        } else {
            target.collapsed = !target.collapsed;
        }
        self.publish_parts(cx);
        if let Some(row) = header {
            self.search
                .scroll
                .scroll_to_item(row, ScrollStrategy::Nearest);
        }
    }

    pub(in crate::explorer) fn part_control(
        &self,
        part: Partition,
        more: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let section = self.search.parts.section(part);
        let count = iris_core::format::format_count(
            section.result.as_ref().map_or(0, |r| r.matched as usize),
        );
        let label = if more {
            t!("scope.part_more", count = count).into_owned()
        } else {
            t!("scope.part_header", name = part.label(), count = count).into_owned()
        };
        let icon = if more { Icon::Plus } else { Icon::ChevronRight };
        let expanded = !more && !section.collapsed;
        let button = div()
            .id((
                (if more {
                    "section-more"
                } else {
                    "section-heading"
                }),
                part.index(),
            ))
            .debug_selector(move || {
                format!(
                    "search-part-{}-{}",
                    part.index(),
                    if more { "more" } else { "title" }
                )
            })
            .a11y_button(label.clone())
            .when(!more, |d| d.aria_expanded(expanded))
            .key_stop()
            .h(self.row_height())
            .w_full()
            .flex()
            .items_center()
            .gap(theme::s_6())
            .when(more, |d| d.px(theme::s_8()).bg(theme::paper()))
            .when(!more, |d| {
                d.pl(theme::list_inset() + theme::s_8())
                    .pr(super::layout::list_right_inset() + theme::s_8())
            })
            .hover(|d| d.bg(theme::wash()))
            .cursor_pointer()
            .child(
                svg()
                    .path(icon.path())
                    .size(theme::icon_sm())
                    .text_color(theme::text_muted())
                    .when(expanded, |d| {
                        d.with_transformation(gpui::Transformation::rotate(gpui::radians(
                            std::f32::consts::FRAC_PI_2,
                        )))
                    }),
            )
            .child(div().flex_1().min_w_0().truncate().child(label))
            .when(
                !more && section.pending && self.search.hint_delay.is_none(),
                |d| {
                    d.child(
                        div()
                            .text_color(theme::text_muted())
                            .child(t!("list.searching").into_owned()),
                    )
                },
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.activate_part(part, more, cx);
            }));
        if more {
            return button.into_any_element();
        }
        // Hover replaces the button's background with a translucent wash.
        // Keep a separate surface between it and the scrolling file rows.
        div()
            .w_full()
            .h(self.row_height())
            .bg(theme::menu_bg())
            .when(theme::acrylic(), |d| d.backdrop_blur(theme::acrylic_blur()))
            .occlude()
            .on_mouse_move(cx.listener(|this, _, _, cx| {
                this.press.hover_pick = None;
                cx.stop_propagation();
            }))
            .child(button)
            .into_any_element()
    }

    pub(super) fn sticky_part(&self, cx: &mut Context<Self>) -> Option<(Partition, AnyElement)> {
        if !self.search.parts.active {
            return None;
        }
        let height = self.row_height();
        let offset =
            -crate::media::clamped_scroll_offset(&self.search.scroll.0.borrow().base_handle).y;
        let (part, shift) = self.search.parts.sticky_at(offset, height)?;
        let heading = div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(height + shift)
            .overflow_hidden()
            .debug_selector(|| "sticky-search-heading".to_owned())
            .child(
                div()
                    .absolute()
                    .top(shift)
                    .left_0()
                    .right_0()
                    .child(self.part_control(part, false, cx)),
            )
            .into_any_element();
        Some((part, heading))
    }
}
