//! Resident launcher. Only the compact result list lives in the popup; the file
//! indexes belong to GlobalSearch and the application catalog is shared across opens.
mod clock;
mod confirm;
mod duplicates;
pub(crate) mod filters;
mod platform;
pub(crate) mod preferences;
pub(crate) use platform::display_identity;
mod view;
mod visuals;
pub(crate) struct LauncherServices(pub(crate) crate::explorer::Services);
impl gpui::Global for LauncherServices {}
#[cfg(test)]
mod tests;
use crate::{
    a11y::A11yExt as _,
    assets::Icon,
    global_search::GlobalSearch,
    platform::sys::popup_input as input_mode,
    settings::SettingsStore,
    shell::Shell,
    text_input::{InputEvent, TextInput},
    theme::{self, UiFont as _},
};
use gpui::{
    App, AppContext, Context, Entity, Focusable, KeyBinding, Subscription, Task, Window,
    WindowBounds, WindowHandle, WindowKind, WindowOptions, actions, div, prelude::*, svg,
};
use rust_i18n::t;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::search_history::SearchHistory;
use crate::settings::LauncherResults;

struct LauncherHistory(Entity<SearchHistory>);
impl gpui::Global for LauncherHistory {}

fn history(cx: &mut App) -> Entity<SearchHistory> {
    if let Some(h) = cx.try_global::<LauncherHistory>() {
        return h.0.clone();
    }
    let path = if cfg!(test) {
        None
    } else {
        crate::paths::roaming_file("launcher_history.json")
    };
    let entity = SearchHistory::separate(path, cx);
    cx.set_global(LauncherHistory(entity.clone()));
    entity
}
pub(crate) fn clear_history(cx: &mut App) {
    history(cx).update(cx, SearchHistory::clear);
}
pub(crate) fn supported_key(chord: &str) -> bool {
    platform::binding(chord).is_some()
}
impl Target {
    fn history_path(&self) -> Option<PathBuf> {
        match self {
            Self::App(id) => Some(PathBuf::from(format!("launcher-app:{id}"))),
            Self::System(id) => Some(PathBuf::from("system").join(id)),
            Self::File(path) => Some(path.clone()),
            Self::SearchSettings => None,
        }
    }

    fn pin_key(&self) -> Option<String> {
        match self {
            Self::App(id) => Some(format!("app:{id}")),
            Self::System(key) => Some(format!("system:{key}")),
            Self::File(path) => Some(format!("file:{}", iris_core::path::key(path))),
            Self::SearchSettings => None,
        }
    }
}
actions!(launcher, [Previous, Next]);

