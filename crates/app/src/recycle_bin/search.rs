//! Metadata for the Recycle Bin search group, kept separately from the disk index.

use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use gpui::{App, AppContext, Context, Entity, Global};
use iris_core::filter::{FieldMatch, filter_fields};

use crate::shell::{RecycledItem, Shell};

struct Catalog(Entity<RecycleCatalog>);
impl Global for Catalog {}

// A live page already reloads after operations and activation. Its completed
// listing feeds search; don't ask the shell for a second listing in parallel.
#[derive(Default)]
struct Pages(Vec<gpui::WeakEntity<super::RecycleBin>>);
impl Global for Pages {}

#[derive(Default)]
pub(crate) struct SearchRows {
    pub(crate) items: Arc<Vec<RecycledItem>>,
    fields: OnceLock<Vec<[String; 2]>>,
}

#[derive(Default)]
pub(crate) struct RecycleCatalog {
    pub(crate) rows: Arc<SearchRows>,
    updated: Option<Instant>,
    task: Option<gpui::Task<()>>,
    dirty: bool,
}

impl RecycleCatalog {
    pub(super) fn page_opened(page: gpui::WeakEntity<super::RecycleBin>, cx: &mut App) {
        let pages = &mut cx.default_global::<Pages>().0;
        pages.retain(|p| p.upgrade().is_some());
        pages.push(page);
        if let Some(store) = cx.try_global::<Catalog>().map(|g| g.0.clone()) {
            store.update(cx, |catalog, _| {
                catalog.task = None;
                catalog.dirty = false;
            });
        }
    }

    fn live_page(cx: &App) -> Option<Entity<super::RecycleBin>> {
        cx.try_global::<Pages>()?
            .0
            .iter()
            .rev()
            .find_map(gpui::WeakEntity::upgrade)
    }

    pub(crate) fn request(shell: Arc<dyn Shell>, cx: &mut App) -> Entity<Self> {
        let existing = cx.try_global::<Catalog>().map(|global| global.0.clone());
        let store = existing.unwrap_or_else(|| {
            let store = cx.new(|_| Self::default());
            cx.set_global(Catalog(store.clone()));
            store
        });
        store.update(cx, |catalog, cx| {
            if let Some(page) = Self::live_page(cx) {
                let page = page.read(cx);
                if page.complete && page.pending_sort.is_none() {
                    catalog.set_items(Arc::clone(&page.items), cx);
                }
                return;
            }
            if catalog.task.is_none()
                && catalog
                    .updated
                    .is_none_or(|time| time.elapsed() > Duration::from_secs(15))
            {
                catalog.refresh(shell, cx);
            }
        });
        store
    }

    pub(crate) fn refresh_if_present(shell: Arc<dyn Shell>, cx: &mut App) {
        if Self::live_page(cx).is_some() {
            return;
        }
        let Some(store) = cx.try_global::<Catalog>().map(|g| g.0.clone()) else {
            return;
        };
        store.update(cx, |catalog, cx| catalog.refresh(shell, cx));
    }

    /// Activating a different window must also refresh a catalog supplied by
    /// a page in the background window.
    pub(crate) fn on_activation(shell: Arc<dyn Shell>, cx: &mut App) {
        if cx.try_global::<Catalog>().is_none() {
            return;
        }
        if let Some(page) = Self::live_page(cx) {
            page.update(cx, super::RecycleBin::refresh);
        } else {
            Self::refresh_if_present(shell, cx);
        }
    }

    pub(crate) fn use_listing(items: &Arc<Vec<RecycledItem>>, cx: &mut App) {
        if let Some(store) = cx.try_global::<Catalog>().map(|g| g.0.clone()) {
            store.update(cx, |catalog, cx| {
                catalog.task = None;
                catalog.dirty = false;
                catalog.set_items(Arc::clone(items), cx);
            });
        }
    }

    fn set_items(&mut self, items: Arc<Vec<RecycledItem>>, cx: &mut Context<Self>) {
        self.updated = Some(Instant::now());
        if Arc::ptr_eq(&self.rows.items, &items) {
            return;
        }
        self.rows = Arc::new(SearchRows {
            items,
            fields: OnceLock::new(),
        });
        cx.notify();
    }

    fn refresh(&mut self, shell: Arc<dyn Shell>, cx: &mut Context<Self>) {
        if self.task.is_some() {
            self.dirty = true;
            return;
        }
        let reader = std::sync::Arc::clone(&shell);
        let (send, receive) = flume::bounded(1);
        crate::explorer::spawn_thread("recycle-search-catalog", move || {
            let mut items = Vec::new();
            let result = reader.recycle_bin(&mut |mut batch| {
                if send.is_disconnected() {
                    return false;
                }
                items.append(&mut batch);
                true
            });
            if result.is_err() || send.is_disconnected() {
                return;
            }
            items.sort_by(|a, b| b.deleted.cmp(&a.deleted).then_with(|| a.name.cmp(&b.name)));
            let _ = send.send(items);
        });
        self.task = Some(cx.spawn(async move |store, cx| {
            let items = receive.recv_async().await;
            let _ = store.update(cx, |catalog, cx| {
                catalog.task = None;
                if std::mem::take(&mut catalog.dirty) {
                    catalog.refresh(shell, cx);
                } else if let Ok(items) = items {
                    catalog.set_items(Arc::new(items), cx);
                }
            });
        }));
    }
}

pub(in crate::recycle_bin) const FIELDS: &[FieldMatch] = &[FieldMatch::Fuzzy, FieldMatch::Words];

pub(crate) fn recycled_matches(rows: &SearchRows, query: &str) -> Vec<RecycledItem> {
    if query.trim().is_empty() {
        return Vec::new();
    }
    let fields = rows.fields.get_or_init(|| {
        rows.items
            .iter()
            .map(|item| [item.name.clone(), item.from.display().to_string()])
            .collect()
    });
    filter_fields(fields, FIELDS, query)
        .unwrap_or_default()
        .into_iter()
        .map(|ix| rows.items[ix].clone())
        .collect()
}
