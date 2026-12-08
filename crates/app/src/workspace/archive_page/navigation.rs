//! Archive address input and navigation, backed by the directory header already in memory.
use super::*;
use crate::text_input::{InputEvent, TextInput};
use gpui::ClickEvent;
use iris_core::{Location, NavKind};

pub(super) enum Navigation {
    Leave(PathBuf, Option<Arc<str>>),
    Open(PathBuf, String),
    BackToFolder,
    OpenPath(PathBuf),
    SearchComputer(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum InputKind {
    Path,
    Search,
}

pub(super) struct Address {
    pub(super) field: Entity<TextInput>,
    pub(super) kind: InputKind,
    _events: Subscription,
}

#[derive(Default)]
pub(super) struct Search {
    query: String,
    folder_state: Option<crate::explorer::ArchiveFolderState>,
    task: Option<gpui::Task<()>>,
    pub(super) rows: Vec<Row>,
    pub(super) entries: Arc<Vec<Entry>>,
}

impl Search {
    pub(super) fn active(&self) -> bool {
        !self.query.is_empty()
    }
}

impl ArchivePage {
    pub(super) fn move_to(&mut self, folder: String, cx: &mut Context<Self>) {
        self.land(folder, NavKind::New, cx);
    }

    fn land(&mut self, folder: String, kind: NavKind, cx: &mut Context<Self>) {
        self.history.commit(
            kind,
            Some(Location::Folder(PathBuf::from(&self.folder))),
            &Location::Folder(PathBuf::from(&folder)),
        );
        self.address = None;
        self.search = Search::default();
        self.folder = folder;
        self.sync_listing(true, cx);
        cx.notify();
    }

    pub(super) fn step(&mut self, back: bool, cx: &mut Context<Self>) -> bool {
        if self.search.active() && back {
            self.clear_search(cx);
            return true;
        }
        let kind = if back {
            NavKind::Back
        } else {
            NavKind::Forward
        };
        loop {
            let next = if back {
                self.history.back_target()
            } else {
                self.history.forward_target()
            };
            let Some(next) = next.cloned() else {
                return false;
            };
            let folder = next
                .as_folder()
                .map_or_else(String::new, |p| p.to_string_lossy().into_owned());
            if folder.is_empty() || self.directory.folders.contains_key(&folder) {
                self.land(folder, kind, cx);
                return true;
            }
            // A folder may have been deleted since it was visited.
            self.history.commit(kind, None, &next);
        }
    }

    pub(super) fn go_to_member(
        &mut self,
        member: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.reading {
            self.initial_member = Some(member);
            return;
        }
        let member = member.trim_end_matches('/');
        if member.is_empty() || self.directory.folders.contains_key(member) {
            self.move_to(member.to_owned(), cx);
        } else {
            if let Some(row) = self.file_member(member) {
                self.open(row.target.clone(), self.password.clone(), window, cx);
            } else {
                self.error = Some(t!("archive.member_unavailable").into_owned());
                cx.notify();
            }
        }
    }

    fn file_member(&self, member: &str) -> Option<&Row> {
        let (parent, name) = member.rsplit_once('/').unwrap_or(("", member));
        self.directory
            .folders
            .get(parent)?
            .iter()
            .find(|row| !row.entry.is_dir_like() && row.entry.name.as_ref() == name)
    }

    pub(super) fn edit_address(
        &mut self,
        kind: InputKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.modal_active() {
            return;
        }
        if let Some(address) = &self.address
            && address.kind == kind
        {
            window.focus(&address.field.read(cx).focus_handle(cx), cx);
            return;
        }
        let initial = if kind == InputKind::Search {
            self.search.query.clone()
        } else if self.folder.is_empty() {
            self.path.display().to_string()
        } else {
            self.path
                .join(self.folder.replace('/', "\\"))
                .display()
                .to_string()
        };
        let prompt = if kind == InputKind::Search {
            t!("archive.search")
        } else {
            t!("address.placeholder")
        };
        let field = cx.new(|cx| TextInput::new(prompt.into_owned(), cx));
        field.update(cx, |input, cx| {
            input.set_text(initial, cx);
            input.select_all_text(cx);
        });
        let events = cx.subscribe_in(
            &field,
            window,
            move |page, field, event: &InputEvent, window, cx| {
                match (kind, event) {
                    (_, InputEvent::Cancel) => {
                        if kind == InputKind::Search {
                            page.clear_search(cx);
                        }
                        page.address = None;
                        window.focus(&page.focus, cx);
                    }
                    (InputKind::Path, InputEvent::Changed) => return,
                    (InputKind::Path, InputEvent::Confirm) => {
                        let typed = field.read(cx).committed_text().trim().to_owned();
                        page.address = None;
                        window.focus(&page.focus, cx);
                        page.visit_address(&typed, window, cx);
                    }
                    (InputKind::Search, InputEvent::Changed | InputEvent::Confirm) => {
                        let query = field.read(cx).committed_text().trim().to_owned();
                        page.set_query(query, window, cx);
                        if matches!(event, InputEvent::Confirm) {
                            window.focus(&page.focus, cx);
                        }
                    }
                }
                cx.notify();
            },
        );
        window.focus(&field.read(cx).focus_handle(cx), cx);
        self.address = Some(Address {
            field,
            kind,
            _events: events,
        });
        cx.notify();
    }

    fn visit_address(&mut self, typed: &str, window: &mut Window, cx: &mut Context<Self>) {
        let typed = iris_core::path::unquote(typed);
        let path = PathBuf::from(typed);
        if let Ok(relative) = path.strip_prefix(&self.path) {
            self.go_to_member(relative.to_string_lossy().replace('\\', "/"), window, cx);
        } else if path.is_absolute() {
            let fs = self.list.read(cx).services.fs.clone();
            cx.spawn_in(window, async move |this, cx| {
                let resolved = cx
                    .background_executor()
                    .spawn(async move {
                        if let Some((archive, member)) =
                            archive_tools::address_archive(&path, |p| {
                                fs.stat(p).is_ok_and(|e| !e.is_dir_like())
                            })
                        {
                            Navigation::Open(archive, member)
                        } else {
                            Navigation::OpenPath(path)
                        }
                    })
                    .await;
                let _ = this.update(cx, |_, cx| cx.emit(resolved));
            })
            .detach();
        } else {
            let member = typed.replace('\\', "/");
            let relative = if self.folder.is_empty() || member.is_empty() {
                member.clone()
            } else {
                format!("{}/{member}", self.folder)
            };
            if self
                .directory
                .folders
                .contains_key(relative.trim_end_matches('/'))
                || self.file_member(&relative).is_some()
            {
                self.go_to_member(relative, window, cx);
            } else if member.is_empty()
                || self
                    .directory
                    .folders
                    .contains_key(member.trim_end_matches('/'))
                || self.file_member(&member).is_some()
                || member.contains('/')
            {
                self.go_to_member(member, window, cx);
            } else {
                self.edit_address(InputKind::Search, window, cx);
                if let Some(address) = &self.address {
                    address
                        .field
                        .update(cx, |input, cx| input.set_text(typed.to_owned(), cx));
                }
                self.set_query(typed.to_owned(), window, cx);
            }
        }
    }

    fn set_query(&mut self, query: String, window: &mut Window, cx: &mut Context<Self>) {
        if query == self.search.query {
            return;
        }
        if query.is_empty() {
            self.restore_folder_listing(cx);
            return;
        }
        if !self.search.active() {
            self.search.folder_state = Some(self.list.read(cx).archive_folder_state());
        }
        self.search.query = query;
        self.search.rows.clear();
        self.search.entries = Arc::default();
        self.sync_listing(true, cx);
        self.refresh_query(window, cx);
    }

    fn restore_folder_listing(&mut self, cx: &mut Context<Self>) {
        if !self.search.active() {
            return;
        }
        let state = std::mem::take(&mut self.search).folder_state;
        self.sync_listing(true, cx);
        if let Some(state) = state {
            self.list
                .update(cx, |list, cx| list.restore_archive_folder(state, cx));
        }
    }

    pub(super) fn clear_search(&mut self, cx: &mut Context<Self>) {
        if self
            .address
            .as_ref()
            .is_some_and(|address| address.kind == InputKind::Search)
        {
            self.address = None;
        }
        self.restore_folder_listing(cx);
    }

    pub(super) fn refresh_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.task = None;
        if !self.search.active() {
            return;
        }
        let directory = self.directory.clone();
        let sort = self.sort;
        let query = self.search.query.clone();
        self.search.task = Some(cx.spawn_in(window, async move |page, cx| {
            if !cfg!(test) {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(150))
                    .await;
            }
            let (rows, entries) = cx
                .background_executor()
                .spawn(async move {
                    let query = query.to_lowercase().replace('\\', "/");
                    let words: Vec<_> = query.split_whitespace().collect();
                    let mut rows: Vec<_> = directory
                        .folders
                        .values()
                        .flatten()
                        .filter_map(|row| {
                            let name = row.target.to_lowercase();
                            words.iter().all(|word| name.contains(word)).then(|| Row {
                                entry: Entry::new(
                                    row.target.as_str(),
                                    row.entry.kind,
                                    row.entry.size,
                                    None,
                                    row.entry.attributes,
                                ),
                                target: row.target.clone(),
                            })
                        })
                        .collect();
                    let keys = iris_core::sort::TypeKeys::for_entries(
                        &sort,
                        rows.iter().map(|r| &r.entry),
                    );
                    rows.sort_unstable_by(|a, b| sort.compare_with(&a.entry, &b.entry, &keys));
                    let entries = Arc::new(rows.iter().map(|row| row.entry.clone()).collect());
                    (rows, entries)
                })
                .await;
            let _ = page.update(cx, |page, cx| {
                page.search.rows = rows;
                page.search.entries = entries;
                page.sync_listing(false, cx);
                cx.notify();
            });
        }));
    }

    pub(super) fn search_computer(&self, cx: &mut Context<Self>) {
        if !self.modal_active() {
            cx.emit(Navigation::SearchComputer(self.search.query.clone()));
        }
    }

    pub(super) fn search_button(&self, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        crate::explorer::ghost_button(
            "archive-search",
            crate::assets::Icon::Search,
            !self.modal_active(),
            t!("archive.search"),
            cx.listener(|page, _: &ClickEvent, window, cx| {
                page.edit_address(InputKind::Search, window, cx)
            }),
        )
    }
}
