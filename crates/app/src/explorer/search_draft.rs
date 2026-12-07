//! The input popup queries independently of the pane's committed list and selection.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gpui::{Context, Subscription, Task};
use iris_core::Entry;
use iris_core::index_query::Query;
use iris_core::search::{SearchDepth, SearchResults, SearchService};

use super::Explorer;
use super::scope::Scope;
use crate::global_search::GlobalSearch;

pub(super) const LIMIT: usize = 16;

#[derive(Clone)]
pub(super) struct DraftHit {
    pub(super) path: PathBuf,
    pub(super) entry: Entry,
    pub(super) section: usize,
}

pub(super) struct DraftSearch {
    pub(super) query: String,
    pub(super) virtual_page: bool,
    root: Option<PathBuf>,
    pub(super) pending: [bool; 3],
    computer: Option<Task<()>>,
    watch: Option<Subscription>,
    sections: [Vec<DraftHit>; 3],
    pub(super) hits: Arc<Vec<DraftHit>>,
    task: Option<Task<()>>,
}

impl DraftSearch {
    fn replace(&mut self, section: usize, hits: Vec<DraftHit>) {
        self.sections[section] = hits;
        let merged = Arc::make_mut(&mut self.hits);
        merged.clear();
        for item in self.sections.iter().flatten() {
            if !merged
                .iter()
                .any(|hit| iris_core::path::same(&hit.path, &item.path))
            {
                merged.push(item.clone());
            }
        }
    }
}

impl Explorer {
    pub(crate) fn editing_query(&self) -> &str {
        self.top_row
            .draft
            .as_ref()
            .map_or(&self.query, |draft| &draft.query)
    }

    pub(super) fn commit_written_query(&mut self, cx: &mut Context<Self>) {
        if let Some(draft) = self.top_row.draft.take() {
            self.clear_dropdown();
            self.submit_search_draft(draft, cx);
        }
    }
    pub(super) fn stage_search(
        &mut self,
        query: String,
        virtual_page: bool,
        cx: &mut Context<Self>,
    ) {
        if self.quick_look.target.is_some() {
            self.close_quick_look(cx);
        }
        self.clear_dropdown();
        self.top_row.draft_generation = self.top_row.draft_generation.wrapping_add(1);
        let generation = self.top_row.draft_generation;
        let root = (!virtual_page)
            .then(|| {
                self.search
                    .within
                    .clone()
                    .or_else(|| self.current_path().map(Path::to_path_buf))
            })
            .flatten();
        self.top_row.draft = Some(DraftSearch {
            query: query.clone(),
            virtual_page,
            root: root.clone(),
            pending: [root.is_some(), root.is_some(), true],
            sections: std::array::from_fn(|_| Vec::new()),
            hits: Arc::default(),
            task: None,
            computer: None,
            watch: None,
        });
        if query.trim().is_empty() {
            cx.notify();
            return;
        }
        if let Some(root) = root {
            let listed = self
                .model
                .as_ref()
                .filter(|model| iris_core::path::same(&root, &model.path))
                .map(|model| Arc::clone(&model.entries));
            let fs = Arc::clone(&self.services.fs);
            let show_hidden = self.display.show_hidden;
            let query = Query::parse(&query, crate::platform::sys::clock());
            let task = cx.spawn(async move |this, cx| {
                if !cfg!(test) {
                    cx.background_executor()
                        .timer(Duration::from_millis(45))
                        .await;
                }
                let (send, receive) = flume::unbounded::<(usize, SearchResults)>();
                let sink = |part| {
                    let send = send.clone();
                    Arc::new(move |result| {
                        let _ = send.send((part, result));
                    }) as iris_core::search::SearchSink
                };
                let here = if let Some(entries) = listed {
                    SearchService::with_listed_folder(
                        Arc::clone(&fs),
                        sink(0),
                        root.clone(),
                        entries,
                    )
                } else {
                    SearchService::with_depth(Arc::clone(&fs), sink(0), None, SearchDepth::Here)
                };
                let below = SearchService::with_filename_index(
                    fs,
                    sink(1),
                    Arc::new(crate::global_search::indexed_tree),
                    Arc::new(crate::global_search::indexed_local_filenames),
                    SearchDepth::Below,
                );
                here.start_direct(root.clone(), show_hidden, query.clone());
                below.start_parsed(root, show_hidden, query);
                here.set_result_limit(LIMIT);
                below.set_result_limit(LIMIT);
                drop(send);
                while let Ok((part, result)) = receive.recv_async().await {
                    let hits = local_hits(&result, part);
                    if this
                        .update(cx, |view, cx| {
                            view.publish_draft(generation, part, hits, result.searching, cx);
                        })
                        .is_err()
                    {
                        break;
                    }
                }
                drop((here, below));
            });
            if let Some(draft) = self.top_row.draft.as_mut() {
                draft.task = Some(task);
            }
        }
        GlobalSearch::ensure_query_index(cx);
        if let Some(index) = GlobalSearch::global(cx) {
            let watch = cx.observe(&index, |this, _, cx| this.run_draft_computer(cx));
            if let Some(draft) = self.top_row.draft.as_mut() {
                draft.watch = Some(watch);
            }
        }
        self.run_draft_computer(cx);
        cx.notify();
    }

