//! Combined address and search field. The draft remains separate from the running query.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, Pixels, SharedString, Task, Window, anchored,
    deferred, div, point, prelude::*, svg,
};
use iris_core::Entry;
use rust_i18n::t;

use super::scope::Scope;
use super::{Explorer, ExplorerEvent, spawn_thread};
use crate::a11y::A11yExt as _;
use crate::assets::Icon;
use crate::platform::path_request::PathRequest;
use crate::settings::SettingsStore;
use crate::shell::{KnownFolder, Place, PlaceKind};
use crate::text_input::InputEvent;
use crate::theme;

const VALIDATION_DELAY: Duration = Duration::from_millis(150);
const MAX_LOCATIONS: usize = 6;

#[derive(Clone)]
pub(crate) struct TabLocation {
    pub(crate) id: u64,
    pub(crate) title: SharedString,
    pub(crate) path: Option<PathBuf>,
}

#[derive(Clone)]
enum Location {
    Folder(PathBuf),
    File(PathBuf),
    Archive(PathBuf, String),
    Visit(PathBuf),
    Tab(u64),
}

struct Candidate {
    title: SharedString,
    location: Location,
}

#[derive(Clone, Default)]
enum Validation {
    #[default]
    Idle,
    Pending,
    Valid(PathBuf, bool),
    Archive(PathBuf, String),
    Network(PathBuf),
    Missing,
}

struct AddressPreview {
    typed: String,
    has_formats: bool,
    checked: Validation,
    locations: Vec<SharedString>,
    scope: std::borrow::Cow<'static, str>,
    selected: Option<usize>,
    explicit_selection: bool,
    strip: bool,
    search: Option<super::search_dropdown::SearchPreview>,
}

#[derive(Default)]
pub(super) struct Address {
    pub(super) motion: crate::motion::DropdownMotion<()>,
    preview: std::cell::RefCell<Option<AddressPreview>>,
    pub(super) open: bool,
    checked: Validation,
    locations: Vec<Candidate>,
    pub(super) selected: Option<usize>,
    submit_when_ready: bool,
    tabs: Arc<Vec<TabLocation>>,
    cancel: Option<Arc<PathRequest>>,
    task: Option<Task<()>>,
}

impl Drop for Address {
    fn drop(&mut self) {
        self.clear();
    }
}

impl Address {
    pub(super) fn clear(&mut self) {
        self.open = false;
        self.cancel_pending();
        self.checked = Validation::Idle;
        self.locations.clear();
        self.selected = None;
        self.submit_when_ready = false;
    }

