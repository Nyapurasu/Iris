//! Metadata for the Recycle Bin search group, kept separately from the disk index.

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{App, AppContext, Context, Entity, Global};
use iris_core::filter::{FieldMatch, filter_fields};

use crate::shell::{RecycledItem, Shell};

struct Catalog(Entity<RecycleCatalog>);
impl Global for Catalog {}

#[derive(Default)]
pub(crate) struct RecycleCatalog {
    pub(crate) items: Arc<Vec<RecycledItem>>,
    updated: Option<Instant>,
    task: Option<gpui::Task<()>>,
    dirty: bool,
}

impl RecycleCatalog {
    pub(crate) fn request(shell: Arc<dyn Shell>, cx: &mut App) -> Entity<Self> {
        let existing = cx.try_global::<Catalog>().map(|global| global.0.clone());
        let store = existing.unwrap_or_else(|| {
            let store = cx.new(|_| Self::default());
            cx.set_global(Catalog(store.clone()));
            store
        });
        store.update(cx, |catalog, cx| {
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
        let Some(store) = cx.try_global::<Catalog>().map(|g| g.0.clone()) else {
            return;
        };
        store.update(cx, |catalog, cx| catalog.refresh(shell, cx));
    }

    pub(crate) fn use_listing(items: &Arc<Vec<RecycledItem>>, cx: &mut App) {
        if let Some(store) = cx.try_global::<Catalog>().map(|g| g.0.clone()) {
            store.update(cx, |catalog, cx| {
                catalog.task = None;
                catalog.dirty = false;
                catalog.items = Arc::clone(items);
                catalog.updated = Some(Instant::now());
                cx.notify();
            });
        }
    }

    fn set_items(&mut self, items: Vec<RecycledItem>, cx: &mut Context<Self>) {
        self.items = Arc::new(items);
        self.updated = Some(Instant::now());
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
            let _ = reader.recycle_bin(&mut |mut batch| {
                items.append(&mut batch);
                true
            });
            items.sort_by(|a, b| b.deleted.cmp(&a.deleted).then_with(|| a.name.cmp(&b.name)));
            let _ = send.send(items);
        });
        self.task = Some(cx.spawn(async move |store, cx| {
            let items = receive.recv_async().await.unwrap_or_default();
            let _ = store.update(cx, |catalog, cx| {
                catalog.task = None;
                if std::mem::take(&mut catalog.dirty) {
                    catalog.refresh(shell, cx);
                } else {
                    catalog.set_items(items, cx);
                }
            });
        }));
    }
}

pub(in crate::recycle_bin) const FIELDS: &[FieldMatch] = &[FieldMatch::Fuzzy, FieldMatch::Words];

pub(crate) fn recycled_matches(items: &[RecycledItem], query: &str) -> Vec<RecycledItem> {
    let fields = items
        .iter()
        .map(|item| {
            [
                std::borrow::Cow::Borrowed(item.name.as_str()),
                item.from.to_string_lossy(),
            ]
        })
        .collect::<Vec<_>>();
    filter_fields(&fields, FIELDS, query)
        .unwrap_or_default()
        .into_iter()
        .map(|ix| items[ix].clone())
        .collect()
}