    fn run_draft_computer(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = self.top_row.draft.as_ref() else {
            return;
        };
        let input = iris_core::index_query::without_content(&draft.query);
        let exclude = draft.root.clone();
        let generation = self.top_row.draft_generation;
        let building = GlobalSearch::global(cx).is_some() && !Self::computer_ready(cx);
        let task = if input.trim().is_empty() {
            None
        } else {
            Some(cx.spawn(async move |this, cx| {
                if !cfg!(test) {
                    cx.background_executor()
                        .timer(Duration::from_millis(70))
                        .await;
                }
                let search = this
                    .update(cx, |_, cx| {
                        GlobalSearch::global(cx).and_then(|index| {
                            index
                                .read(cx)
                                .search_other_locations(input, LIMIT, exclude, cx)
                        })
                    })
                    .ok()
                    .flatten();
                let Some(search) = search else { return };
                let hits = local_hits(&super::scope::to_results(search.await, 0), 2);
                let _ = this.update(cx, |this, cx| {
                    this.publish_draft(generation, 2, hits, !Self::computer_ready(cx), cx);
                });
            }))
        };
        if let Some(draft) = self.top_row.draft.as_mut() {
            draft.pending[2] = task.is_some() && building;
            draft.computer = task;
        }
    }
    pub(super) fn cancel_search_draft(&mut self, cx: &mut Context<Self>) -> bool {
        if self.top_row.draft.take().is_none() {
            return false;
        }
        if self.quick_look.target.is_some() {
            self.close_quick_look(cx);
        }
        self.clear_dropdown();
        cx.notify();
        true
    }

    pub(super) fn submit_search_draft(&mut self, draft: DraftSearch, cx: &mut Context<Self>) {
        self.submit_file_query(draft.query, draft.virtual_page, cx);
    }

    pub(crate) fn submit_file_query(
        &mut self,
        query: String,
        virtual_page: bool,
        cx: &mut Context<Self>,
    ) {
        if query.trim().is_empty() {
            self.reset_filter(cx);
            return;
        }
        self.search.parts.virtual_page = virtual_page;
        self.query = query;
        if self.active_scope() == Scope::All {
            if self.search.waiting == Some(Scope::All) {
                self.search.waiting = None;
            }
            self.on_query_changed(cx);
        } else {
            self.set_scope(Scope::All, cx);
        }
    }

    fn publish_draft(
        &mut self,
        generation: u64,
        part: usize,
        hits: Vec<DraftHit>,
        pending: bool,
        cx: &mut Context<Self>,
    ) {
        if generation == self.top_row.draft_generation
            && let Some(draft) = &mut self.top_row.draft
        {
            draft.pending[part] = pending;
            draft.replace(part, hits);
            cx.notify();
        }
    }
}

fn local_hits(result: &SearchResults, section: usize) -> Vec<DraftHit> {
    result
        .hits
        .iter()
        .take(LIMIT)
        .map(|hit| DraftHit {
            path: result.root.join(hit.rel.as_ref()),
            entry: hit.entry.clone(),
            section,
        })
        .collect()
}
