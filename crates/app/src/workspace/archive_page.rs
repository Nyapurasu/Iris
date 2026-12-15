//! Archive-backed navigation and file operations for an Iris tab.

mod destination;
mod edits;
mod listing;
mod menu;
mod mutation;
mod navigation;
pub(crate) use listing::{ArchiveLocation, ListAction};
mod transfer;
pub(crate) use transfer::{ArchiveDrag, Export, Staged};
mod view;
use crate::explorer::Explorer;
use destination::Destination;
use iris_core::{Entry, EntryKind, SortSpec};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use gpui::{
    AnyElement, App, Context, Entity, EntityId, FocusHandle, Focusable, KeyDownEvent, Subscription,
    Window, div, prelude::*,
};
use iris_core::archive::{ArchiveItem, ArchiveKind, ArchiveListing};
use rust_i18n::t;

use super::{Workspace, pages::Owner};
use crate::archive_password::{ArchivePasswordDialog, ArchivePasswordEvent};
use crate::archive_tools::{self, ArchiveError};
use crate::shell::Shell;

const MAX_ITEMS: usize = 50_000;

#[derive(Clone)]
struct Row {
    entry: Entry,
    target: String,
}

#[derive(Clone, Default)]
struct Directory {
    folders: HashMap<String, Vec<Row>>,
    entries: HashMap<String, Arc<Vec<Entry>>>,
    truncated: bool,
    encrypted: bool,
    read_only: bool,
    stamp: Option<(u64, std::time::SystemTime)>,
}

impl Directory {
    fn new(list: ArchiveListing, sort: SortSpec) -> Self {
        let mut directory = Self {
            encrypted: list.encrypted,
            read_only: list.split,
            truncated: !list.complete || list.items.len() < list.files.saturating_add(list.dirs),
            ..Self::default()
        };
        let mut known = HashSet::new();
        for ArchiveItem { path, size, is_dir } in list.items {
            if iris_core::archive::safe_relative_path(path.as_bytes(), &|_| String::new()).is_none()
            {
                continue;
            }
            let parts: Vec<_> = path
                .split('/')
                .filter(|p| !p.is_empty() && *p != ".")
                .take(65)
                .collect();
            if parts.is_empty() || parts.len() > 64 {
                continue;
            }
            let mut parent = String::new();
            for (index, name) in parts.iter().enumerate() {
                let folder = index + 1 < parts.len() || is_dir;
                let child = if parent.is_empty() {
                    (*name).to_owned()
                } else {
                    format!("{parent}/{name}")
                };
                if known.insert((child.clone(), folder)) {
                    if known.len() > MAX_ITEMS {
                        directory.truncated = true;
                        directory.sort(sort);
                        return directory;
                    }
                    if folder {
                        directory.folders.entry(child.clone()).or_default();
                    }
                    directory.folders.entry(parent).or_default().push(Row {
                        entry: Entry::new(
                            *name,
                            if folder {
                                EntryKind::Dir
                            } else {
                                EntryKind::File
                            },
                            if folder { 0 } else { size },
                            None,
                            0,
                        ),
                        target: if folder { child.clone() } else { path.clone() },
                    });
                }
                parent = child;
            }
        }
        directory.sort(sort);
        directory
    }

    fn sort(&mut self, sort: SortSpec) {
        let keys = iris_core::sort::TypeKeys::for_entries(
            &sort,
            self.folders.values().flatten().map(|row| &row.entry),
        );
        for (folder, rows) in &mut self.folders {
            rows.sort_unstable_by(|a, b| sort.compare_with(&a.entry, &b.entry, &keys));
            self.entries.insert(
                folder.clone(),
                Arc::new(rows.iter().map(|row| row.entry.clone()).collect()),
            );
        }
    }
}

pub(super) struct ArchiveTab {
    pub(super) owner: Owner,
    _changed: Subscription,
    _navigate: Subscription,
    pub(super) name: String,
    pub(super) path: PathBuf,
    page: Entity<ArchivePage>,
    pub(super) visible: bool,
}