#[derive(Clone, PartialEq, Eq)]
enum Target {
    App(String),
    File(PathBuf),
    System(&'static str),
    SearchSettings,
}
#[derive(Clone)]
struct Row {
    label: String,
    detail: String,
    file: Option<FileFacts>,
    target: Target,
}

#[derive(Clone, Copy)]
struct FileFacts {
    folder: bool,
    bytes: u64,
    modified: Option<std::time::SystemTime>,
}

#[derive(Default)]
struct Catalog {
    apps: Vec<Row>,
    commands: duplicates::Commands,
    paths: Arc<std::collections::HashMap<String, String>>,
    locations: std::collections::HashMap<String, PathBuf>,
    refreshed: Option<Instant>,
    loading: bool,
}
impl Catalog {
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.loading
            || self
                .refreshed
                .is_some_and(|at| at.elapsed() < Duration::from_secs(300))
        {
            return;
        }
        self.loading = true;
        let (tx, rx) = flume::bounded(1);
        crate::explorer::spawn_thread("launcher-apps", move || {
            let (rows, paths, mut commands) = platform::catalog();
            commands.index_names(&rows);
            let mut locations = std::collections::HashMap::new();
            let mut by_path: Vec<_> = paths.iter().collect();
            by_path.sort_by_key(|(path, _)| {
                let executable = std::path::Path::new(path)
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"));
                (!executable, *path)
            });
            for (path, id) in by_path {
                locations
                    .entry(id.clone())
                    .or_insert_with(|| PathBuf::from(path));
            }
            for row in &rows {
                if let Target::App(id) = &row.target
                    && std::path::Path::new(id).is_absolute()
                {
                    let path = std::path::Path::new(id);
                    if path
                        .extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
                        && let Some((target, false)) = crate::platform::sys::read_shortcut(path)
                    {
                        locations.insert(id.clone(), target);
                    } else {
                        locations.insert(id.clone(), path.to_owned());
                    }
                }
            }
            let _ = tx.send((rows, paths, locations, commands));
        });
        cx.spawn(async move |this, cx| {
            let result = rx.recv_async().await;
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok((rows, paths, locations, commands)) => {
                        this.commands = commands;
                        this.locations = locations;
                        this.paths = Arc::new(paths);
                        this.apps = rows;
                        this.refreshed = Some(Instant::now());
                    }
                    Err(error) => log::warn!("Application worker: {error}"),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

pub(crate) fn pick_excluded_app(cx: &mut App) {
    let settings = SettingsStore::global(cx);
    let s = &settings.read(cx).settings;
    let monitor = platform::display(
        s.launcher_results.primary_monitor,
        s.launcher_display.as_deref(),
        cx,
    );
    let zoom = view::zoom(s.launcher_results.launcher_size);
    let bounds = platform::initial_bounds(
        monitor,
        theme::scaled_px(view::width(s.launcher_results.preview) * zoom),
        theme::scaled_px(view::search_height(false) * zoom),
        s.launcher_results.position,
        cx,
    );
    let catalog = cx.new(|_| Catalog::default());
    catalog.update(cx, Catalog::refresh);
    let shell = cx.try_global::<LauncherServices>().map_or_else(
        || Arc::new(crate::platform::SystemShell) as Arc<dyn Shell>,
        |s| Arc::clone(&s.0.shell),
    );
    let options = WindowOptions {
        display_id: monitor,
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        kind: WindowKind::PopUp,
        titlebar: None,
        is_resizable: false,
        ..Default::default()
    };
    if let Err(e) = cx.open_window(options, |w, cx| {
        crate::workspace::apply_launcher_theme(w, cx);
        cx.new(|cx| {
            let mut view = Launcher::new(catalog, shell, None, w, cx);
            view.mode = Mode::Exclude;
            view.input.update(cx, |i, cx| {
                i.set_placeholder(t!("launcher.pick_app").into_owned(), cx);
            });
            view.rebuild_candidates(cx);
            view.query(cx);
            view
        })
    }) {
        log::warn!("Application exclusion picker: {e}");
    }
}
pub(crate) fn hotkey_failed() -> bool {
    platform::failed()
}

fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("up", Previous, Some("IrisLauncher")),
        KeyBinding::new("down", Next, Some("IrisLauncher")),
    ]);
}

pub(crate) fn install(
    store: &Entity<SettingsStore>,
    shell: Arc<dyn Shell>,
    cx: &mut App,
) -> flume::Sender<()> {
    bind_keys(cx);
    let (tx, rx) = flume::bounded(1);
    let open = tx.clone();
    let mut active = None;
    let mut last = None;
    let mut follow = move |settings: &SettingsStore| {
        let chord = settings
            .settings
            .launcher_enabled
            .then(|| settings.settings.launcher_key());
        if settings.loaded && last.as_deref() != chord {
            last = chord.map(str::to_owned);
            drop(active.take());
            active = chord.and_then(|chord| platform::register_hotkey(chord, tx.clone()));
        }
    };
    follow(store.read(cx));
    cx.observe(store, move |s, cx| follow(s.read(cx))).detach();
    let catalog = cx.new(|_| Catalog::default());
    cx.spawn(async move |cx| {
        let mut popup: Option<WindowHandle<Launcher>> = None;
        while rx.recv_async().await.is_ok() {
            cx.update(|cx| {
                if let Some(previous) = popup.take()
                    && let Ok(pending) = previous.update(cx, |v, w, _| {
                        if v.confirm.is_some() {
                            true
                        } else {
                            v.close(w);
                            false
                        }
                    })
                {
                    if pending {
                        popup = Some(previous);
                    }
                    return;
                }
                let settings = SettingsStore::global(cx);
                let s = &settings.read(cx).settings;
                if !s.launcher_enabled {
                    return;
                }
                let prefs = s.launcher_results;
                let scale = s.ui_scale;
                let monitor =
                    platform::display(prefs.primary_monitor, s.launcher_display.as_deref(), cx);
                if s.launcher_display.is_some() && monitor.is_none() {
                    return;
                }
                if prefs.apps {
                    catalog.update(cx, Catalog::refresh);
                }
                theme::set_scale(scale);
                let zoom = view::zoom(prefs.launcher_size);
                let bounds = platform::initial_bounds(
                    monitor,
                    theme::scaled_px(view::width(prefs.preview) * zoom),
                    theme::scaled_px(view::search_height(false) * zoom),
                    prefs.position,
                    cx,
                );
                let options = WindowOptions {
                    display_id: monitor,
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    kind: WindowKind::PopUp,
                    titlebar: None,
                    is_resizable: false,
                    is_minimizable: false,
                    ..Default::default()
                };
                // Capture the input locale from the application that currently owns focus;
                // the Iris UI thread may have a different layout from that foreground thread.
                let previous_layout = prefs
                    .english_input
                    .then(input_mode::PreviousLayout::capture)
                    .flatten();
                match cx.open_window(options, |w, cx| {
                    crate::workspace::apply_launcher_theme(w, cx);
                    cx.new(|cx| {
                        Launcher::new(catalog.clone(), Arc::clone(&shell), previous_layout, w, cx)
                    })
                }) {
                    Ok(handle) => {
                        crate::resident::leave();
                        let _ = handle.update(cx, Launcher::activate);
                        popup = Some(handle);
                    }
                    Err(err) => log::warn!("Launcher window: {err}"),
                }
            });
        }
    })
    .detach();
    open
}

type Priority = (bool, std::cmp::Reverse<i32>, u8, std::cmp::Reverse<u32>);
type LauncherMenuSnapshot = (gpui::Point<gpui::Pixels>, Vec<(usize, String, Icon, bool)>);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Search,
    Exclude,
}
struct Launcher {
    input: Entity<TextInput>,
    formats: Vec<iris_core::index_query::FileFormat>,
    format_bar: crate::search_formats::Bar,
    catalog: Entity<Catalog>,
    shell: Arc<dyn Shell>,
    candidates: Vec<Candidate>,
    names: Vec<String>,
    instant: Vec<(Priority, Arc<Row>)>,
    files: Vec<(Priority, Arc<Row>)>,
    rows: Vec<Arc<Row>>,
    selected: usize,
    /// The last screen position, including when the popup opens or the query changes.
    pointer: Option<gpui::Point<gpui::Pixels>>,
    job: Option<Task<()>>,
    confirm: Option<confirm::PowerConfirmation>,
    input_mode: Option<input_mode::EnglishMode>,
    previous_layout: Option<input_mode::PreviousLayout>,
    status: String,
    prefs: LauncherResults,
    language: crate::settings::Language,
    pinned: Option<String>,
    rules: Vec<crate::settings::LauncherExclusion>,
    filters: Arc<filters::Filters>,
    mode: Mode,
    clock: Option<Entity<clock::Clock>>,
    history: Entity<SearchHistory>,
    navigated: bool,
    search_allowed: bool,
    /// None until the index is enabled, then whether it can already serve results.
    index_ready: Option<(u64, u64)>,
    scroll: gpui::UniformListScrollHandle,
    drag: crate::scrollbar::ScrollbarDrag,
    menu: Option<gpui::Point<gpui::Pixels>>,
    menu_serial: u64,
    menu_closing: Option<crate::motion::Leaving<LauncherMenuSnapshot>>,
    monitor: Option<gpui::DisplayId>,
    geometry: Option<(gpui::Pixels, gpui::Pixels)>,
    page: usize,
    next_page: Option<usize>,
    visuals: Option<visuals::Visuals>,
    embedded: Option<(
        PathBuf,
        Entity<crate::explorer::EmbeddedPreview>,
        Subscription,
    )>,
    _subscriptions: Vec<Subscription>,
}

