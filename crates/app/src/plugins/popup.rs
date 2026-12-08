//! Declarative, host-rendered search popups for approved plugins.

mod clock;
mod confirm;
#[cfg(test)]
mod tests;
mod view;
mod visuals;

use crate::plugins::delivery::RequestId;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crate::platform::plugins::{
    desktop as platform_desktop, input as input_mode, popup as platform,
};
use gpui::{
    App, AppContext, Context, Entity, Focusable, KeyBinding, Subscription, Task, Window,
    WindowBounds, WindowHandle, WindowId, WindowKind, WindowOptions, actions, div, prelude::*, svg,
};
use iris_plugin_api::popup::{Options, Row, Target};
use iris_plugin_api::request::popup::{Handle, Open, Update};
use rust_i18n::t;
use serde_json::json;

use super::{
    Host, desktop, dispatch,
    permissions::{self, Permission},
    services as api, ui,
};
use crate::{
    a11y::A11yExt as _,
    assets::Icon,
    settings::SettingsStore,
    shell::Shell,
    text_input::{InputEvent, TextInput},
    theme::{self, UiFont as _},
};

const MAX_ROWS: usize = 4096;
const MAX_PAGE: usize = 64;
const MAX_OPEN: usize = 4;
const QUERY_DELAY: Duration = Duration::from_millis(35);

actions!(plugin_popup, [Previous, Next, RevealResult]);

#[derive(Default)]
pub(super) struct State {
    next: u64,
    open: BTreeMap<String, Active>,
}

struct Active {
    _activity: Option<super::delivery::Lease>,
    id: u64,
    window: WindowHandle<Popup>,
}

#[derive(PartialEq, Eq)]
enum Pagination {
    End,
    Ready,
    Requested,
}

pub(super) fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("up", Previous, Some("PluginSearchPopup")),
        KeyBinding::new("down", Next, Some("PluginSearchPopup")),
        KeyBinding::new("shift-enter", RevealResult, Some("PluginSearchPopup")),
    ]);
}

pub(super) fn display_info(cx: &App) -> serde_json::Value {
    let displays: Vec<_> = cx.displays().iter().enumerate().filter_map(|(i, display)| {
        let (id, name) = platform::display_identity(display.as_ref())?;
        let bounds = display.bounds();
        Some(json!({"id": id, "name": name, "number": i + 1, "width": f32::from(bounds.size.width),
            "height": f32::from(bounds.size.height)}))
    }).collect();
    json!({"displays": displays})
}

pub(super) fn display_choices(selected: &str, cx: &App) -> Vec<super::manifest::Choice> {
    let mut choices = vec![
        super::manifest::Choice {
            value: "current".into(),
            label: t!("plugins.display_current").into_owned().into(),
        },
        super::manifest::Choice {
            value: "primary".into(),
            label: t!("plugins.display_primary").into_owned().into(),
        },
    ];
    choices.extend(
        cx.displays()
            .iter()
            .enumerate()
            .filter_map(|(index, display)| {
                let (value, name) = platform::display_identity(display.as_ref())?;
                let dims = display.bounds().size;
                Some(super::manifest::Choice {
                    value,
                    label: format!(
                        "{} {} · {name} {:.0} × {:.0}",
                        t!("plugins.display_number"),
                        index + 1,
                        f32::from(dims.width),
                        f32::from(dims.height)
                    )
                    .into(),
                })
            }),
    );
    if !choices.iter().any(|choice| choice.value == selected) {
        choices.push(super::manifest::Choice {
            value: selected.to_owned(),
            label: t!("plugins.display_offline").into_owned().into(),
        });
    }
    choices
}

fn services(cx: &App) -> Option<crate::explorer::Services> {
    cx.global::<Host>().services.clone()
}

fn allowed(plugin: &str, cx: &App) -> bool {
    permissions::allowed(plugin, Permission::SearchPopup, cx)
}

pub(super) fn open(plugin: &str, id: RequestId, request: Open, cx: &mut App) {
    let result = ui::claim_invocation(plugin, request.invocation, cx)
        .and_then(|_| show(plugin, request, cx));
    match result {
        Ok(view) => api::respond(
            plugin,
            id,
            json!({ "opened": view.is_some(), "view_id": view }),
            cx,
        ),
        Err(error) => api::respond_error(plugin, id, error, cx),
    }
}