    fn cancel_pending(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            cancel.cancel();
        }
        self.task = None;
    }

    #[cfg(test)]
    pub(super) fn candidate_names(&self) -> Vec<String> {
        self.locations
            .iter()
            .map(|candidate| candidate.title.to_string())
            .collect()
    }

    fn exact(&self) -> Option<Location> {
        match &self.checked {
            Validation::Valid(path, true) => Some(Location::Folder(path.clone())),
            Validation::Valid(path, false) => Some(Location::File(path.clone())),
            Validation::Network(path) => Some(Location::Visit(path.clone())),
            Validation::Archive(path, member) => {
                Some(Location::Archive(path.clone(), member.clone()))
            }
            _ => None,
        }
    }

    pub(super) fn location_count(&self) -> usize {
        self.locations.len()
            + usize::from(matches!(
                self.checked,
                Validation::Valid(..) | Validation::Archive(..) | Validation::Network(_)
            ))
    }

    pub(super) fn default_row(&self) -> usize {
        match self.checked {
            Validation::Valid(..) | Validation::Archive(..) | Validation::Network(_) => 0,
            _ => self.locations.len(),
        }
    }

    pub(super) fn move_selection(&mut self, forward: bool) {
        let count = self.location_count() + 1;
        let from = self.selected.unwrap_or_else(|| self.default_row());
        self.selected = Some((from + if forward { 1 } else { count - 1 }) % count);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InputIntent {
    Search,
    Location,
    Command,
}

fn input_intent(text: &str) -> InputIntent {
    let text = iris_core::path::unquote(text.trim());
    if text.starts_with('>') {
        return InputIntent::Command;
    }
    let prefix = text.split_once(':').map(|(prefix, _)| prefix);
    if prefix.is_some_and(|prefix| {
        prefix.eq_ignore_ascii_case("shell")
            || prefix.len() == 1 && prefix.as_bytes()[0].is_ascii_alphabetic()
    }) || iris_core::remote::is_remote(Path::new(text))
    {
        return InputIntent::Location;
    }
    if (text.contains(['*', '?']) && !text.starts_with(r"\\?\")) || prefix.is_some() {
        return InputIntent::Search;
    }
    if text.contains(['\\', '/']) || text.starts_with('%') {
        InputIntent::Location
    } else {
        InputIntent::Search
    }
}

fn matches(text: &str, folded: &str) -> bool {
    text.to_lowercase().contains(folded)
}

fn known_alias(alias: &str) -> Option<KnownFolder> {
    Some(match alias.to_ascii_lowercase().as_str() {
        "profile" => KnownFolder::Profile,
        "desktop" => KnownFolder::Desktop,
        "downloads" => KnownFolder::Downloads,
        "personal" | "documents" => KnownFolder::Documents,
        "my pictures" | "pictures" => KnownFolder::Pictures,
        "my music" | "music" => KnownFolder::Music,
        "my video" | "videos" => KnownFolder::Videos,
        _ => return None,
    })
}

pub(super) fn resolve_path_alias(places: &[Place], input: &str) -> Option<PathBuf> {
    let (prefix, alias) = input.split_once(':')?;
    if !prefix.eq_ignore_ascii_case("shell") {
        return None;
    }
    let folder = known_alias(alias)?;
    places
        .iter()
        .find(|place| place.kind == PlaceKind::Folder(folder))
        .map(|place| place.path.clone())
}

pub(super) fn network_path(path: &Path, roots: &[PathBuf]) -> bool {
    let raw = path.as_os_str().to_string_lossy();
    if raw.starts_with(r"\\?\UNC\") || raw.starts_with(r"\\") && !raw.starts_with(r"\\?\") {
        return true;
    }
    iris_core::remote::RemoteUrl::from_path(path).is_some()
        || roots.iter().any(|root| {
            root.components()
                .eq(path.components().take(root.components().count()))
                || root
                    .as_os_str()
                    .to_string_lossy()
                    .get(..2)
                    .is_some_and(|drive| {
                        raw.get(..2)
                            .is_some_and(|other| drive.eq_ignore_ascii_case(other))
                    })
        })
}

impl Explorer {
    #[cfg(test)]
    pub(crate) fn address_is_valid(&self, _: &App) -> bool {
        matches!(
            self.path_bar.address.checked,
            Validation::Valid(..) | Validation::Archive(..)
        )
    }

    pub(super) fn mapped_network_roots(&self) -> Vec<PathBuf> {
        self.places
            .iter()
            .filter(|place| matches!(place.kind, PlaceKind::Drive { remote: true, .. }))
            .map(|place| place.path.clone())
            .collect()
    }

    pub(crate) fn set_address_tabs(&mut self, tabs: Vec<TabLocation>) {
        self.path_bar.address.tabs = Arc::new(tabs);
    }

    pub(crate) fn focus_address_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.query.is_empty() {
            self.set_scope(Scope::All, cx);
        }
        let query = if self.path_bar.on_home() {
            String::new()
        } else {
            self.query.clone()
        };
        self.edit_address(query, window, cx);
        if self.top_row.address_formats.is_empty() {
            self.path_bar.address.open = true;
            self.panel.dismissed = false;
            cx.notify();
        } else {
            self.refresh_address(window, cx);
        }
    }

    pub(super) fn on_address_event(
        &mut self,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Changed => self.refresh_address(window, cx),
            InputEvent::Confirm => self.confirm_address(window, cx),
            InputEvent::Cancel if self.top_row.format_bar.is_open() => {
                self.top_row.format_bar.close();
                cx.notify();
            }
            InputEvent::Cancel
                if self.path_bar.address.open
                    && (self.panel.strip_open || self.top_row.draft.is_some()) =>
            {
                self.cancel_search_draft(cx);
                self.top_row.format_bar.close();
                self.clear_dropdown();
                self.path_bar.address.clear();
                self.panel.dismiss();
                cx.notify();
            }
            InputEvent::Cancel => {
                self.reset_filter(cx);
                self.stop_edit_path(window, cx);
            }
        }
    }

    pub(super) fn append_address_text(
        &mut self,
        suffix: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = format!("{}{suffix}", self.path_bar.input.read(cx).text());
        self.path_bar
            .input
            .update(cx, |input, cx| input.replace_text(text, cx));
        self.panel.menu = None;
        self.keep_filter_focus(window, cx);
        self.refresh_address(window, cx);
    }

    #[expect(
        clippy::too_many_lines,
        reason = "snapshot, validate on a worker, and publish one result"
    )]
    pub(super) fn refresh_address(&mut self, window: &Window, cx: &mut Context<Self>) {
        let input = self.path_bar.input.read(cx).committed_text();
        let text = input.trim();
        self.clear_dropdown();
        let address = &mut self.path_bar.address;
        address.clear();
        address.open = true;
        self.panel.dismissed = false;
        if text.is_empty() || text.starts_with('>') {
            address.open = !text.starts_with('>');
            if text.is_empty() && !self.top_row.address_formats.is_empty() {
                let query =
                    iris_core::index_query::with_file_formats("", &self.top_row.address_formats);
                self.stage_search(query, self.path_bar.on_home(), cx);
            } else {
                self.top_row.format_bar.close();
                self.cancel_search_draft(cx);
            }
            cx.notify();
            return;
        }
        let archive_tools = crate::archive_tools::available(cx);
        let file_formats = !self.top_row.address_formats.is_empty();
        let local_archive_name = !file_formats
            && archive_tools
            && crate::archive_tools::archive_kind(iris_core::path::unquote(text)).is_some()
            && self.model.as_ref().is_some_and(|model| {
                model.entries.iter().any(|entry| {
                    !entry.is_dir_like()
                        && entry
                            .name
                            .eq_ignore_ascii_case(iris_core::path::unquote(text))
                })
            });
        let path_input = local_archive_name || input_intent(text) == InputIntent::Location;
        if path_input {
            self.top_row.format_bar.close();
            self.cancel_search_draft(cx);
        } else {
            let query =
                iris_core::index_query::with_file_formats(&input, &self.top_row.address_formats);
            self.stage_search(query, self.path_bar.on_home(), cx);
            if file_formats {
                cx.notify();
                return;
            }
        }
        let address = &mut self.path_bar.address;
        let tabs = Arc::clone(&address.tabs);
        let cancel = Arc::new(PathRequest::default());
        address.cancel = Some(Arc::clone(&cancel));
        if path_input {
            address.checked = Validation::Pending;
        }
        let show_hidden = self.display.show_hidden;
        let recent = SettingsStore::global(cx).read(cx).settings.recent.clone();
        let home = self.path_bar.on_home();
        let model = self
            .model
            .as_ref()
            .filter(|_| !home)
            .map(|model| Arc::clone(&model.entries));
        let base = self
            .display_path()
            .filter(|_| !home)
            .unwrap_or_else(|| Path::new(r"C:\"))
            .to_path_buf();
        let fs = Arc::clone(&self.services.fs);
        let shell = Arc::clone(&self.services.shell);
        let places = Arc::clone(&self.places);
        let roots = self.mapped_network_roots();
        let text = text.to_owned();
        if path_input
            && !text.contains('%')
            && let Some(path) = iris_core::path::resolve_input(&base, &text)
            && network_path(&path, &roots)
        {
            self.path_bar.address.checked = Validation::Network(path);
        }
        self.path_bar.address.task = Some(cx.spawn_in(window, async move |this, cx| {
            if path_input && !cfg!(test) {
                cx.background_executor().timer(VALIDATION_DELAY).await;
            }
            let (tx, rx) = flume::bounded(1);
            spawn_thread("address-check", move || {
                if !cancel.start() {
                    return;
                }
                let mut locations = locations(
                    &text,
                    &base,
                    model.as_ref().map(|entries| entries.as_slice()),
                    &recent,
                    &tabs,
                    show_hidden,
                    &cancel,
                );
                let checked = if path_input && !cancel.canceled() {
                    let expanded = shell.expand_env(&text);
                    let target = if expanded
                        .get(..6)
                        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("shell:"))
                    {
                        resolve_path_alias(&places, &expanded)
                    } else {
                        iris_core::path::resolve_input(&base, &expanded)
                    };
                    match target {
                        Some(path) if network_path(&path, &roots) => Validation::Network(path),
                        Some(path) if !cancel.canceled() => {
                            let entry = fs.stat(&path).ok();
                            if archive_tools
                                && !entry.as_ref().is_some_and(iris_core::Entry::is_dir_like)
                                && let Some((archive, member)) =
                                    crate::archive_tools::address_archive(&path, |p| {
                                        fs.stat(p).is_ok_and(|e| !e.is_dir_like())
                                    })
                            {
                                Validation::Archive(archive, member)
                            } else if let Some(entry) = entry {
                                Validation::Valid(path, entry.is_dir_like())
                            } else {
                                add_local_completions(
                                    &mut locations,
                                    &path,
                                    &*fs,
                                    &roots,
                                    show_hidden,
                                    &cancel,
                                );
                                Validation::Missing
                            }
                        }
                        _ => Validation::Missing,
                    }
                } else {
                    Validation::Idle
                };
                if !cancel.canceled() {
                    let _ = tx.send((locations, checked));
                }
            });
            if let Ok((locations, checked)) = rx.recv_async().await {
                let _ = this.update_in(cx, |this, window, cx| {
                    let address = &mut this.path_bar.address;
                    let submit = address.submit_when_ready;
                    let old_count = address.location_count();
                    address.checked = checked;
                    let search_selected = address.selected == Some(old_count);
                    address.locations = locations;
                    if search_selected {
                        address.selected = Some(address.location_count());
                    } else if address
                        .selected
                        .is_some_and(|row| row >= address.location_count())
                    {
                        address.selected = None;
                    }

                    address.submit_when_ready = false;
                    if submit
                        && matches!(
                            address.checked,
                            Validation::Valid(..)
                                | Validation::Archive(..)
                                | Validation::Network(_)
                        )
                    {
                        this.run_address_row(0, window, cx);
                    }
                    cx.notify();
                });
            }
        }));
        cx.notify();
    }

    pub(super) fn complete_address(&mut self, window: &Window, cx: &mut Context<Self>) -> bool {
        if input_intent(self.path_bar.input.read(cx).text()) != InputIntent::Location {
            return false;
        }
        let address = &self.path_bar.address;
        let exact = address.exact();
        let offset = usize::from(exact.is_some());
        let typed = self.path_bar.input.read(cx).text();
        let finish = matches!(exact, Some(Location::Folder(_))) && !typed.ends_with(['\\', '/']);
        let row = address.selected.unwrap_or(if finish { 0 } else { offset });
        let choice = if row < offset {
            exact.as_ref()
        } else {
            address
                .locations
                .get(row - offset)
                .map(|item| &item.location)
        };
        let Some(Location::Folder(path)) = choice else {
            return false;
        };
        let mut value = path.display().to_string();
        if !value.ends_with('\\') {
            value.push('\\');
        }
        self.path_bar
            .input
            .update(cx, |input, cx| input.replace_text(value, cx));
        self.refresh_address(window, cx);
        true
    }

    fn confirm_address(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let committed = self.path_bar.input.read(cx).committed_text();
        let typed = committed.trim();
        if let Some(command) = typed.strip_prefix('>') {
            self.stop_edit_path(window, cx);
            if !command.trim().is_empty() {
                self.run_in_current_folder(command.trim().to_owned(), cx);
            }
            return;
        }
        if self.top_row.draft.is_some() && self.path_bar.address.selected.is_none() {
            self.confirm_dropdown(window, cx);
            return;
        }
        let address = &self.path_bar.address;
        if !address.open && !typed.is_empty() {
            self.refresh_address(window, cx);
            match self.path_bar.address.checked {
                Validation::Pending => self.path_bar.address.submit_when_ready = true,
                Validation::Archive(..) | Validation::Network(_) => {
                    self.run_address_row(0, window, cx);
                }
                _ if self.top_row.draft.is_some() => self.confirm_dropdown(window, cx),
                _ => {}
            }
            return;
        }
        if typed.is_empty() {
            self.focus_address_search(window, cx);
            self.enter_panel(window, cx);
            return;
        }
        if address.selected.is_none() {
            match address.checked {
                Validation::Pending => {
                    self.path_bar.address.submit_when_ready = true;
                    return;
                }
                Validation::Missing => return,
                _ => {}
            }
        }
        self.run_address_row(
            address.selected.unwrap_or_else(|| address.default_row()),
            window,
            cx,
        );
    }

    fn run_address_row(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        let address = &self.path_bar.address;
        let exact = address.exact();
        let location = if row == 0 && exact.is_some() {
            exact
        } else {
            address
                .locations
                .get(row - usize::from(exact.is_some()))
                .map(|item| item.location.clone())
        };
        let query = iris_core::index_query::with_file_formats(
            self.path_bar.input.read(cx).committed_text().trim(),
            &self.top_row.address_formats,
        );
        let home = self.path_bar.on_home();
        self.stop_edit_path(window, cx);
        match location {
            Some(Location::Folder(path) | Location::Visit(path)) => {
                self.open_typed_location(path, cx);
            }
            // The directory service opens typed files and selects them in their parent.
            Some(Location::File(path)) => self.open_typed_location(path, cx),
            Some(Location::Archive(path, member)) => {
                cx.emit(ExplorerEvent::OpenArchiveAt(path, member));
            }
            Some(Location::Tab(id)) => cx.emit(ExplorerEvent::AddressTab(id)),
            None if !query.is_empty() => {
                self.sync_address_query(query, home, cx);
                window.focus(&self.list_focus, cx);
                if home {
                    cx.emit(ExplorerEvent::AddressSearchFromPage);
                }
            }
            None => {}
        }
    }

    fn sync_address_query(&mut self, query: String, virtual_page: bool, cx: &mut Context<Self>) {
        self.submit_file_query(query, virtual_page, cx);
    }

    pub(super) fn address_search_focused(&self, cx: &App) -> bool {
        self.path_bar.editing
            && self.path_bar.address.open
            && input_intent(self.path_bar.input.read(cx).text()) == InputIntent::Search
    }

    pub(super) fn address_submit_is_navigation(&self, cx: &App) -> Option<bool> {
        let input = self.path_bar.input.read(cx).text().trim();
        if !self.path_bar.editing || input.is_empty() {
            return None;
        }
        let address = &self.path_bar.address;
        Some(match address.selected {
            Some(row) => row < address.location_count(),
            None => self.dropdown_index().is_some() || input_intent(input) != InputIntent::Search,
        })
    }

    pub(super) fn address_glyph(&self) -> AnyElement {
        glyph(if self.query.is_empty() {
            Icon::Folder
        } else {
            Icon::Search
        })
    }

    pub(super) fn render_address_query(
        &self,
        bar: gpui::Stateful<gpui::Div>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (_, query) = iris_core::index_query::split_file_formats(&self.query);
        bar.pl(theme::s_12())
            .pr(theme::s_6())
            .gap(theme::s_6())
            .child(glyph(Icon::Search))
            .child(
                div()
                    .debug_selector(|| "address-query-text".to_owned())
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(query),
            )
            .when(self.search.mode, |d| {
                d.child(
                    self.result_format_row(cx)
                        .flex_none()
                        .max_w(gpui::relative(0.82)),
                )
            })
            .child(
                crate::components::IconButton::new(
                    "address-clear",
                    Icon::Close,
                    t!("a11y.clear_filter"),
                )
                .size(crate::components::IconButtonSize::Small)
                .into_div()
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    cx.stop_propagation();
                    this.reset_filter(cx);
                    this.stop_edit_path(window, cx);
                })),
            )
            .cursor_text()
            .on_click(
                cx.listener(|this, _: &ClickEvent, window, cx| this.start_edit_path(window, cx)),
            )
            .into_any_element()
    }

    #[expect(
        clippy::too_many_lines,
        reason = "coordinates address candidate preview state and anchored popup overlay"
    )]
    pub(super) fn render_address_overlay(
        &self,
        bar: Bounds<Pixels>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let address = &self.path_bar.address;
        let input = self.path_bar.input.read(cx);
        if input.menu_open() {
            // The text field's own edit menu takes over this surface immediately.
            address.motion.clear();
            address.preview.borrow_mut().take();
            return None;
        }
        let editing = self.path_bar.editing && address.open;
        let text = editing.then(|| input.committed_text());
        let typed = text.as_deref().unwrap_or_default().trim();
        let has_formats = !self.top_row.address_formats.is_empty();
        let live = editing && (self.panel.strip_open || !typed.is_empty() || has_formats);
        let search_input = input_intent(typed) == InputIntent::Search
            && matches!(address.checked, Validation::Idle);
        let Some(((), frame)) = address.motion.frame(live.then_some(()), window, cx) else {
            address.preview.borrow_mut().take();
            self.top_row.address_popup.set(Bounds::default());
            return None;
        };
        if live {
            *address.preview.borrow_mut() = Some(AddressPreview {
                typed: typed.to_owned(),
                has_formats,
                checked: address.checked.clone(),
                locations: address
                    .locations
                    .iter()
                    .map(|item| item.title.clone())
                    .collect(),
                scope: self.address_search_scope_label(cx),
                selected: self
                    .dropdown_index()
                    .is_none()
                    .then(|| address.selected.unwrap_or_else(|| address.default_row())),
                explicit_selection: address.selected.is_some(),
                strip: self.panel.strip_open,
                search: if !self.panel.strip_open && search_input {
                    self.search_preview(window, cx)
                } else {
                    None
                },
            });
        }
        let preview = address.preview.borrow();
        let preview = preview.as_ref()?;
        let width = super::scope::panel_width(bar.size.width)
            .min(window.viewport_size().width - theme::s_8() * 2.);
        let rows = div()
            .when(
                live && search_input && (!typed.is_empty() || has_formats),
                |d| {
                    d.child(crate::motion::appear_in_place(
                        self.draft_format_row(cx).pb(theme::s_4()),
                        "address-formats-appear",
                    ))
                },
            )
            .child(Self::render_address_candidates(preview, cx));
        let panel = if preview.strip {
            let rows = rows.into_any_element();
            self.render_search_panel(width, Some(rows), window, cx)
        } else if let Some(search) = &preview.search {
            div()
                .w(width)
                .map(|d| theme::flyout_surface(d, false))
                .occlude()
                .child(
                    div()
                        .p(theme::s_8())
                        .max_h(window.viewport_size().height * 0.24)
                        .id("search-locations")
                        .overflow_y_scroll()
                        .child(rows),
                )
                .child(Self::render_dropdown(search, width, window, cx))
                .into_any_element()
        } else {
            rows.id("address-candidates")
                .w(width)
                .max_h(window.viewport_size().height * 0.55)
                .overflow_y_scroll()
                .p(theme::s_8())
                .map(|d| theme::flyout_surface(d, false))
                .into_any_element()
        };
        let popup_bounds = std::rc::Rc::clone(&self.top_row.address_popup);
        Some(
            deferred(
                anchored()
                    .position(point(bar.left(), bar.bottom() + theme::s_4()))
                    .snap_to_window_with_margin(theme::s_8())
                    .child(
                        div()
                            .relative()
                            .child(
                                gpui::canvas(
                                    move |bounds, _, _| popup_bounds.set(bounds),
                                    |_, (), _, _| {},
                                )
                                .absolute()
                                .inset_0(),
                            )
                            .child(frame.panel(panel, false)),
                    ),
            )
            .with_priority(2)
            .into_any_element(),
        )
    }

    fn render_address_candidates(address: &AddressPreview, cx: &mut Context<Self>) -> gpui::Div {
        let typed = address.typed.as_str();
        let scope_label = &address.scope;
        let selected = address.selected;
        let exact = matches!(
            address.checked,
            Validation::Valid(..) | Validation::Archive(..) | Validation::Network(_)
        );
        let mut candidates = div().flex().flex_col().gap(theme::s_2());
        let mut row = 0;
        if matches!(address.checked, Validation::Missing | Validation::Pending) {
            let status = if matches!(address.checked, Validation::Missing) {
                t!("address.not_found")
            } else {
                t!("address.checking")
            };
            candidates = candidates.child(
                div()
                    .id("address-validation")
                    .a11y(gpui::Role::Status, status.clone().into_owned())
                    .text_color(theme::text_muted())
                    .child(status.into_owned()),
            );
        }
        if exact || !address.locations.is_empty() {
            candidates =
                candidates.child(super::scope::panel_heading(t!("address.locations"), None));
            if exact {
                let label = if matches!(address.checked, Validation::Network(_)) {
                    t!("address.visit", text = typed).into_owned()
                } else {
                    typed.to_owned()
                };
                candidates = candidates.child(Self::address_row(
                    row,
                    label.into(),
                    Icon::Folder,
                    Some(row) == selected,
                    cx,
                ));
                row += 1;
            }
            for item in &address.locations {
                candidates = candidates.child(Self::address_row(
                    row,
                    item.clone(),
                    Icon::Folder,
                    Some(row) == selected,
                    cx,
                ));
                row += 1;
            }
        }
        if !typed.is_empty() || address.has_formats {
            let label = if typed.is_empty() {
                t!("address.search_by_format", scope = scope_label.as_ref())
            } else if matches!(address.checked, Validation::Missing) {
                t!(
                    "address.search_instead",
                    text = typed,
                    scope = scope_label.as_ref()
                )
            } else {
                t!(
                    "address.search_for",
                    text = typed,
                    scope = scope_label.as_ref()
                )
            };
            candidates = candidates.child(Self::address_row(
                row,
                label.into_owned().into(),
                Icon::Search,
                Some(row) == selected
                    && (address.explicit_selection
                        || !matches!(address.checked, Validation::Missing | Validation::Pending)),
                cx,
            ));
        }
        candidates
    }

    fn address_row(
        row: usize,
        label: SharedString,
        icon: Icon,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id(("address-result", row))
            .a11y(gpui::Role::ListBoxOption, label.clone())
            .aria_selected(selected)
            .a11y_on_click({
                let view = cx.entity().downgrade();
                move |window, cx| {
                    let _ = view.update(cx, |view, cx| view.run_address_row(row, window, cx));
                }
            })
            .relative()
            .flex()
            .items_center()
            .min_w_0()
            .gap(theme::s_8())
            .px(theme::s_8())
            .h(theme::h_ctl())
            .rounded(theme::r_8())
            .when(selected, |d| d.bg(theme::selection()))
            .hover(|d| d.bg(theme::wash()))
            .cursor_pointer()
            .child(glyph(icon))
            .child(div().flex_1().min_w_0().truncate().child(label))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.run_address_row(row, window, cx);
            }))
            .into_any_element()
    }
}

