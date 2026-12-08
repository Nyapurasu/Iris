//! Directory snapshot and archive-specific actions for the ordinary Explorer list.
use super::*;
use gpui::{Div, Stateful, WeakEntity};

pub(crate) enum ListAction {
    Open(usize),
    Leave(PathBuf, Option<Arc<str>>),
    Sort(SortSpec),
    Up,
    Copy,
    Paste,
    Extract,
    CopyPaths,
    Refresh,
    Test,
    History(bool),
    ClearSearch,
    Delete,
}
impl gpui::EventEmitter<ListAction> for Explorer {}

#[derive(Clone)]
pub(crate) struct ArchiveLocation {
    owner: WeakEntity<ArchivePage>,
    pub(crate) folder: String,
    pub(crate) entries: Arc<Vec<Entry>>,
    pub(crate) archive: PathBuf,
    pub(crate) searching: bool,
    pub(crate) forward: bool,
}

impl ArchiveLocation {
    pub(super) fn new(owner: WeakEntity<ArchivePage>, archive: PathBuf) -> Self {
        Self {
            owner,
            folder: String::new(),
            entries: Arc::default(),
            archive,
            searching: false,
            forward: false,
        }
    }
    pub(crate) fn can_add(&self, cx: &App) -> bool {
        self.owner
            .upgrade()
            .is_some_and(|owner| owner.read(cx).can_add())
    }

    pub(crate) fn item_events(
        &self,
        mut row: Stateful<Div>,
        folder: &str,
        ix: usize,
        allow_drag: bool,
        cx: &mut App,
    ) -> Stateful<Div> {
        let Some(page) = self.owner.upgrade() else {
            return row;
        };
        if allow_drag {
            let payload = ArchiveDrag::new(self.owner.clone(), folder.to_owned(), ix);
            row = row.on_drag(payload, |drag, grab, _, cx| drag.start(grab, cx));
        }
        page.update(cx, |page, cx| {
            let target = page
                .rows()
                .get(ix)
                .filter(|r| r.entry.is_dir_like())
                .map_or(folder, |r| &r.target)
                .to_owned();
            page.drop_here(row, target, cx)
        })
    }
}
impl ArchivePage {
    pub(super) fn sync_listing(&self, reset: bool, cx: &mut Context<Self>) {
        let entries = |folder: &str| {
            self.directory
                .entries
                .get(folder)
                .cloned()
                .unwrap_or_default()
        };
        let mut loc = ArchiveLocation::new(cx.weak_entity(), self.path.clone());
        loc.folder.clone_from(&self.folder);
        loc.searching = self.search.active();
        loc.forward = self.history.can_go_forward();
        loc.entries = if loc.searching {
            std::sync::Arc::clone(&self.search.entries)
        } else {
            entries(&self.folder)
        };
        self.list
            .update(cx, |list, cx| list.show_members(loc, self.sort, reset, cx));
    }

    pub(super) fn list_action(
        &mut self,
        action: &ListAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.modal_active() {
            return;
        }
        match action {
            ListAction::Open(ix) => self.activate(*ix, window, cx),
            ListAction::Leave(path, selection) => cx.emit(navigation::Navigation::Leave(
                path.clone(),
                selection.clone(),
            )),
            ListAction::Sort(sort) => self.change_sort(*sort, window, cx),
            ListAction::Up => self.up(cx),
            ListAction::Copy => self.copy_selected(window, cx),
            ListAction::Paste => self.paste(window, cx),
            ListAction::Extract => {
                let selected = self.selected_paths(cx);
                if !selected.is_empty() {
                    self.pick_destination(Some(selected.into_iter().collect()), window, cx);
                }
            }
            ListAction::CopyPaths => {
                let names = self.selected_paths(cx).join("\r\n");
                if !names.is_empty() {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(names));
                }
            }
            ListAction::Refresh => self.reload(None, window, cx),
            ListAction::Test => self.work(super::transfer::Retry::Test, window, cx),
            ListAction::Delete => self.confirm_delete(window, cx),
            ListAction::ClearSearch => self.clear_search(cx),
            ListAction::History(back) => {
                if !self.step(*back, cx) && *back {
                    cx.emit(navigation::Navigation::BackToFolder);
                }
            }
        }
    }
    pub(super) fn selected_paths(&self, cx: &App) -> Vec<String> {
        let selection = &self.list.read(cx).selection;
        self.rows()
            .iter()
            .filter(|row| selection.contains(&row.entry.name))
            .map(|row| row.target.clone())
            .collect()
    }

    pub(super) fn drag_rows<'a>(
        &self,
        folder: &str,
        rows: &'a [Row],
        ix: usize,
        cx: &App,
    ) -> Vec<&'a Row> {
        let selection = &self.list.read(cx).selection;
        if folder == self.folder
            && rows
                .get(ix)
                .is_some_and(|row| selection.contains(&row.entry.name))
        {
            rows.iter()
                .filter(|r| selection.contains(&r.entry.name))
                .collect()
        } else {
            rows.get(ix).into_iter().collect()
        }
    }
}