impl Launcher {
    fn activate(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        w.activate_window();
        crate::app_windows::bring_to_front(w, None);
        self.pointer = platform::cursor_on_screen(w, w.mouse_position());
        if self.prefs.english_input {
            // The first painted text handler associates the IME context.
            let launcher = cx.weak_entity();
            w.on_next_frame(move |window, _cx| {
                window.on_next_frame(move |window, cx| {
                    let _ = launcher.update(cx, |view, cx| {
                        let input_focused = view.input.read(cx).focus_handle(cx).is_focused(window);
                        if window.is_window_active() && input_focused && view.input_mode.is_none() {
                            view.input_mode = crate::explorer::Explorer::owner_from(window)
                                .and_then(|window| {
                                    input_mode::EnglishMode::enter(window, view.previous_layout)
                                });
                        }
                    });
                });
            });
        }
    }
    #[expect(
        clippy::too_many_lines,
        reason = "Sets up launcher state and the subscriptions that own its input and focus"
    )]
    fn new(
        catalog: Entity<Catalog>,
        shell: Arc<dyn Shell>,
        previous_layout: Option<input_mode::PreviousLayout>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| TextInput::new(t!("launcher.prompt").into_owned(), cx));
        window.focus(&input.read(cx).focus_handle(cx), cx);
        let mut subscriptions = vec![
            cx.subscribe_in(
                &input,
                window,
                |this: &mut Self, _, event, w, cx| match event {
                    InputEvent::Changed => {
                        this.pointer = platform::cursor_on_screen(w, w.mouse_position());
                        this.query(cx);
                    }
                    InputEvent::Cancel | InputEvent::Confirm if this.format_bar.is_open() => {
                        this.change_formats(crate::search_formats::Action::Close, w, cx);
                    }
                    InputEvent::Cancel if this.menu.is_some() => this.dismiss_menu(cx),
                    InputEvent::Cancel if this.confirm.is_none() => this.close(w),
                    InputEvent::Cancel => {}
                    InputEvent::Confirm => this.choose(w, cx),
                },
            ),
            cx.observe(&catalog, |this, _, cx| {
                this.rebuild_candidates(cx);
                this.query(cx);
            }),
            cx.observe_window_activation(window, |this, w, _| {
                if !w.is_window_active() {
                    this.close(w);
                }
            }),
        ];
        subscriptions.push(
            cx.on_focus(&input.read(cx).focus_handle(cx), window, |this, w, cx| {
                if !this.prefs.english_input || this.input_mode.is_some() {
                    return;
                }
                let launcher = cx.weak_entity();
                w.on_next_frame(move |window, _cx| {
                    window.on_next_frame(move |window, cx| {
                        let _ = launcher.update(cx, |view, cx| {
                            let input_focused =
                                view.input.read(cx).focus_handle(cx).is_focused(window);
                            if window.is_window_active()
                                && input_focused
                                && view.prefs.english_input
                                && view.input_mode.is_none()
                            {
                                view.input_mode = crate::explorer::Explorer::owner_from(window)
                                    .and_then(|window| {
                                        input_mode::EnglishMode::enter(window, view.previous_layout)
                                    });
                            }
                        });
                    });
                });
            }),
        );
        if let Some(index) = GlobalSearch::global(cx) {
            subscriptions.push(cx.observe(&index, |this, idx, cx| {
                let next = Self::index_state(idx.read(cx));
                if this.job.is_some()
                    && this
                        .index_ready
                        .zip(next)
                        .is_some_and(|(old, new)| old.0 == new.0)
                {
                    return;
                }
                if this.index_ready != next {
                    this.index_ready = next;
                    let text = this.input.read(cx).committed_text().trim().to_owned();
                    if this.supports_formats()
                        && this.index_ready.is_some()
                        && (!text.is_empty() || this.formats_active())
                    {
                        this.load_files(text, cx);
                    } else {
                        this.query(cx);
                    }
                }
            }));
        }
        let store = SettingsStore::global(cx);
        let prefs = store.read(cx).settings.launcher_results;
        let language = store.read(cx).settings.language;
        let pinned = store.read(cx).settings.launcher_display.clone();
        let rules = store.read(cx).settings.launcher_excluded.clone();
        subscriptions.push(cx.observe_in(&store, window, |this, store, w, cx| {
            this.apply_settings(&store, w, cx);
        }));
        let history = history(cx);
        subscriptions.push(cx.observe(&history, |this, _, cx| this.query(cx)));
        let mut this = Self {
            prefs,
            language,
            history,
            navigated: false,
            input,
            formats: Vec::new(),
            format_bar: crate::search_formats::Bar::default(),
            catalog,
            shell,
            candidates: vec![],
            names: vec![],
            instant: vec![],
            files: vec![],
            rows: vec![],
            selected: 0,
            pointer: platform::cursor_on_screen(window, window.mouse_position()),
            job: None,
            confirm: None,
            input_mode: None,
            previous_layout,
            status: String::new(),
            search_allowed: false,
            index_ready: None,
            monitor: platform::display(prefs.primary_monitor, pinned.as_deref(), cx),
            filters: Arc::new(filters::Filters::new(&rules, prefs.hide_system_files)),
            rules,
            pinned,
            mode: Mode::Search,
            clock: None,
            geometry: None,
            page: 64,
            next_page: None,
            menu: None,
            menu_serial: 0,
            menu_closing: None,
            scroll: gpui::UniformListScrollHandle::new(),
            drag: std::rc::Rc::default(),
            visuals: None,
            embedded: None,
            _subscriptions: subscriptions,
        };
        this.rebuild_candidates(cx);
        this.query(cx);
        this
    }

    fn apply_settings(
        &mut self,
        store: &Entity<SettingsStore>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        crate::workspace::apply_launcher_theme(window, cx);
        let (prefs, language, excluded, pinned) = {
            let s = &store.read(cx).settings;
            (
                s.launcher_results,
                s.language,
                s.launcher_excluded.clone(),
                s.launcher_display.clone(),
            )
        };
        let language_changed = language != self.language;
        if language_changed {
            self.language = language;
            let locale = language.locale();
            let prompt = if self.mode == Mode::Exclude {
                t!("launcher.pick_app", locale = &locale)
            } else {
                t!("launcher.prompt", locale = &locale)
            }
            .into_owned();
            self.input
                .update(cx, |input, cx| input.set_placeholder(prompt, cx));
        }
        if language_changed
            || self.search_allowed != GlobalSearch::allowed(cx)
            || prefs != self.prefs
            || self.rules != excluded
            || self.pinned != pinned
        {
            self.rules = excluded;
            self.filters = Arc::new(filters::Filters::new(&self.rules, prefs.hide_system_files));
            if self.prefs.primary_monitor != prefs.primary_monitor
                || self.pinned != pinned
                || self.prefs.position != prefs.position
            {
                self.pinned = pinned;
                self.monitor = platform::display(prefs.primary_monitor, self.pinned.as_deref(), cx);
                self.geometry = None;
            }
            if self.prefs.clock_format != prefs.clock_format {
                self.clock = None;
            }
            let enable_apps = prefs.apps && !self.prefs.apps;
            self.prefs = prefs;
            if enable_apps {
                self.catalog.update(cx, Catalog::refresh);
            }
            self.rebuild_candidates(cx);
            self.query(cx);
        } else if self.mode == Mode::Search {
            self.merge(cx);
            cx.notify();
        }
    }
    fn rebuild_candidates(&mut self, cx: &App) {
        let mut catalog = vec![];
        for (key, label) in system_commands() {
            if self.mode == Mode::Exclude {
                break;
            }
            if matches!(
                key,
                "lock" | "sleep" | "hibernate" | "signout" | "restart" | "shutdown"
            ) {
                if !self.prefs.actions {
                    continue;
                }
            } else if !self.prefs.settings {
                continue;
            }
            catalog.push(Row {
                label: label.into_owned(),
                detail: t!("launcher.system").into_owned(),
                file: None,
                target: Target::System(key),
            });
        }
        if self.prefs.apps || self.mode == Mode::Exclude {
            catalog.extend_from_slice(&self.catalog.read(cx).apps);
        }
        catalog.retain(|r| !self.filters.hides_command(&r.target));
        self.names = catalog.iter().map(|r| r.label.clone()).collect();
        self.candidates = catalog.into_iter().map(Candidate::new).collect();
    }
    fn immediate(&mut self, cx: &mut Context<Self>) {
        let committed = self.input.read(cx).committed_text();
        let text = committed.trim();
        self.instant.clear();
        if !text.is_empty() && !self.formats_active() {
            let lower = text.to_lowercase();
            let history = self
                .prefs
                .frequent
                .then(|| self.history.read(cx).snapshot());
            let mut matched = vec![false; self.candidates.len()];
            for index in iris_core::filter::rank_path_indices(&self.names, text) {
                matched[index] = true;
                let candidate = &self.candidates[index];
                self.instant.push(candidate.ranked(
                    &lower,
                    candidate.alias_tier(&lower),
                    history.as_deref(),
                ));
            }
            for (i, candidate) in self.candidates.iter().enumerate() {
                if !matched[i]
                    && let Some(tier) = candidate.alias_tier(&lower)
                {
                    self.instant
                        .push(candidate.ranked(&lower, Some(tier), history.as_deref()));
                }
            }
            self.instant.sort_by_key(|(priority, _)| *priority);
        }
        self.merge(cx);
        cx.notify();
    }
    fn is_pinned_for_query(&self, row: &Row, cx: &App) -> bool {
        if self.mode != Mode::Search {
            return false;
        }
        let query = self.input.read(cx).committed_text();
        let query = query.trim();
        if query.is_empty() {
            return false;
        }
        let Some(key) = row.target.pin_key() else {
            return false;
        };
        SettingsStore::try_global(cx).is_some_and(|store| {
            store
                .read(cx)
                .settings
                .launcher_query_pin_rank(query, &key)
                .is_some()
        })
    }
    fn merge(&mut self, cx: &App) {
        let keep = self
            .rows
            .get(self.selected)
            .filter(|_| self.navigated)
            .map(|r| r.target.clone());
        self.rows.clear();
        let query = self.input.read(cx).committed_text().trim().to_lowercase();
        if query.is_empty() && !self.formats_active() {
            self.selected = 0;
            return;
        }
        let mut files = self.files.as_slice();
        for &(priority, ref row) in &self.instant {
            let cut = files.partition_point(|(key, _)| *key < priority);
            self.rows
                .extend(files[..cut].iter().map(|(_, r)| Arc::clone(r)));
            self.rows.push(Arc::clone(row));
            files = &files[cut..];
        }
        self.rows.extend(files.iter().map(|(_, r)| Arc::clone(r)));
        let mut pinned_count = 0;
        if self.mode == Mode::Search
            && let Some(store) = SettingsStore::try_global(cx)
        {
            let settings = &store.read(cx).settings;
            if settings.launcher_query_pins.contains_key(&query) {
                let mut pinned: Vec<(usize, Arc<Row>)> = Vec::new();
                let mut rest: Vec<Arc<Row>> = Vec::with_capacity(self.rows.len());
                for row in self.rows.drain(..) {
                    if let Some(rank) = row
                        .target
                        .pin_key()
                        .and_then(|key| settings.launcher_query_pin_rank(&query, &key))
                    {
                        pinned.push((rank, row));
                    } else {
                        rest.push(row);
                    }
                }
                pinned.sort_by_key(|(rank, _)| *rank);
                pinned_count = pinned.len();
                self.rows = pinned.into_iter().map(|(_, row)| row).chain(rest).collect();
            }
        }
        if self.mode == Mode::Search && self.prefs.apps {
            duplicates::collapse(
                &mut self.rows,
                pinned_count,
                &self.catalog.read(cx).commands,
            );
        }
        if self.prefs.max_results > 0 {
            self.rows.truncate(usize::from(self.prefs.max_results));
        }
        if self.prefs.files && !self.search_allowed && self.mode == Mode::Search {
            self.rows.push(Arc::new(Row {
                label: t!("launcher.open_index_settings").into_owned(),
                detail: t!("launcher.search_required").into_owned(),
                file: None,
                target: Target::SearchSettings,
            }));
        }
        self.selected = keep
            .and_then(|t| self.rows.iter().position(|r| r.target == t))
            .unwrap_or_default();
    }
    fn index_state(index: &GlobalSearch) -> Option<(u64, u64)> {
        index
            .enabled()
            .then_some((index.revision, index.results_version))
    }

    fn query(&mut self, cx: &mut Context<Self>) {
        self.job = None;
        self.navigated = false;
        self.page = match self.prefs.max_results {
            0 => 64,
            cap => usize::from(cap).min(64),
        };
        self.next_page = None;
        self.menu = None;
        self.menu_closing = None;
        self.scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
        self.status.clear();
        self.files.clear();
        self.rows.clear();
        let query = self.input.read(cx).committed_text().trim().to_owned();
        self.search_allowed = GlobalSearch::allowed(cx);
        if !self.supports_formats() {
            self.formats.clear();
        }
        if !self.supports_formats() || (query.is_empty() && !self.formats_active()) {
            self.format_bar.close();
        }
        self.index_ready = GlobalSearch::global(cx).and_then(|idx| Self::index_state(idx.read(cx)));
        self.immediate(cx);
        if (query.is_empty() && !self.formats_active())
            || self.index_ready.is_none()
            || !self.supports_formats()
        {
            return;
        }
        self.load_files(query, cx);
    }
    fn load_files(&mut self, query: String, cx: &mut Context<Self>) {
        GlobalSearch::ensure_query_index(cx);
        self.next_page = None;
        let idx = GlobalSearch::global(cx);
        let history = self
            .prefs
            .frequent
            .then(|| self.history.read(cx).snapshot());
        if self.files.is_empty() {
            self.status.clear();
        }
        let max_results = usize::from(self.prefs.max_results);
        let limit = self.page;
        let filters = Arc::clone(&self.filters);
        let registered = Arc::clone(&self.catalog.read(cx).paths);
        let apps = self.prefs.apps && !self.formats_active();
        let lower = query.to_lowercase();
        let query = iris_core::index_query::with_file_formats(&query, &self.formats);
        let cancelled = Arc::new(std::sync::atomic::AtomicBool::default());
        self.job = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(35))
                .await;
            let _cancel = crate::global_search::CancelOnDrop(Arc::clone(&cancelled));
            let task = cx.update(|cx| {
                idx.and_then(|i| {
                    i.read(cx)
                        .search_with_history(query, limit, false, history.clone(), cx)
                })
            });
            let Some(task) = task else {
                let _ = this.update(cx, |this, cx| {
                    this.job = None;
                    this.status = t!("launcher.building").into_owned();
                    cx.notify();
                });
                return;
            };
            let view = this.clone();
            let later = cx.spawn(async move |cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(115))
                    .await;
                let _ = view.update(cx, |this, cx| {
                    if this.files.is_empty() {
                        this.status = t!("list.searching").into_owned();
                        cx.notify();
                    }
                });
            });
            let found = task.await;
            drop(later);
            let saturated = found.exact.len() >= limit
                || found
                    .similar
                    .as_ref()
                    .is_some_and(|items| items.len() >= limit)
                || found.exact.len() + found.similar.as_ref().map_or(0, Vec::len) >= limit;
            let files = cx
                .background_executor()
                .spawn(async move {
                    build_file_rows(
                        found,
                        &lower,
                        history.as_deref(),
                        &filters,
                        &registered,
                        apps,
                        max_results,
                        &cancelled,
                    )
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.job = None;
                this.status.clear();
                this.files = files;
                this.next_page = (saturated
                    && (max_results == 0 || this.files.len() < max_results))
                    .then(|| limit.saturating_mul(2));
                this.merge(cx);
                // Other providers can fill the first screen even when the
                // first page of indexed files was entirely excluded.
                let next = GlobalSearch::global(cx).and_then(|idx| Self::index_state(idx.read(cx)));
                if this.index_ready != next && next.is_some() {
                    this.index_ready = next;
                    this.reload_current_page(cx);
                } else if this.files.len() < this.visible_limit() {
                    this.fetch_near_end(this.rows.len(), cx);
                }
                cx.notify();
            });
        }));
    }
    fn fetch_near_end(&mut self, end: usize, cx: &mut Context<Self>) {
        if end.saturating_add(4) >= self.rows.len()
            && let Some(next) = self.next_page.take()
        {
            self.page = next;
            self.reload_current_page(cx);
        }
    }

    fn reload_current_page(&mut self, cx: &mut Context<Self>) {
        let query = self.input.read(cx).committed_text().trim().to_owned();
        self.load_files(query, cx);
    }

    fn visible_limit(&self) -> usize {
        usize::from(self.prefs.visible_rows())
    }

    fn supports_formats(&self) -> bool {
        self.search_allowed && self.mode == Mode::Search && self.prefs.files
    }

    fn formats_active(&self) -> bool {
        self.supports_formats() && !self.formats.is_empty()
    }

    fn change_formats(
        &mut self,
        action: crate::search_formats::Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let change = self.format_bar.change(
            &crate::search_formats::recommended(cx),
            &mut self.formats,
            action,
            window,
            cx,
            Self::change_formats,
        );
        if change.restore_focus {
            window.focus(&self.input.read(cx).focus_handle(cx), cx);
        }
        if change.filters {
            self.query(cx);
        }
        cx.notify();
    }
    fn record_pointer(&mut self, position: gpui::Point<gpui::Pixels>, window: &Window) -> bool {
        let Some(at) = platform::cursor_on_screen(window, position) else {
            return false;
        };
        self.pointer.replace(at).is_some_and(|before| before != at)
    }

    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        self.fetch_near_end(index.saturating_add(1), cx);
        self.navigated = true;
        self.selected = index;
        self.menu = None;
        self.scroll
            .scroll_to_item(index, gpui::ScrollStrategy::Nearest);
        cx.notify();
    }
    fn close(&mut self, window: &mut Window) {
        self.input_mode.take();
        window.remove_window();
    }
    fn choose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.confirm.is_some() {
            return;
        }
        let Some(row) = self.rows.get(self.selected).cloned() else {
            return;
        };
        if self.mode == Mode::Exclude {
            if let Some(rule) = row.exclusion() {
                filters::exclude(rule, cx);
            }
            self.close(window);
            return;
        }
        let target = row.target.clone();
        if target == Target::SearchSettings {
            let workspace = crate::app_windows::last_window(cx).or_else(|| {
                let services = cx.try_global::<LauncherServices>()?.0.clone();
                crate::open_explorer(cx, &services, None, None, Instant::now());
                crate::app_windows::last_window(cx)
            });
            if let Some(workspace) = workspace
                && workspace
                    .update(cx, |workspace, window, cx| {
                        workspace.open_search_settings(window, cx);
                        crate::app_windows::bring_to_front(window, None);
                    })
                    .is_ok()
            {
                self.close(window);
                cx.activate(true);
            }
            return;
        }
        if matches!(
            target,
            Target::System("lock" | "sleep" | "hibernate" | "signout" | "restart" | "shutdown")
        ) {
            self.confirm_action(row, window, cx);
            return;
        }
        self.execute_row(&row, window, cx);
    }
    fn execute_row(&mut self, row: &Row, window: &mut Window, cx: &mut Context<Self>) {
        let target = row.target.clone();
        if self.prefs.frequent
            && let Some(path) = target.history_path()
        {
            let query = self.input.read(cx).committed_text().trim().to_lowercase();
            self.history.update(cx, |h, cx| {
                h.record_selection(&path, false, cx);
                if matches!(target, Target::File(_)) {
                    h.record_selection(
                        &query_file_key(&query, &iris_core::path::key(&path)),
                        false,
                        cx,
                    );
                }
            });
        }
        if SettingsStore::global(cx)
            .read(cx)
            .settings
            .open_folders_in_iris
            && let Some(services) = cx.try_global::<LauncherServices>().map(|s| s.0.clone())
        {
            let direct = match &target {
                Target::System("recycle") => Some(iris_core::takeover::Target::RecycleBin),
                Target::File(p) if row.is_folder() => {
                    Some(iris_core::takeover::Target::Folder(p.clone()))
                }
                _ => None,
            };
            if let Some(direct) = direct {
                self.close(window);
                cx.defer(move |cx| {
                    crate::open_target(cx, &services, direct, &[], None);
                });
                return;
            }
        }
        let shell = Arc::clone(&self.shell);
        self.close(window);
        crate::explorer::spawn_thread("launcher-open", move || {
            if let Err(error) = platform::execute(target, shell.as_ref()) {
                log::warn!("Launcher open: {error}");
                platform::show_error(&format!("{}\n{error}", t!("launcher.failed")));
            }
        });
    }
}
fn build_file_rows(
    found: crate::global_search::Found,
    lower: &str,
    history: Option<&iris_core::frecency::FrecencySnapshot>,
    filters: &filters::Filters,
    registered: &std::collections::HashMap<String, String>,
    apps: bool,
    max_results: usize,
    cancelled: &std::sync::atomic::AtomicBool,
) -> Vec<(Priority, Arc<Row>)> {
    let mut seen_paths = std::collections::HashSet::new();
    let mut files: Vec<_> = found
        .exact
        .into_iter()
        .chain(found.similar.into_iter().flatten())
        .take_while(|_| !cancelled.load(std::sync::atomic::Ordering::Relaxed))
        .filter(|hit| {
            seen_paths.insert(iris_core::path::key(&hit.path))
                && !filters.hides_file(&hit.path)
                && !hit
                    .path
                    .extension()
                    .filter(|ext| {
                        ext.eq_ignore_ascii_case("exe") || ext.eq_ignore_ascii_case("lnk")
                    })
                    .and_then(|_| registered.get(&iris_core::path::key(&hit.path)))
                    .is_some_and(|id| apps || filters.hides_command(&Target::App(id.clone())))
        })
        .map(|hit| {
            let label = hit
                .path
                .file_name()
                .unwrap_or(hit.path.as_os_str())
                .to_string_lossy()
                .into_owned();
            let row = Row {
                label,
                detail: hit.path.display().to_string(),
                file: Some(FileFacts {
                    folder: hit.is_dir,
                    bytes: hit.size,
                    modified: hit.modified,
                }),
                target: Target::File(hit.path),
            };
            (row.priority(lower, history), Arc::new(row))
        })
        .collect();
    files.sort_by_key(|(key, _)| *key);
    if max_results > 0 {
        files.truncate(max_results);
    }
    files
}
fn query_file_key(query: &str, path: &str) -> PathBuf {
    PathBuf::from(format!("launcher-query:{}:{query}:{path}", query.len()))
}
impl Row {
    fn priority(
        &self,
        query: &str,
        history: Option<&iris_core::frecency::FrecencySnapshot>,
    ) -> Priority {
        self.priority_with(
            query,
            history,
            &self.label.to_lowercase(),
            self.alias_tier(query),
        )
    }

