//! A folder listing backed by archive metadata. It never has a filesystem path or a directory watcher.
use super::{Arc, Context, Entry, Explorer, SortSpec};
use crate::workspace::archive_page::ArchiveLocation;

pub(crate) struct ArchiveFolderState {
    selection: iris_core::Selection,
    cursor: Option<Arc<str>>,
    top_row: usize,
}

impl Explorer {
    pub(crate) fn archive_folder_state(&self) -> ArchiveFolderState {
        let scroll = self.scroll.0.borrow();
        let top_row = scroll
            .last_item_size
            .filter(|size| size.item.height > gpui::px(0.))
            .map_or(0, |size| {
                (-crate::media::clamped_scroll_offset(&scroll.base_handle).y / size.item.height)
                    .max(0.) as usize
            });
        ArchiveFolderState {
            selection: self.selection.clone(),
            cursor: self
                .cursor
                .and_then(|i| self.view()?.get(i).map(|e| std::sync::Arc::clone(&e.name))),
            top_row,
        }
    }

    pub(crate) fn restore_archive_folder(
        &mut self,
        state: ArchiveFolderState,
        cx: &mut Context<Self>,
    ) {
        let Some(location) = &self.archive_location else {
            return;
        };
        self.selection = state.selection;
        self.selection.retain_existing(&location.entries);
        self.cursor = state
            .cursor
            .and_then(|name| location.entries.iter().position(|e| e.name == name));
        self.scroll.scroll_to_item_strict(
            state.top_row.min(location.entries.len().saturating_sub(1)),
            gpui::ScrollStrategy::Top,
        );
        cx.notify();
    }

    pub(crate) fn archive_width(&mut self, width: gpui::Pixels, cx: &mut Context<Self>) {
        if self.measured.pane_width != width {
            self.measured.pane_width = width;
            cx.notify();
        }
    }

    pub(crate) fn show_members(
        &mut self,
        location: ArchiveLocation,
        sort: SortSpec,
        reset: bool,
        cx: &mut Context<Self>,
    ) {
        let cursor = self
            .cursor
            .and_then(|i| self.view()?.get(i).map(|e| std::sync::Arc::clone(&e.name)));
        self.sort = sort;
        if reset {
            self.selection.clear();
            self.cursor = None;
            self.press = super::Press::default();
            self.marquee = None;
            self.scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
        } else {
            self.selection.retain_existing(&location.entries);
            self.cursor =
                cursor.and_then(|name| location.entries.iter().position(|e| e.name == name));
        }
        self.archive_location = Some(location);
        cx.notify();
    }
    pub(super) fn archive_icons(
        &self,
        entries: &[Entry],
        range: std::ops::Range<usize>,
        tile: Option<crate::theme::Tile>,
        cx: &mut Context<Self>,
    ) -> Vec<Option<Arc<gpui::RenderImage>>> {
        use crate::media::MediaKey;
        let keys = entries[range.start.min(entries.len())..range.end.min(entries.len())]
            .iter()
            .map(|entry| {
                let size = f32::from(tile.map_or_else(crate::theme::icon, |t| {
                    if entry.is_dir_like() { t.image } else { t.icon }
                }));
                let key = if entry.is_dir_like() {
                    MediaKey::windows_folder(size, self.measured.ui_scale)
                } else {
                    MediaKey::windows_type(entry.extension(), size, self.measured.ui_scale)
                };
                (if tile.is_some() { key.grid_icon() } else { key }, None)
            })
            .collect::<Vec<_>>();
        let id = cx.entity_id();
        self.media
            .update(cx, |store, cx| store.window_icons(id, &keys, cx))
    }
}
