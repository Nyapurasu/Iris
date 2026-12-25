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

pub(super) struct DraftWorkers {
    root: PathBuf,
    show_hidden: bool,
    listed_key: Option<(iris_core::Gen, u64)>,
    here: SearchService,
    below: SearchService,
    here_gen: iris_core::Gen,
    below_gen: iris_core::Gen,
    _forward: Task<()>,
}

impl DraftWorkers {
    fn new(
        this: gpui::WeakEntity<Explorer>,
        fs: Arc<dyn iris_core::Fs>,
        root: PathBuf,
        show_hidden: bool,
        listed: Option<(iris_core::Gen, u64, Arc<Vec<Entry>>)>,
        cx: &mut Context<Explorer>,
    ) -> Self {
        let (send, receive) = flume::unbounded::<(usize, SearchResults)>();
        let sink = |part: usize| {
            let send = send.clone();
            Arc::new(move |result: SearchResults| {
                let _ = send.send((part, result));
            }) as iris_core::search::SearchSink
        };
        let listed_key = listed.as_ref().map(|(g, ver, _)| (*g, *ver));
        let here = if let Some((_, _, entries)) = listed {
            SearchService::with_listed_folder(Arc::clone(&fs), sink(0), root.clone(), entries)
        } else {
            SearchService::with_depth(Arc::clone(&fs), sink(0), None, SearchDepth::Here)
        };
        let below = SearchService::with_filename_index(
            fs,
            sink(1),
            Arc::new(crate::global_search::indexed_tree),
            Arc::new(crate::global_search::indexed_filenames),
            SearchDepth::Below,
        );
        let forward = cx.spawn(async move |_, cx| {
            while let Ok((part, result)) = receive.recv_async().await {
                let hits = local_hits(&result, part);
                if this
                    .update(cx, |view, cx| {
                        view.publish_worker_draft(
                            part,
                            result.generation,
                            hits,
                            result.searching,
                            cx,
                        );
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            root,
            show_hidden,
            listed_key,
            here,
            below,
            here_gen: 0,
            below_gen: 0,
            _forward: forward,
        }
    }

    fn matches(
        &self,
        root: &Path,
        show_hidden: bool,
        listed_key: Option<(iris_core::Gen, u64)>,
    ) -> bool {
        iris_core::path::same(&self.root, root)
            && self.show_hidden == show_hidden
            && self.listed_key == listed_key
    }

    fn run(&mut self, query: &Query, indexed: bool) {
        if self.here_gen == 0 {
            self.here_gen =
                self.here
                    .start_direct(self.root.clone(), self.show_hidden, query.clone());
            self.here.set_result_limit(LIMIT);
        } else {
            self.here_gen = self.here.set_parsed(query.clone());
        }
        if indexed && query.content_needle().is_none() {
            if self.below_gen != 0 {
                self.below.stop();
                self.below_gen = 0;
            }
            return;
        }
        if self.below_gen == 0 {
            self.below_gen = if indexed {
                self.below
                    .start_parsed(self.root.clone(), self.show_hidden, query.clone())
            } else {
                self.below
                    .start_recursive_below(self.root.clone(), self.show_hidden, query.clone())
            };
            self.below.set_result_limit(LIMIT);
        } else {
            self.below_gen = self.below.set_parsed(query.clone());
        }
    }

    fn stop(&mut self) {
        self.here.stop();
        self.below.stop();
        // Stop drops the coordinator's active query. The next input must start
        // a fresh walk, since set_parsed only updates an existing one.
        self.here_gen = 0;
        self.below_gen = 0;
    }
}

pub(super) struct DraftSearch {
    pub(super) query: String,
    pub(super) virtual_page: bool,
    root: Option<PathBuf>,
    pub(super) pending: [bool; 3],
    computer: Option<Task<()>>,
    refresh_due: bool,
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
        self.top_row.draft_workers = None;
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
            pending: [root.is_some(), root.is_some(), GlobalSearch::allowed(cx)],
            sections: std::array::from_fn(|_| Vec::new()),
            hits: Arc::default(),
            task: None,
            computer: None,
            refresh_due: false,
            watch: None,
        });
        if query.trim().is_empty() || query.trim().starts_with("tag:") {
            if let Some(draft) = &mut self.top_row.draft {
                draft.pending.fill(false);
            }
            if let Some(workers) = self.top_row.draft_workers.as_mut() {
                workers.stop();
            }
            cx.notify();
            return;
        }
        self.delay_search_hint(cx);
        if let Some(root) = root {
            let task = cx.spawn(async move |this, cx| {
                if !cfg!(test) {
                    cx.background_executor()
                        .timer(Duration::from_millis(45))
                        .await;
                }
                let _ = this.update(cx, |view, cx| {
                    if view.top_row.draft_generation != generation {
                        return;
                    }
                    let Some(draft) = view.top_row.draft.as_ref() else {
                        return;
                    };
                    if draft.query.trim().is_empty() {
                        return;
                    }
                    let show_hidden = view.display.show_hidden;
                    let listed = view
                        .model
                        .as_ref()
                        .filter(|model| model.complete && iris_core::path::same(&root, &model.path))
                        .map(|model| (model.generation, model.version, Arc::clone(&model.entries)));
                    let listed_key = listed.as_ref().map(|(g, ver, _)| (*g, *ver));
                    let parsed = Query::parse(&draft.query, crate::platform::sys::clock());
                    let reuse = view
                        .top_row
                        .draft_workers
                        .as_ref()
                        .is_some_and(|w| w.matches(&root, show_hidden, listed_key));
                    if !reuse {
                        let fs = Arc::clone(&view.services.fs);
                        let weak = cx.entity().downgrade();
                        let workers =
                            DraftWorkers::new(weak, fs, root.clone(), show_hidden, listed, cx);
                        view.top_row.draft_workers = Some(workers);
                    }
                    if let Some(workers) = view.top_row.draft_workers.as_mut() {
                        workers.run(&parsed, GlobalSearch::allowed(cx));
                    }
                });
            });
            if let Some(draft) = self.top_row.draft.as_mut() {
                draft.task = Some(task);
            }
        } else {
            self.top_row.draft_workers = None;
        }
        self.watch_draft_index(cx);
        self.run_draft_computer(cx);
        cx.notify();
    }

    fn watch_draft_index(&mut self, cx: &mut Context<Self>) {
        GlobalSearch::ensure_query_index(cx);
        if let Some(index) = GlobalSearch::global(cx) {
            let active = GlobalSearch::allowed(cx);
            let mut version = (index.read(cx).revision, index.read(cx).results_version);
            let watch = cx.observe(&index, move |this, idx, cx| {
                let next = (idx.read(cx).revision, idx.read(cx).results_version);
                if version == next && active == GlobalSearch::allowed(cx) {
                    return;
                }
                let same_config = version.0 == next.0 && active == GlobalSearch::allowed(cx);
                version = next;
                if same_config
                    && let Some(draft) = this.top_row.draft.as_mut()
                    && draft.computer.is_some()
                {
                    draft.refresh_due = true;
                    return;
                }
                if active == GlobalSearch::allowed(cx) {
                    this.run_draft_computer(cx);
                } else if let Some(draft) = this.top_row.draft.as_ref() {
                    let (query, page) = (draft.query.clone(), draft.virtual_page);
                    this.top_row.draft_workers = None;
                    this.stage_search(query, page, cx);
                }
            });
            if let Some(draft) = self.top_row.draft.as_mut() {
                draft.watch = Some(watch);
            }
        }
    }

    fn run_draft_computer(&mut self, cx: &mut Context<Self>) {
        if !GlobalSearch::allowed(cx) {
            return;
        }
        let Some(draft) = self.top_row.draft.as_ref() else {
            return;
        };
        let input = iris_core::index_query::without_content(&draft.query);
        let exclude = draft.root.clone();
        let generation = self.top_row.draft_generation;
        let hidden = self.display.show_hidden;
        let indexed_below =
            exclude.is_some() && !iris_core::index_query::has_content_term(&draft.query);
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
                            index.read(cx).search_area(
                                input,
                                LIMIT,
                                false,
                                crate::global_search::SearchArea {
                                    best: iris_core::index_query::BestBy::default(),
                                    folder: exclude,
                                    show_hidden: hidden,
                                    below_only: false,
                                },
                                cx,
                            )
                        })
                    })
                    .ok()
                    .flatten();
                let mut found = if let Some(search) = search {
                    search.await
                } else {
                    crate::global_search::Found::default()
                };
                let below = found
                    .below
                    .take()
                    .map_or_default(|f| local_hits(&super::scope::to_results(*f, 0), 1));
                let hits = local_hits(&super::scope::to_results(found, 0), 2);
                let _ = this.update(cx, |this, cx| {
                    if indexed_below {
                        this.publish_draft(generation, 1, below, false, cx);
                    }
                    this.publish_draft(generation, 2, hits, false, cx);
                    if this.top_row.draft_generation == generation
                        && let Some(draft) = this.top_row.draft.as_mut()
                    {
                        draft.computer = None;
                        if draft.refresh_due {
                            this.run_draft_computer(cx);
                        }
                    }
                });
            }))
        };
        if let Some(draft) = self.top_row.draft.as_mut() {
            if task.is_none() {
                draft.pending[2] = false;
                if indexed_below {
                    draft.pending[1] = false;
                }
            }
            draft.refresh_due = false;
            draft.computer = task;
        }
    }
    pub(super) fn cancel_search_draft(&mut self, cx: &mut Context<Self>) -> bool {
        self.top_row.draft_workers = None;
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

    fn publish_worker_draft(
        &mut self,
        part: usize,
        worker_gen: iris_core::Gen,
        hits: Vec<DraftHit>,
        pending: bool,
        cx: &mut Context<Self>,
    ) {
        let matches = self.top_row.draft_workers.as_ref().is_some_and(|w| {
            let expected = if part == 0 { w.here_gen } else { w.below_gen };
            expected != 0 && expected == worker_gen
        });
        if !matches {
            return;
        }
        let generation = self.top_row.draft_generation;
        self.publish_draft(generation, part, hits, pending, cx);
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