fn show(plugin: &str, request: Open, cx: &mut App) -> Result<Option<u64>, &'static str> {
    let mut options = request.options;
    if ui::plain_text(&options.title, 120, false).is_none()
        || ui::plain_text(&options.placeholder, 120, false).is_none()
        || !(1..=9).contains(&options.visible_rows)
        || options.size > 2
        || options.position > 3
        || options.clock > 8
        || options.display.as_ref().is_some_and(|id| id.len() > 512)
    {
        return Err("invalid_popup");
    }
    options.preview &= permissions::allowed(plugin, Permission::FileMedia, cx);
    let previous = cx
        .global::<Host>()
        .popups
        .open
        .get(plugin)
        .map(|active| active.window);
    if let Some(previous) = previous {
        if let Ok(Some(confirming)) = previous.update(cx, |this, window, _| {
            if this.closing {
                return None;
            }
            if this.confirm.is_open() {
                return Some(Some(this.id));
            }
            this.close(window);
            Some(None)
        }) && (request.toggle || confirming.is_some())
        {
            return Ok(confirming);
        }
    } else if cx.global::<Host>().popups.open.len() >= MAX_OPEN {
        return Err("popup_limit");
    }
    let monitor = platform::display(options.primary, options.display.as_deref(), cx);
    if options.display.is_some() && monitor.is_none() {
        return Err("display_unavailable");
    }
    let shell = services(cx).ok_or("window_unavailable")?.shell;
    let state = &mut cx.global_mut::<Host>().popups;
    state.next = state.next.checked_add(1).ok_or("popup_limit")?;
    let id = state.next;
    let zoom = view::zoom(options.size);
    let scale = SettingsStore::global(cx).read(cx).settings.ui_scale;
    theme::set_scale(scale);
    let bounds = platform::initial_bounds(
        monitor,
        theme::scaled_px(view::width(options.preview) * zoom),
        theme::scaled_px(52. * zoom),
        options.position,
        cx,
    );
    let preceding_layout = options
        .english_input
        .then(input_mode::PreviousLayout::capture)
        .flatten();
    let window = cx
        .open_window(
            WindowOptions {
                display_id: monitor,
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                kind: WindowKind::PopUp,
                titlebar: None,
                is_resizable: false,
                is_minimizable: false,
                ..Default::default()
            },
            |window, cx| {
                apply_theme(options.follow_material, window, cx);
                cx.new(|cx| {
                    Popup::new(
                        plugin,
                        id,
                        options,
                        monitor,
                        shell,
                        preceding_layout,
                        window,
                        cx,
                    )
                })
            },
        )
        .map_err(|error| {
            log::warn!("Plugin popup for {plugin}: {error}");
            "window_unavailable"
        })?;
    let activity = super::hold(plugin, cx);
    cx.global_mut::<Host>().popups.open.insert(
        plugin.to_owned(),
        Active {
            id,
            window,
            _activity: activity,
        },
    );
    crate::resident::leave();
    let _ = window.update(cx, Popup::activate);
    Ok(Some(id))
}

fn apply_theme(follow_material: bool, window: &mut Window, cx: &mut App) {
    crate::workspace::apply_theme(window, cx);
    if !follow_material {
        window.set_background_appearance(gpui::WindowBackgroundAppearance::Opaque);
    }
}

fn row_valid(row: &Row, plugin: &str, cx: &App) -> bool {
    ui::plain_text(&row.label, 512, false).is_some()
        && (row.detail.is_empty() || ui::plain_text(&row.detail, 2048, false).is_some())
        && row.actions.len() <= 5
        && row.actions.iter().all(|action| {
            super::manifest::valid_id(&action.id)
                && ui::plain_text(&action.label, 80, false).is_some()
        })
        && match &row.target {
            Target::File(path) => valid_path(path),
            Target::App(id) => {
                permissions::allowed(plugin, Permission::ApplicationCatalog, cx)
                    && desktop::application(id, cx).is_some()
            }
            Target::System(id) => desktop::action_allowed(id),
            Target::Callback => row.file.is_none(),
        }
}

fn valid_path(path: &Path) -> bool {
    let name = path.to_string_lossy();
    (path.is_absolute() || iris_core::remote::is_remote(path))
        && name.len() <= 4096
        && !name.contains('\0')
}

trait RowDisplay {
    fn is_folder(&self) -> bool;
    fn category(&self) -> String;
    fn fallback(&self, edge: gpui::Pixels) -> gpui::AnyElement;
}

fn unix_time(seconds: f64) -> Option<std::time::SystemTime> {
    let elapsed = Duration::try_from_secs_f64(seconds.abs()).ok()?;
    if seconds.is_sign_negative() {
        std::time::UNIX_EPOCH.checked_sub(elapsed)
    } else {
        std::time::UNIX_EPOCH.checked_add(elapsed)
    }
}