impl ArchiveTab {
    pub(super) fn focus(&self, cx: &App) -> FocusHandle {
        self.page.read(cx).focus.clone()
    }
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "independent options may be active together"
)]
struct ArchivePage {
    list: Entity<Explorer>,
    _list_changed: Subscription,
    _list_actions: Subscription,
    host: Entity<Explorer>,
    encoding: archive_tools::NameEncoding,
    edits: std::collections::VecDeque<edits::PendingEdit>,
    read_only_edits: std::collections::VecDeque<(String, PathBuf)>,
    edit_focus: FocusHandle,
    address: Option<navigation::Address>,
    address_width: std::rc::Rc<std::cell::Cell<gpui::Pixels>>,
    history: iris_core::History,
    initial_member: Option<String>,
    search: navigation::Search,
    mutation: mutation::Mutation,
    mutation_focus: FocusHandle,
    mutation_return: Option<FocusHandle>,
    show_encodings: bool,
    encoding_motion: crate::motion::DropdownMotion<()>,

    destination: Option<(Entity<Destination>, Subscription)>,
    focus: FocusHandle,
    add_focus: FocusHandle,
    path: PathBuf,
    kind: ArchiveKind,
    shell: Arc<dyn Shell>,
    directory: Arc<Directory>,
    sort: SortSpec,
    sorting: bool,
    folder: String,

    reading: bool,
    opening: bool,
    work_meter: Option<Arc<transfer::WorkMeter>>,
    notice: Option<String>,
    pending_add: Option<(transfer::Incoming, String)>,
    retry: Option<transfer::Retry>,
    error: Option<String>,
    password: Option<String>,
    prompt: Option<(Entity<ArchivePasswordDialog>, Subscription)>,
}

impl gpui::EventEmitter<navigation::Navigation> for ArchivePage {}

impl ArchivePage {
    pub(super) fn address_width(&self) -> gpui::Pixels {
        self.address_width.get()
    }