    fn priority_with(
        &self,
        query: &str,
        history: Option<&iris_core::frecency::FrecencySnapshot>,
        name: &str,
        alias: Option<u8>,
    ) -> Priority {
        let tier = if name == query {
            0
        } else if name.starts_with(query) {
            1
        } else if name.contains(query) {
            2
        } else {
            3
        };
        let tier = tier.min(alias.unwrap_or(3));
        let native = matches!(self.target, Target::App(_) | Target::System(_));
        let (score, specific) = history
            .filter(|h| !h.is_empty())
            .and_then(|h| {
                self.target.history_path().map(|p| {
                    let path = iris_core::path::key(&p);
                    let score = h.value_of(&path);
                    let specific = if native || score == 0. {
                        0.
                    } else {
                        h.value_of(&iris_core::path::key(&query_file_key(query, &path)))
                    };
                    (score, specific)
                })
            })
            .unwrap_or((0., 0.));
        (
            !(matches!(self.target, Target::System(_)) && (name == query || alias == Some(0))),
            std::cmp::Reverse(
                if native { 50 } else { 0 }
                    + [36, 26, 14, 0][usize::from(tier)]
                    + i32::from(native && name == query)
                    + if native {
                        0
                    } else {
                        ((score * 12.).min(60.) + (specific * 24.).min(72.)) as i32
                    },
            ),
            tier,
            std::cmp::Reverse(score.to_bits()),
        )
    }
    fn alias_tier(&self, query: &str) -> Option<u8> {
        if matches!(self.target, Target::App(_)) {
            return Candidate::new(self.clone()).alias_tier(query);
        }
        let Target::System(key) = self.target else {
            return None;
        };
        system_aliases(key)
            .split('|')
            .filter(|a| a.starts_with(query))
            .map(|a| u8::from(a != query))
            .min()
    }
}
/// Normalized once per catalog change, not on every keystroke or file-result batch.
struct Candidate {
    row: Arc<Row>,
    lower: String,
    stem: Option<String>,
    words: Vec<String>,
}