pub(super) fn update(plugin: &str, id: RequestId, request: Update, cx: &mut App) {
    let result = owner(plugin, request.view_id, cx).and_then(|window| {
        if request.rows.len() > MAX_PAGE
            || request.status.len() > 512
            || (!request.status.is_empty() && ui::plain_text(&request.status, 512, false).is_none())
            || request.rows.iter().any(|row| !row_valid(row, plugin, cx))
        {
            return Err("invalid_popup_rows");
        }
        window
            .update(cx, |view, _, cx| view.replace(request, cx))
            .unwrap_or(Err("window_unavailable"))
    });
    answer(plugin, id, result, cx);
}

pub(super) fn close(plugin: &str, id: RequestId, request: Handle, cx: &mut App) {
    let result = owner(plugin, request.view_id, cx).and_then(|window| {
        window
            .update(cx, |view, window, _| view.close(window))
            .map_err(|_err| "window_unavailable")
    });
    answer(plugin, id, result, cx);
}

fn answer(plugin: &str, id: RequestId, result: Result<(), &'static str>, cx: &App) {
    match result {
        Ok(()) => api::respond(plugin, id, json!({"accepted": true}), cx),
        Err(error) => api::respond_error(plugin, id, error, cx),
    }
}

fn owner(plugin: &str, id: u64, cx: &App) -> Result<WindowHandle<Popup>, &'static str> {
    cx.global::<Host>()
        .popups
        .open
        .get(plugin)
        .filter(|active| active.id == id)
        .map(|active| active.window)
        .ok_or("unknown_popup")
}

pub(super) fn window_closed(id: WindowId, cx: &mut App) {
    let owner = cx
        .global::<Host>()
        .popups
        .open
        .iter()
        .find(|(_, active)| active.window.window_id() == id)
        .map(|(plugin, active)| (plugin.clone(), active.id));
    if let Some((plugin, view)) = owner {
        cx.global_mut::<Host>().popups.open.remove(&plugin);
        dispatch(
            &plugin,
            iris_plugin_api::POPUP_EVENT,
            &json!({"kind": "closed", "view_id": view}),
            cx,
        );
    }
}

pub(super) fn settings_changed(cx: &mut App) {
    let windows: Vec<_> = cx
        .global::<Host>()
        .popups
        .open
        .iter()
        .filter(|(plugin, _)| !allowed(plugin, cx))
        .map(|(_, active)| active.window)
        .collect();
    for window in windows {
        let _ = window.update(cx, |view, window, _| view.close(window));
    }
}

struct Popup {
    plugin: String,
    id: u64,
    revision: u64,
    input: Entity<TextInput>,
    options: Options,
    shell: Arc<dyn Shell>,
    rows: Vec<Arc<Row>>,
    selected: usize,
    status: String,
    index_status: &'static str,
    navigator_moved: bool,
    pagination: Pagination,
    closing: bool,
    pending: Option<Task<()>>,
    scroll: gpui::UniformListScrollHandle,
    drag: crate::scrollbar::ScrollbarDrag,
    menu: Option<gpui::Point<gpui::Pixels>>,
    monitor: Option<gpui::DisplayId>,
    geometry: Option<(gpui::Pixels, gpui::Pixels)>,
    clock: Option<Entity<clock::Clock>>,
    confirm: crate::components::DialogSlot<confirm::PowerConfirmation>,
    input_mode: Option<input_mode::EnglishMode>,
    previous_layout: Option<input_mode::PreviousLayout>,
    visuals: Option<visuals::Visuals>,
    embedded: Option<(
        PathBuf,
        Entity<crate::explorer::EmbeddedPreview>,
        Subscription,
    )>,
    _subscriptions: Vec<Subscription>,
}