fn glyph(icon: Icon) -> AnyElement {
    svg()
        .path(icon.path())
        .size(theme::icon())
        .flex_none()
        .text_color(theme::text_muted())
        .into_any_element()
}

fn locations(
    text: &str,
    base: &Path,
    entries: Option<&[Entry]>,
    recent: &[PathBuf],
    tabs: &[TabLocation],
    show_hidden: bool,
    cancel: &PathRequest,
) -> Vec<Candidate> {
    let folded = text.to_lowercase();
    let tabs = tabs
        .iter()
        .take_while(|_| !cancel.canceled())
        .filter(|tab| {
            matches(&tab.title, &folded)
                || tab
                    .path
                    .as_ref()
                    .is_some_and(|path| matches(&path.to_string_lossy(), &folded))
        })
        .map(|tab| Candidate {
            title: tab.title.clone(),
            location: Location::Tab(tab.id),
        });
    let folders = entries
        .into_iter()
        .flatten()
        .take_while(|_| !cancel.canceled())
        .filter(|entry| {
            !entry.concealed(show_hidden) && entry.is_dir_like() && matches(&entry.name, &folded)
        })
        .map(|entry| Candidate {
            title: entry.name.to_string().into(),
            location: Location::Folder(base.join(entry.name.as_ref())),
        });
    let recent = recent
        .iter()
        .take_while(|_| !cancel.canceled())
        .filter(|path| matches(&path.to_string_lossy(), &folded))
        .map(|path| Candidate {
            title: path.to_string_lossy().into_owned().into(),
            location: Location::Folder(path.clone()),
        });
    tabs.chain(folders)
        .chain(recent)
        .take(MAX_LOCATIONS)
        .collect()
}