impl Candidate {
    fn new(row: Row) -> Self {
        let lower = row.label.to_lowercase();
        let stem = if let Target::App(id) = &row.target {
            Some(
                std::path::Path::new(id)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or(id)
                    .to_lowercase(),
            )
        } else {
            None
        };
        let words = stem.as_ref().map_or_else(Vec::new, |stem| {
            let boundary = |c: char| !c.is_alphanumeric();
            row.label
                .split(boundary)
                .map(str::to_lowercase)
                .chain(stem.split(boundary).map(str::to_owned))
                .filter(|s| !s.is_empty())
                .collect()
        });
        Self {
            row: Arc::new(row),
            lower,
            stem,
            words,
        }
    }

    fn alias_tier(&self, query: &str) -> Option<u8> {
        let Some(stem) = &self.stem else {
            return self.row.alias_tier(query);
        };
        if (!stem.is_empty() && stem.starts_with(query))
            || self.words.iter().any(|s| s.starts_with(query))
        {
            Some(u8::from(
                !(self.row.label.eq_ignore_ascii_case(query) || stem == query),
            ))
        } else {
            None
        }
    }

    fn ranked(
        &self,
        query: &str,
        alias: Option<u8>,
        history: Option<&iris_core::frecency::FrecencySnapshot>,
    ) -> (Priority, Arc<Row>) {
        (
            self.row.priority_with(query, history, &self.lower, alias),
            Arc::clone(&self.row),
        )
    }
}