impl Popup {
    fn new(
        plugin: &str,
        id: u64,
        options: Options,
        monitor: Option<gpui::DisplayId>,
        shell: Arc<dyn Shell>,
        previous_layout: Option<input_mode::PreviousLayout>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let placeholder = options.placeholder.clone();
        let input = cx.new(|cx| TextInput::new(placeholder, cx));
        window.focus(&input.read(cx).focus_handle(cx), cx);
        let store = SettingsStore::global(cx);
        let mut subscriptions = vec![
            cx.subscribe_in(
                &input,
                window,
                |this: &mut Self, _, event, window, cx| match event {
                    InputEvent::Changed => this.query(cx),
                    InputEvent::Confirm => this.choose(window, cx),
                    InputEvent::Cancel if this.menu.take().is_some() => cx.notify(),
                    InputEvent::Cancel if !this.confirm.is_open() => this.close(window),
                    InputEvent::Cancel => {}
                },
            ),
            cx.observe_window_activation(window, |this, window, _| {
                if !window.is_window_active() {
                    this.close(window);
                }
            }),
            cx.observe_window_appearance(window, Self::theme_changed),
            cx.observe_in(&store, window, |this, _, window, cx| {
                this.theme_changed(window, cx);
            }),
        ];
        if permissions::allowed(plugin, Permission::Search, cx)
            && let Some(index) = crate::global_search::GlobalSearch::global(cx)
        {
            subscriptions.push(cx.observe(&index, |this, _, cx| {
                let status = api::index_status(cx);
                if this.index_status != status {
                    this.index_status = status;
                    this.event("index_changed", None, cx);
                }
            }));
        }
        Self {
            plugin: plugin.to_owned(),
            id,
            revision: 0,
            input,
            options,
            shell,
            rows: Vec::new(),
            selected: 0,
            status: String::new(),
            index_status: api::index_status(cx),
            navigator_moved: false,
            pagination: Pagination::End,
            closing: false,
            pending: None,
            scroll: gpui::UniformListScrollHandle::new(),
            drag: std::rc::Rc::default(),
            menu: None,
            monitor,
            geometry: None,
            clock: None,
            confirm: crate::components::DialogSlot::new(),
            input_mode: None,
            previous_layout,
            visuals: None,
            embedded: None,
            _subscriptions: subscriptions,
        }
    }