fn add_local_completions(
    candidates: &mut Vec<Candidate>,
    target: &Path,
    fs: &dyn iris_core::Fs,
    remote_roots: &[PathBuf],
    show_hidden: bool,
    request: &PathRequest,
) {
    let limit = MAX_LOCATIONS.saturating_sub(candidates.len());
    let Some((parent, prefix)) = target.parent().zip(target.file_name()) else {
        return;
    };
    if limit == 0 || request.canceled() || network_path(parent, remote_roots) {
        return;
    }
    let prefix = prefix.to_string_lossy().to_lowercase();
    candidates.extend(
        fs.read_dir(parent)
            .into_iter()
            .flatten()
            .take_while(|_| !request.canceled())
            .filter_map(Result::ok)
            .filter(|entry| {
                entry.is_dir_like()
                    && !entry.concealed(show_hidden)
                    && entry.name.to_lowercase().starts_with(&prefix)
            })
            .take(limit)
            .map(|entry| Candidate {
                title: entry.name.to_string().into(),
                location: Location::Folder(parent.join(entry.name.as_ref())),
            }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_intent_distinguishes_paths_queries_and_commands() {
        for text in [
            "Downloads",
            "ext:rs",
            "content:foo/bar",
            "*.txt",
            "type:folder",
        ] {
            assert_eq!(input_intent(text), InputIntent::Search, "{text}");
        }
        for text in [
            "C:",
            r"C:\Docs",
            r"C:\a file.txt",
            r#""C:\path with spaces""#,
            "sftp://example.org/home",
            "sftp://",
            "https://example.org/dav?version=1",
            r"..\Docs",
            r"\\server\share",
            "/Projects",
            "%USERPROFILE%",
            "shell:Downloads",
        ] {
            assert_eq!(input_intent(text), InputIntent::Location, "{text}");
        }
        assert_eq!(input_intent("> start ."), InputIntent::Command);
        assert!(network_path(Path::new(r"\\offline\share"), &[]));
        assert!(network_path(
            Path::new(r"x:\archive"),
            &[PathBuf::from(r"X:\")]
        ));
    }
}