    fn reload(&mut self, password: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if self.reading || self.opening {
            return;
        }
        if self.sorting {
            return;
        }
        let sort = self.sort;
        self.reading = true;
        self.error = None;
        let path = self.path.clone();
        let kind = self.kind;
        let encoding = self.encoding;
        let shell = Arc::clone(&self.shell);
        let (tx, rx) = flume::bounded(1);
        let password = password.or_else(|| self.password.clone());
        crate::platform::spawn_thread("archive-list", move || {
            let before = std::fs::metadata(&path).ok();
            let result = archive_tools::list_path_with_password(
                kind,
                &path,
                MAX_ITEMS,
                &|bytes| encoding.decode(&*shell, bytes),
                password.as_deref(),
            )
            .map(|list| {
                let mut directory = Directory::new(list, sort);
                if let Ok(after) = std::fs::metadata(&path) {
                    directory.read_only |= after.permissions().readonly();
                    directory.stamp = before.and_then(|before| {
                        let modified = after.modified().ok()?;
                        (before.len() == after.len() && before.modified().ok() == Some(modified))
                            .then_some((after.len(), modified))
                    });
                }
                Arc::new(directory)
            })
            .map_err(|e| archive_tools::password_error(kind, e));
            let _ = tx.send((result, password));
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = rx.recv_async().await;
            let _ = this.update_in(cx, |page, window, cx| {
                page.reading = false;
                match result {
                    Ok((Ok(directory), password)) => {
                        page.directory = directory;
                        if page.directory.truncated {
                            page.notice =
                                Some(t!("archive.list_truncated", count = MAX_ITEMS).into_owned());
                        }
                        page.password = password;
                        if !page.directory.folders.contains_key(&page.folder) {
                            page.folder.clear();
                        }
                        page.sync_listing(true, cx);
                        if let Some(member) = page.initial_member.take() {
                            page.go_to_member(member, window, cx);
                        } else {
                            page.refresh_query(window, cx);
                        }
                    }
                    Ok((
                        Err(error @ (ArchiveError::Encrypted | ArchiveError::WrongPassword)),
                        _,
                    )) => {
                        page.password = None;
                        page.directory = Arc::default();
                        page.folder.clear();
                        page.sync_listing(true, cx);
                        page.error = Some(error.to_string());
                        page.ask_password(
                            None,
                            matches!(error, ArchiveError::WrongPassword),
                            window,
                            cx,
                        );
                    }
                    Ok((Err(error), _)) => page.error = Some(error.to_string()),
                    Err(_) => page.error = Some(t!("archive.component_error").into_owned()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn rows(&self) -> &[Row] {
        if self.search.active() {
            return &self.search.rows;
        }
        self.directory
            .folders
            .get(&self.folder)
            .map_or(&[], Vec::as_slice)
    }

    fn up(&mut self, cx: &mut Context<Self>) {
        if self.folder.is_empty() {
            if let Some(parent) = self.path.parent() {
                cx.emit(navigation::Navigation::Leave(parent.to_owned(), None));
            }
        } else {
            self.move_to(
                self.folder
                    .rsplit_once('/')
                    .map_or("", |(parent, _)| parent)
                    .to_owned(),
                cx,
            );
        }
    }

    fn activate(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.rows().get(index).cloned() else {
            return;
        };
        if row.entry.is_dir_like() {
            self.move_to(row.target, cx);
        } else {
            self.open(row.target, self.password.clone(), window, cx);
        }
    }

    fn open(
        &mut self,
        member: String,
        password: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.opening || self.reading {
            return;
        }
        self.notice = None;
        self.opening = true;
        self.error = None;
        let (tx, rx) = flume::bounded(1);
        let shell = Arc::clone(&self.shell);
        let path = self.path.clone();
        let kind = self.kind;
        let encoding = self.encoding;
        let writable = self.read_only_reason().is_none() && password.is_none();
        let name = member.clone();
        let meter = self.begin_work(cx);
        crate::platform::spawn_thread("archive-member", move || {
            let result = archive_tools::open_member(
                &*shell,
                &path,
                kind,
                &name,
                encoding,
                password.as_deref(),
                writable,
                &meter.view.cancel,
                &|progress| meter.progress(progress),
            )
            .map_err(|e| archive_tools::password_error(kind, e));
            let _ = tx.send((result, password));
        });
        let archive = self.path.clone();
        let editor_shell = Arc::clone(&self.shell);
        cx.spawn_in(window, async move |this, cx| {
            let result = rx.recv_async().await.map(|(result, password)| {
                let result = result.map(|editable| {
                    if let Some(copy) = editable {
                        Self::watch_edit(copy, archive, encoding, editor_shell, this.clone(), cx);
                    }
                });
                (result, password)
            });
            let _ = this.update_in(cx, |page, window, cx| {
                page.opening = false;
                page.work_meter = None;
                match result {
                    Ok((Ok(()), password)) => {
                        if let Some(password) = password {
                            page.password = Some(password);
                        }
                    }
                    Ok((
                        Err(error @ (ArchiveError::Encrypted | ArchiveError::WrongPassword)),
                        _,
                    )) => {
                        page.ask_password(
                            Some(member),
                            matches!(error, ArchiveError::WrongPassword),
                            window,
                            cx,
                        );
                    }
                    Ok((Err(error), _)) => page.error = Some(error.to_string()),
                    Err(_) => page.error = Some(t!("archive.component_error").into_owned()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn ask_password(
        &mut self,
        member: Option<String>,
        wrong: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = member
            .as_deref()
            .and_then(|name| name.rsplit('/').next())
            .map_or_else(
                || {
                    self.path
                        .file_name()
                        .unwrap_or(self.path.as_os_str())
                        .to_string_lossy()
                        .into_owned()
                },
                str::to_owned,
            );
        let dialog = cx.new(|cx| ArchivePasswordDialog::new(name, wrong, window, cx).for_member());
        let subscription = cx.subscribe_in(&dialog, window, move |page, _, event, window, cx| {
            page.prompt = None;
            window.focus(&page.focus, cx);
            if let ArchivePasswordEvent::Submit(password) = event {
                if let Some(retry) = page.retry.take() {
                    page.password = Some(password.clone());
                    page.work(retry, window, cx);
                } else if let Some(member) = &member {
                    page.open(member.clone(), Some(password.clone()), window, cx);
                } else {
                    page.reload(Some(password.clone()), window, cx);
                }
            } else {
                page.retry = None;
            }
            cx.notify();
        });
        self.prompt = Some((dialog, subscription));
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.prompt.is_some() || self.destination.is_some() || self.pending_add.is_some() {
            return;
        }
        match event.keystroke.key.as_str() {
            "escape" if self.show_encodings => {
                self.show_encodings = false;
                window.focus(&self.focus, cx);
                cx.notify();
            }
            "v" if event.keystroke.modifiers.control => self.paste(window, cx),
            "c" if event.keystroke.modifiers.control => self.copy_selected(window, cx),
            "backspace" if !self.folder.is_empty() => self.up(cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn change_sort(&mut self, sort: SortSpec, window: &mut Window, cx: &mut Context<Self>) {
        if self.sorting || self.reading {
            return;
        }
        self.sorting = true;
        let mut directory = Arc::clone(&self.directory);
        cx.spawn_in(window, async move |this, cx| {
            let directory = cx
                .background_executor()
                .spawn(async move {
                    Arc::make_mut(&mut directory).sort(sort);
                    directory
                })
                .await;
            let _ = this.update_in(cx, |page, window, cx| {
                page.directory = directory;
                page.sort = sort;
                page.refresh_query(window, cx);
                page.sync_listing(false, cx);
                page.sorting = false;
                cx.notify();
            });
        })
        .detach();
    }

    fn pick_destination(
        &mut self,
        selection: Option<HashSet<String>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.destination.is_some() || self.prompt.is_some() || self.reading || self.opening {
            return;
        }
        let dialog = cx.new(|cx| Destination::new(&self.path, selection.is_some(), window, cx));
        let events = cx.subscribe_in(
            &dialog,
            window,
            move |page, _, path: &Option<PathBuf>, window, cx| {
                page.destination = None;
                window.focus(&page.focus, cx);
                if let Some(dest) = path {
                    page.host.update(cx, |view, cx| {
                        view.extract_archive_to(
                            page.path.clone(),
                            dest.clone(),
                            None,
                            page.password.clone(),
                            page.encoding,
                            selection.clone(),
                            cx,
                        );
                    });
                }
                cx.notify();
            },
        );
        self.destination = Some((dialog, events));
        cx.notify();
    }
}

impl Workspace {
    pub(super) fn archive_dialog(&self, cx: &mut gpui::App) -> Option<AnyElement> {
        let entity = self.tabs[self.active]
            .panes
            .iter()
            .filter_map(|pane| self.archive_tab(pane.view.entity_id()))
            .map(|tab| &tab.page)
            .find(|entity| {
                let page = entity.read(cx);
                page.pending_add.is_some()
                    || page.prompt.is_some()
                    || page.destination.is_some()
                    || page.mutation.is_open()
            })?
            .clone();
        if entity.read(cx).mutation.is_open() {
            return entity.update(cx, |page, cx| page.mutation_dialog(cx));
        }
        if entity.read(cx).pending_add.is_some() {
            return entity.update(cx, |p, cx| p.add_dialog(cx));
        }
        let page = entity.read(cx);
        page.prompt
            .as_ref()
            .map(|(dialog, _)| dialog.clone().into_any_element())
            .or_else(|| {
                page.destination
                    .as_ref()
                    .map(|(dialog, _)| dialog.clone().into_any_element())
            })
    }

    pub(super) fn archive_edit_dialog(
        &self,
        window: &mut Window,
        cx: &mut gpui::App,
    ) -> Option<AnyElement> {
        let entity = self
            .pages
            .archives
            .iter()
            .find(|archive| {
                let page = archive.page.read(cx);
                !page.edits.is_empty()
                    || !page.read_only_edits.is_empty()
                    || page.mutation.is_recovery_problem()
            })?
            .page
            .clone();
        entity.update(cx, |page, cx| {
            if page.mutation.is_recovery_problem() {
                return page.mutation_dialog(cx);
            }
            page.show_pending_edit_problem(window, cx)
                .or_else(|| page.edit_dialog(window, cx))
        })
    }

    pub(super) fn focus_archive_address(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(tab) = self.archive_tab(self.active_view().entity_id()) else {
            return false;
        };
        tab.page.update(cx, |page, cx| {
            page.edit_address(navigation::InputKind::Path, window, cx);
        });
        true
    }

    pub(super) fn focus_archive_search(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(tab) = self.archive_tab(self.active_view().entity_id()) else {
            return false;
        };
        tab.page.update(cx, |page, cx| {
            page.edit_address(navigation::InputKind::Search, window, cx);
        });
        true
    }

    pub(super) fn search_computer_from_archive(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(tab) = self.archive_tab(self.active_view().entity_id()) else {
            return false;
        };
        if self.dialogs.archive_password().is_none() {
            tab.page.update(cx, |page, cx| page.search_computer(cx));
        }
        true
    }

    pub(super) fn archive_up(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(tab) = self.archive_tab(self.active_view().entity_id()) else {
            return false;
        };
        if self.dialogs.archive_password().is_some() {
            return true;
        }
        tab.page.update(cx, |page, cx| {
            if !page.modal_active() {
                page.up(cx);
            }
        });
        true
    }

    pub(super) fn archive_back(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(tab) = self.archive_tab(self.active_view().entity_id()) else {
            return false;
        };
        let page = tab.page.clone();
        if self.dialogs.archive_password().is_some() || page.read(cx).modal_active() {
            return true;
        }
        if !page.update(cx, |page, cx| page.step(true, cx)) {
            self.leave_archive(window, cx);
        }
        true
    }

    pub(super) fn archive_forward(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let view = self.active_view().clone();
        let id = view.entity_id();
        let another_page = self.archive_tab(id).is_none() && self.page_shown();
        let Some(tab) = self
            .pages
            .archives
            .iter_mut()
            .find(|tab| tab.owner.view == id)
        else {
            return false;
        };
        if tab.visible {
            tab.page.update(cx, |page, cx| {
                if !page.modal_active() {
                    page.step(false, cx);
                }
            });
        } else {
            if another_page || view.read(cx).display_path() != tab.owner.path() {
                return false;
            }
            tab.visible = true;
            self.focus_active(window, cx);
            cx.notify();
        }
        true
    }

    fn leave_archive(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.active_view().entity_id();
        let Some(tab) = self
            .pages
            .archives
            .iter_mut()
            .find(|tab| tab.owner.view == id && tab.visible)
        else {
            return;
        };
        let owner = tab.owner.clone();
        if owner.own_tab() {
            self.clear_pages_here();
        } else {
            tab.visible = false;
        }
        self.dismiss_page(&owner, window, cx);
    }

    pub(super) fn archive_tab(&self, view: EntityId) -> Option<&ArchiveTab> {
        self.pages
            .archives
            .iter()
            .find(|archive| archive.owner.view == view && archive.visible)
    }

    pub(super) fn open_archive(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_archive_at(path, String::new(), window, cx);
    }

    #[expect(
        clippy::too_many_lines,
        reason = "keeps initialization and its callbacks together"
    )]
    pub(super) fn open_archive_at(
        &mut self,
        path: PathBuf,
        member: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(entry) = self
            .pages
            .archives
            .iter()
            .position(|archive| archive.path == path)
            && let Some(index) = self.tab_of(&self.pages.archives[entry].owner)
        {
            let archive = &mut self.pages.archives[entry];
            archive.visible = true;
            if !member.is_empty() {
                archive
                    .page
                    .update(cx, |page, cx| page.go_to_member(member, window, cx));
            }
            self.activate(index, window, cx);
            return;
        }
        let name = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
            .into_owned();
        let Some(kind) = archive_tools::archive_kind(&name) else {
            return;
        };
        let separate = self.tabs[self.active].pinned
            || self.page_icon(self.active_view().entity_id()).is_some();
        if separate {
            self.open_page_tab(window, cx);
        }
        let owner = self.owner_here(separate, cx);
        self.pages.archives.retain(|a| a.owner.view != owner.view);
        let active = &mut self.tabs[self.active];
        active.synced = false;
        if active.compare.take().is_some() {
            for pane in &active.panes {
                pane.view
                    .update(cx, |explorer, cx| explorer.set_compare(None, cx));
            }
        }
        let shell = Arc::clone(&self.services.shell);
        let host = self.active_view().clone();
        let page = cx.new(|cx| {
            let location = ArchiveLocation::new(cx.weak_entity(), path.clone());
            let list = cx.new(|cx| {
                let mut list = Explorer::new_listing(
                    host.read(cx).services.clone(),
                    None,
                    None,
                    std::time::Instant::now(),
                    window,
                    cx,
                );
                list.view_mode = crate::explorer::ViewMode::Columns;
                list.icons.size = host.read(cx).icons.size;
                list.sort = host.read(cx).sort;
                list.archive_location = Some(location);
                list
            });
            let changed = cx.observe(&list, |_, _, cx| cx.notify());
            let actions =
                cx.subscribe_in(&list, window, |page, _, action: &ListAction, window, cx| {
                    page.list_action(action, window, cx);
                });
            let mut page = ArchivePage {
                focus: list.read(cx).focus_handle(cx),
                list,
                _list_actions: actions,
                _list_changed: changed,
                encoding: archive_tools::NameEncoding::default(),
                edits: std::collections::VecDeque::default(),
                read_only_edits: std::collections::VecDeque::default(),
                edit_focus: cx.focus_handle(),
                address: None,
                address_width: std::rc::Rc::default(),
                history: iris_core::History::default(),
                initial_member: (!member.is_empty()).then_some(member),
                search: navigation::Search::default(),
                mutation: mutation::Mutation::default(),
                mutation_focus: cx.focus_handle(),
                mutation_return: None,
                show_encodings: false,
                encoding_motion: crate::motion::DropdownMotion::default(),
                host: host.clone(),
                destination: None,
                add_focus: cx.focus_handle(),
                path: path.clone(),
                kind,
                shell,
                directory: Arc::default(),
                sort: host.read(cx).sort,
                sorting: false,
                folder: String::new(),
                reading: false,
                opening: false,
                work_meter: None,
                notice: None,
                pending_add: None,
                retry: None,
                error: None,
                password: None,
                prompt: None,
            };
            page.reload(None, window, cx);
            page
        });
        let focus = page.read(cx).focus.clone();
        window.focus(&focus, cx);
        let changed = cx.observe(&page, |_, _, cx| cx.notify());
        let navigate = cx.subscribe_in(
            &page,
            window,
            |ws, page, nav: &navigation::Navigation, window, cx| {
                let view = page.read(cx).host.clone();
                if ws.active_view().entity_id() != view.entity_id() {
                    return;
                }
                let (path, select) = match nav {
                    navigation::Navigation::BackToFolder => {
                        ws.leave_archive(window, cx);
                        return;
                    }
                    navigation::Navigation::Open(path, member) => {
                        let path = path.clone();
                        let member = member.clone();
                        ws.clear_pages_here();
                        ws.open_archive_at(path, member, window, cx);
                        return;
                    }
                    navigation::Navigation::OpenPath(path) => {
                        let path = path.clone();
                        ws.clear_pages_here();
                        view.update(cx, |explorer, cx| explorer.open_typed_location(path, cx));
                        ws.focus_active(window, cx);
                        cx.notify();
                        return;
                    }
                    navigation::Navigation::SearchComputer(query) => {
                        let root = page
                            .read(cx)
                            .path
                            .parent()
                            .map(std::path::Path::to_path_buf)
                            .or_else(|| {
                                view.read(cx)
                                    .display_path()
                                    .map(std::path::Path::to_path_buf)
                            });
                        if let Some(root) = root {
                            ws.open_file_search_tab(root, query.clone(), window, cx);
                        }
                        return;
                    }
                    navigation::Navigation::Leave(path, select) => (path, select),
                };
                ws.clear_pages_here();
                view.update(cx, |explorer, cx| {
                    if select.is_some() || explorer.current_path() != Some(path.as_path()) {
                        explorer.navigate_selecting(
                            path.clone(),
                            iris_core::NavKind::New,
                            select.clone(),
                            cx,
                        );
                    }
                });
                ws.focus_active(window, cx);
                cx.notify();
            },
        );
        self.pages.archives.push(ArchiveTab {
            _navigate: navigate,
            _changed: changed,
            owner,
            visible: true,
            name,
            path,
            page,
        });
        cx.notify();
    }

    pub(super) fn render_archive_page(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(AnyElement, AnyElement)> {
        if self.tabs[self.active].is_split() {
            return None;
        }
        let width = window.viewport_size().width - self.visible_sidebar_width(cx);
        let (path, content) = self.render_archive_pane(self.active_view(), width, cx)?;
        Some((self.virtual_toolbar(path, None, window, cx), content))
    }

    pub(super) fn render_archive_pane(
        &self,
        view: &Entity<Explorer>,
        width: gpui::Pixels,
        cx: &mut Context<Self>,
    ) -> Option<(AnyElement, AnyElement)> {
        let toolbar = self.render_archive_pane_toolbar(view, cx)?;
        let body = self.render_archive_pane_body(view, width, cx)?;
        Some((toolbar, body))
    }

    pub(super) fn render_archive_pane_toolbar(
        &self,
        view: &Entity<Explorer>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let tab = self.archive_tab(view.entity_id())?;
        let focus = tab.focus(cx);
        let (navigation, address, extract) = tab.page.update(cx, |page, cx| {
            page.toolbar(self.tabs[self.active].is_split(), cx)
        });
        Some(view.update(cx, |view, cx| {
            view.archive_toolbar(focus, navigation, address, extract, cx)
        }))
    }

    pub(super) fn render_archive_pane_body(
        &self,
        view: &Entity<Explorer>,
        width: gpui::Pixels,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let tab = self.archive_tab(view.entity_id())?;
        let (error, notice) = tab.page.update(cx, |page, cx| {
            page.list
                .update(cx, |list, cx| list.archive_width(width, cx));
            (
                page.error.take(),
                (!page.opening && !page.reading)
                    .then(|| page.notice.take())
                    .flatten(),
            )
        });
        let toasts = view.update(cx, |view, cx| {
            if let Some(error) = error {
                view.error = Some(error);
                view.error_action = None;
            }
            if let Some(notice) = notice {
                view.notice.text = Some(notice);
            }
            view.track_progress_toasts(cx);
            view.render_toast_stack(cx)
        });
        Some(
            div()
                .relative()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .child(tab.page.clone())
                .children(toasts)
                .into_any_element(),
        )
    }

    pub(super) fn archive_address_width(
        &self,
        view: &Entity<Explorer>,
        cx: &App,
    ) -> Option<gpui::Pixels> {
        let tab = self.archive_tab(view.entity_id())?;
        Some(tab.page.read(cx).address_width())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_groups_implicit_folders_and_rejects_traversal() {
        let item = |path: &str| ArchiveItem {
            path: path.into(),
            is_dir: false,
            size: 3,
        };
        let directory = Directory::new(
            ArchiveListing {
                items: vec![
                    item("./docs/readme.txt"),
                    item("about.txt"),
                    item("../outside.txt"),
                ],
                files: 3,
                complete: true,
                ..ArchiveListing::default()
            },
            SortSpec::default(),
        );
        let root = &directory.folders[""];
        assert_eq!(
            root.iter()
                .map(|row| row.entry.name.as_ref())
                .collect::<Vec<_>>(),
            ["docs", "about.txt"]
        );
        assert_eq!(directory.folders["docs"][0].target, "./docs/readme.txt");
    }
}