fn system_commands() -> [(&'static str, std::borrow::Cow<'static, str>); 26] {
    [
        ("settings", t!("launcher.settings")),
        ("recycle", t!("recycle.title")),
        ("taskmgr", t!("launcher.taskmgr")),
        ("control", t!("launcher.control")),
        ("display", t!("launcher.display")),
        ("network", t!("launcher.network")),
        ("sound", t!("launcher.sound")),
        ("bluetooth", t!("launcher.bluetooth")),
        ("appsfeatures", t!("launcher.apps_features")),
        ("update", t!("launcher.windows_update")),
        ("personalization", t!("launcher.personalization")),
        ("privacy", t!("launcher.privacy")),
        ("storage", t!("launcher.storage")),
        ("time", t!("launcher.time_language")),
        ("power", t!("launcher.power_settings")),
        ("cmd", t!("launcher.cmd")),
        ("powershell", t!("launcher.powershell")),
        ("devmgmt", t!("launcher.devmgmt")),
        ("services", t!("launcher.services")),
        ("regedit", t!("launcher.regedit")),
        ("lock", t!("launcher.lock")),
        ("sleep", t!("launcher.sleep")),
        ("hibernate", t!("launcher.hibernate")),
        ("signout", t!("launcher.signout")),
        ("restart", t!("launcher.restart")),
        ("shutdown", t!("launcher.shutdown")),
    ]
}