    fn activate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.activate_window();
        crate::app_windows::bring_to_front(window, None);
        if self.options.english_input {
            let view = cx.weak_entity();
            window.on_next_frame(move |window, _| {
                window.on_next_frame(move |window, cx| {
                    let _ = view.update(cx, |view, cx| {
                        if window.is_window_active()
                            && view.input.read(cx).focus_handle(cx).is_focused(window)
                        {
                            view.input_mode = crate::explorer::Explorer::owner_from(window)
                                .and_then(|hwnd| {
                                    input_mode::EnglishMode::enter(hwnd, view.previous_layout)
                                });
                        }
                    });
                });
            });
        }
    }

    fn theme_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        apply_theme(self.options.follow_material, window, cx);
        cx.notify();
    }

    fn query(&mut self, cx: &mut Context<Self>) {
        self.revision = self.revision.wrapping_add(1);
        self.rows.clear();
        self.selected = 0;
        self.navigator_moved = false;
        self.pagination = Pagination::End;
        self.status.clear();
        self.menu = None;
        self.scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
        self.pending = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(QUERY_DELAY).await;
            let _ = this.update(cx, |view, cx| view.event("query", None, cx));
        }));
        cx.notify();
    }

    fn event(&self, kind: &str, row: Option<u32>, cx: &App) {
        let query = self.input.read(cx).committed_text();
        if query.len() > 4096 {
            return;
        }
        dispatch(
            &self.plugin,
            iris_plugin_api::POPUP_EVENT,
            &json!({
                "kind": kind, "view_id": self.id, "revision": self.revision, "row": row,
                "query": query,
            }),
            cx,
        );
    }

    fn replace(&mut self, update: Update, cx: &mut Context<Self>) -> Result<(), &'static str> {
        if update.revision != self.revision {
            return Err("stale_popup_revision");
        }
        let kept = self
            .rows
            .get(self.selected)
            .filter(|_| self.navigator_moved)
            .map(|row| row.id);
        let mut ids = BTreeSet::new();
        if update.append {
            ids.extend(self.rows.iter().map(|row| row.id));
        }
        if !update.rows.iter().all(|row| ids.insert(row.id)) || ids.len() > MAX_ROWS {
            return Err("invalid_popup_rows");
        }
        if !update.append {
            self.rows.clear();
            self.menu = None;
        }
        self.rows.extend(update.rows.into_iter().map(Arc::new));
        self.selected = kept
            .and_then(|id| self.rows.iter().position(|row| row.id == id))
            .unwrap_or(0);
        self.status = update.status;
        self.pagination = if update.has_more && self.rows.len() < MAX_ROWS {
            Pagination::Ready
        } else {
            Pagination::End
        };
        cx.notify();
        Ok(())
    }

    fn fetch_near_end(&mut self, end: usize, cx: &mut Context<Self>) {
        if self.pagination == Pagination::Ready && end.saturating_add(4) >= self.rows.len() {
            self.pagination = Pagination::Requested;
            self.event("more", None, cx);
        }
    }

    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        self.selected = index;
        self.navigator_moved = true;
        self.fetch_near_end(index.saturating_add(1), cx);
        self.menu = None;
        self.scroll
            .scroll_to_item(index, gpui::ScrollStrategy::Nearest);
        cx.notify();
    }

    fn close(&mut self, window: &mut Window) {
        if !self.closing {
            self.closing = true;
            self.input_mode.take();
            window.remove_window();
        }
    }

    fn choose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.confirm.is_open()
            && let Some(row) = self.rows.get(self.selected).cloned()
        {
            self.activate_row(row, window, cx);
        }
    }

    fn target_allowed(&self, target: &Target, cx: &App) -> bool {
        !self.options.selection_only
            && allowed(&self.plugin, cx)
            && match target {
                Target::System(action) => {
                    desktop::action_allowed(action)
                        && permissions::allowed(&self.plugin, Permission::DesktopActions, cx)
                }
                Target::File(_) => permissions::allowed(&self.plugin, Permission::OpenTarget, cx),
                Target::App(id) => {
                    desktop::application(id, cx).is_some()
                        && permissions::allowed(&self.plugin, Permission::ApplicationCatalog, cx)
                        && permissions::allowed(&self.plugin, Permission::OpenTarget, cx)
                }
                Target::Callback => true,
            }
    }

    fn activate_row(&mut self, row: Arc<Row>, window: &mut Window, cx: &mut Context<Self>) {
        if self.options.selection_only && allowed(&self.plugin, cx) {
            self.event("activate", Some(row.id), cx);
            return;
        }
        if !self.target_allowed(&row.target, cx) {
            return;
        }
        match &row.target {
            Target::System(action) if desktop::power_label(action).is_some() => {
                self.confirm_action(row, window, cx);
            }
            Target::Callback => self.event("activate", Some(row.id), cx),
            _ => self.execute_target(&row, window, cx),
        }
    }

    fn execute_target(&mut self, row: &Row, window: &mut Window, cx: &mut Context<Self>) {
        if !self.target_allowed(&row.target, cx) {
            return;
        }
        let prefer_arke = SettingsStore::global(cx)
            .read(cx)
            .settings
            .open_folders_in_iris;
        let direct = match &row.target {
            Target::File(path) if row.is_folder() => {
                Some(iris_core::takeover::Target::Folder(path.clone()))
            }
            Target::System(key) if key == "recycle" => {
                Some(iris_core::takeover::Target::RecycleBin)
            }
            _ => None,
        };
        self.event("activate", Some(row.id), cx);
        self.close(window);
        if prefer_arke && let (Some(destination), Some(services)) = (direct, services(cx)) {
            cx.defer(move |cx| {
                crate::open_target(cx, &services, destination, &[], None);
            });
        } else {
            let target = row.target.clone();
            let shell = Arc::clone(&self.shell);
            desktop_job(move || platform_desktop::execute(target, shell.as_ref()));
        }
    }

    fn reveal(&mut self, row: &Row, window: &mut Window, cx: &mut Context<Self>) {
        if !self.target_allowed(&row.target, cx) {
            return;
        }
        let path = match &row.target {
            Target::App(id) => desktop::application(id, cx).and_then(|app| app.path.clone()),
            Target::File(path) => Some(path.clone()),
            _ => None,
        };
        let Some(path) = path else {
            return;
        };
        self.close(window);
        if SettingsStore::global(cx)
            .read(cx)
            .settings
            .open_folders_in_iris
            && let Some(services) = services(cx)
            && let (Some(folder), Some(name)) = (path.parent(), path.file_name())
        {
            let target = iris_core::takeover::Target::Folder(folder.to_owned());
            let selection = vec![name.to_string_lossy().into_owned()];
            cx.defer(move |cx| {
                crate::open_target(cx, &services, target, &selection, None);
            });
        } else {
            let shell = Arc::clone(&self.shell);
            desktop_job(move || {
                shell
                    .reveal_in_explorer(&path, true)
                    .map_err(|error| error.to_string())
            });
        }
    }

    fn open_elevated(&mut self, row: &Row, window: &mut Window, cx: &mut Context<Self>) {
        if let Target::App(id) = &row.target
            && self.target_allowed(&row.target, cx)
            && permissions::allowed(&self.plugin, Permission::DesktopActions, cx)
        {
            let id = id.clone();
            self.close(window);
            desktop_job(move || platform_desktop::run_as_admin(&id));
        }
    }
}

fn desktop_job(action: impl FnOnce() -> Result<(), String> + Send + 'static) {
    crate::explorer::spawn_thread("plugin-target", move || {
        if let Err(error) = action() {
            log::warn!("Open plugin target: {error}");
            platform::show_error(&format!("{}\n{error}", t!("plugins.desktop.failed")));
        }
    });
}