fn system_aliases(key: &str) -> &'static str {
    match key {
        "recycle" => "recycle bin|recycle|trash|回收站|資源回收筒",
        "shutdown" => "shutdown|shut down|power off|关机|關機",
        "restart" => "restart|reboot|重启|重新启动|重啟",
        "lock" => "lock|lock screen|锁屏|锁定|鎖定",
        "sleep" => "sleep|suspend|standby|睡眠|待机|待機",
        "hibernate" => "hibernate|休眠",
        "signout" => "sign out|signout|log off|logoff|logout|注销|登出",
        "sound" => "sound|audio|volume|声音|音量|音效",
        "taskmgr" => "taskmgr|task manager|任务管理器|工作管理員",
        "control" => "control|control panel|控制面板|控制台",
        "display" => "display|screen|resolution|显示|顯示",
        "network" => "network|wifi|ethernet|internet|网络|網路",
        "bluetooth" => "bluetooth|devices|蓝牙|藍牙",
        "appsfeatures" => "apps|programs|uninstall|features|应用和功能|应用程序|應用程式|卸载",
        "update" => "windows update|update|更新",
        "personalization" => "personalization|theme|wallpaper|background|个性化|個人化|主题",
        "privacy" => "privacy|security|隐私|隱私|安全",
        "storage" => "storage|disk|space|存储|儲存",
        "time" => "time|date|language|region|时间|日期|语言|語言",
        "power" => "power|battery|电源|電池|電源",
        "cmd" => "cmd|command prompt|命令提示符|命令提示字元",
        "powershell" => "powershell|terminal|终端|終端",
        "devmgmt" => "devmgmt|device manager|设备管理器|裝置管理員",
        "services" => "services|服务|服務",
        "regedit" => "regedit|registry|注册表|登錄檔",
        _ => "settings|windows settings|设置|設定",
    }
}
