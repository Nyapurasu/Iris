//! A host-owned popup for choosing a file or folder from Iris's index.

use crate::plugins::delivery::RequestId;
use std::collections::HashSet;
use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    App, Bounds, Context, Entity, Focusable as _, KeyBinding, Render, ScrollStrategy, SharedString,
    Subscription, Task, UniformListScrollHandle, Window, WindowBounds, WindowHandle, WindowId,
    WindowKind, WindowOptions, actions, div, prelude::*, size, svg, uniform_list,
};
use iris_core::{index::IndexHit, path::key as path_key, takeover::Target};
use iris_plugin_api::request::picker::Open;
use rust_i18n::t;
use serde_json::json;

use crate::a11y::A11yExt as _;
use crate::assets::Icon;
use crate::global_search::{Found, GlobalSearch};
use crate::search_history::SearchHistory;
use crate::settings::{GlobalSettings, SettingsStore};
use crate::text_input::{InputEvent, TextInput};
use crate::theme::{self, UiFont as _};
use crate::workspace::settings_panel::text_button;

use super::{
    Host,
    manifest::{SettingKind, setting_path_key},
    permissions::{self, Permission},
    services::{self, respond, respond_error},
    ui,
};

const CONTEXT: &str = "PluginIndexPicker";
const MAX_RESULTS: usize = 40;
const MAX_QUERY_BYTES: usize = 4096;
const DEBOUNCE: Duration = Duration::from_millis(120);

actions!(plugin_index_picker, [Previous, Next, Reveal]);

pub(super) fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("up", Previous, Some(CONTEXT)),
        KeyBinding::new("down", Next, Some(CONTEXT)),
        KeyBinding::new("shift-enter", Reveal, Some(CONTEXT)),
    ]);
}

struct Options {
    limit: usize,
    similar: bool,
    files: HashSet<String>,
    folders: HashSet<String>,
}

impl Options {
    fn new(plugin: &str, request: Open, cx: &App) -> Option<Self> {
        (1..=MAX_RESULTS).contains(&request.limit).then_some(())?;
        Some(Self {
            limit: request.limit,
            similar: request.similar,
            files: exclusions(plugin, request.excluded_files_setting.as_deref(), cx)?,
            folders: exclusions(plugin, request.excluded_folders_setting.as_deref(), cx)?,
        })
    }

    fn candidate_limit(&self) -> usize {
        if self.files.is_empty() && self.folders.is_empty() {
            self.limit
        } else {
            // Leave room for exclusions while bounding each index query.
            self.limit * 8
        }
    }

    fn rows(&self, found: Found) -> Vec<IndexHit> {
        let mut seen = HashSet::new();
        found
            .exact
            .into_iter()
            .chain(found.similar.into_iter().flatten())
            .filter(|hit| {
                let key = path_key(&hit.path);
                hit.path.is_absolute()
                    && !self.files.contains(&key)
                    && (self.folders.is_empty()
                        || !hit
                            .path
                            .ancestors()
                            .any(|part| self.folders.contains(&path_key(part))))
                    && seen.insert(key)
            })
            .take(self.limit)
            .collect()
    }
}

fn exclusions(plugin: &str, key: Option<&str>, cx: &App) -> Option<HashSet<String>> {
    let Some(key) = key else {
        return Some(HashSet::new());
    };
    let host = cx.global::<Host>();
    let installed = host
        .scan
        .as_ref()?
        .plugins
        .iter()
        .find(|candidate| candidate.manifest.id == plugin)?;
    let setting = installed
        .manifest
        .settings
        .iter()
        .find(|setting| setting.id == key)?;
    let SettingKind::PathList { default, .. } = &setting.kind else {
        return None;
    };
    let values = &cx
        .global::<GlobalSettings>()
        .0
        .read(cx)
        .settings
        .plugins
        .entries;
    if let Some(paths) = values
        .get(plugin)
        .and_then(|entry| entry.settings.get(key))
        .filter(|value| setting.kind.accepts(value))
        .and_then(serde_json::Value::as_array)
    {
        paths
            .iter()
            .map(|path| setting_path_key(path.as_str()?))
            .collect()
    } else {
        default.iter().map(|path| setting_path_key(path)).collect()
    }
}

pub(super) struct Active {
    _activity: Option<super::delivery::Lease>,
    plugin: String,
    window: WindowHandle<Picker>,
}

pub(super) fn open(plugin: &str, id: RequestId, request: Open, cx: &mut App) {
    let result = show(plugin, request, cx);
    match result {
        Ok(opened) => respond(plugin, id, json!({ "opened": opened }), cx),
        Err(error) => respond_error(plugin, id, error, cx),
    }
}

fn show(plugin: &str, request: Open, cx: &mut App) -> Result<bool, &'static str> {
    let invocation = request.invocation;
    let options = Options::new(plugin, request, cx).ok_or("invalid_index_picker")?;
    let owner = ui::claim_invocation(plugin, invocation, cx)?;
    if let Some(active) = cx.global_mut::<Host>().index_picker.take()
        && active
            .window
            .update(cx, |_, window, _| window.remove_window())
            .is_ok()
        && active.plugin == plugin
    {
        return Ok(false);
    }

    let title = cx
        .global::<Host>()
        .scan
        .as_ref()
        .and_then(|scan| {
            scan.plugins
                .iter()
                .find(|candidate| candidate.manifest.id == plugin)
        })
        .map_or_else(
            || plugin.to_owned(),
            |candidate| candidate.manifest.name.current().to_owned(),
        );
    let display = owner.and_then(|window| {
        window
            .update(cx, |_, window, cx| {
                window.display(cx).map(|display| display.id())
            })
            .ok()
            .flatten()
    });
    theme::set_scale(SettingsStore::global(cx).read(cx).settings.ui_scale);
    let bounds = Bounds::centered(
        display,
        size(theme::scaled_px(640.), theme::scaled_px(440.)),
        cx,
    );
    let window = cx
        .open_window(
            WindowOptions {
                display_id: display,
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: None,
                kind: WindowKind::PopUp,
                is_resizable: false,
                is_minimizable: false,
                ..Default::default()
            },
            |window, cx| {
                crate::workspace::apply_theme(window, cx);
                cx.new(|cx| Picker::new(plugin.to_owned(), title.into(), options, window, cx))
            },
        )
        .map_err(|error| {
            log::warn!("Plugin index picker {plugin}: {error}");
            "window_unavailable"
        })?;
    let activity = super::hold(plugin, cx);
    cx.global_mut::<Host>().index_picker = Some(Active {
        _activity: activity,
        plugin: plugin.to_owned(),
        window,
    });
    crate::resident::leave();
    let _ = window.update(cx, |_, window, _| {
        window.activate_window();
        crate::app_windows::bring_to_front(window, None);
    });
    Ok(true)
}

pub(super) fn settings_changed(cx: &mut App) {
    if cx
        .global::<Host>()
        .index_picker
        .as_ref()
        .is_some_and(|active| !permissions::allowed(&active.plugin, Permission::IndexPicker, cx))
        && let Some(active) = cx.global_mut::<Host>().index_picker.take()
    {
        let _ = active
            .window
            .update(cx, |_, window, _| window.remove_window());
    }
}

pub(super) fn window_closed(id: WindowId, cx: &mut App) {
    let slot = &mut cx.global_mut::<Host>().index_picker;
    if slot
        .as_ref()
        .is_some_and(|active| active.window.window_id() == id)
    {
        *slot = None;
    }
}

struct Picker {
    plugin: String,
    title: SharedString,
    options: Arc<Options>,
    input: Entity<TextInput>,
    index_status: &'static str,
    rows: Vec<IndexHit>,
    selected: usize,
    scroll: UniformListScrollHandle,
    search: Option<Task<()>>,
    opening: Option<Task<()>>,
    error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl Picker {
    fn new(
        plugin: String,
        title: SharedString,
        options: Options,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| TextInput::new(t!("plugins.index_picker_prompt").into_owned(), cx));
        window.focus(&input.read(cx).focus_handle(cx), cx);
        let store = SettingsStore::global(cx);
        let mut subscriptions = vec![
            cx.subscribe_in(
                &input,
                window,
                |this: &mut Self, _, event, window, cx| match event {
                    InputEvent::Changed => this.query(cx),
                    InputEvent::Confirm => this.choose(this.selected, false, window, cx),
                    InputEvent::Cancel => window.remove_window(),
                },
            ),
            cx.observe_window_activation(window, |_, window, _| {
                if !window.is_window_active() {
                    window.remove_window();
                }
            }),
            cx.observe_window_appearance(window, |_, window, cx| {
                crate::workspace::apply_theme(window, cx);
                cx.notify();
            }),
            cx.observe_in(&store, window, |_, _, window, cx| {
                crate::workspace::apply_theme(window, cx);
                cx.notify();
            }),
        ];
        if let Some(index) = GlobalSearch::global(cx) {
            subscriptions.push(cx.observe(&index, |this, _, cx| {
                if this.index_status != services::index_status(cx) {
                    this.query(cx);
                }
            }));
        }
        Self {
            plugin,
            title,
            options: Arc::new(options),
            input,
            index_status: services::index_status(cx),
            rows: Vec::new(),
            selected: 0,
            scroll: UniformListScrollHandle::new(),
            search: None,
            opening: None,
            error: None,
            _subscriptions: subscriptions,
        }
    }

    fn query(&mut self, cx: &mut Context<Self>) {
        self.search.take();
        self.rows.clear();
        self.selected = 0;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.error = None;
        let text = self.input.read(cx).committed_text();
        let query = text.trim();
        if !query.is_empty() {
            GlobalSearch::ensure_query_index(cx);
        }
        self.index_status = services::index_status(cx);
        if self.index_status == "ready" && !query.is_empty() && query.len() <= MAX_QUERY_BYTES {
            let query = query.to_owned();
            let options = Arc::clone(&self.options);
            self.search = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(DEBOUNCE).await;
                let task = cx.update(|cx| {
                    GlobalSearch::global(cx).and_then(|index| {
                        index
                            .read(cx)
                            .search(query, options.candidate_limit(), options.similar, cx)
                    })
                });
                let mut rows = Vec::new();
                if let Some(task) = task {
                    let found = task.await;
                    rows = cx
                        .background_executor()
                        .spawn(async move { options.rows(found) })
                        .await;
                }
                let _ = this.update(cx, |this, cx| {
                    this.rows = rows;
                    this.search.take();
                    cx.notify();
                });
            }));
        }
        cx.notify();
    }

    fn select(&mut self, step: isize, cx: &mut Context<Self>) {
        let selected = self
            .selected
            .saturating_add_signed(step)
            .min(self.rows.len().saturating_sub(1));
        if selected != self.selected {
            self.selected = selected;
            self.scroll
                .scroll_to_item(selected, ScrollStrategy::Nearest);
            cx.notify();
        }
    }

    fn choose(&mut self, row: usize, reveal: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.opening.is_some()
            || !permissions::allowed(&self.plugin, Permission::IndexPicker, cx)
        {
            return;
        }
        let Some(hit) = self.rows.get(row) else {
            return;
        };
        let Some(services) = cx.global::<Host>().services.clone() else {
            return;
        };
        let path = hit.path.clone();
        let directory = hit.is_dir;
        let prefer_arke = SettingsStore::global(cx)
            .read(cx)
            .settings
            .open_folders_in_iris;
        if prefer_arke && (reveal || directory) {
            let (folder, select) = if reveal {
                match (path.parent(), path.file_name()) {
                    (Some(parent), Some(name)) => {
                        (parent.to_owned(), vec![name.to_string_lossy().into_owned()])
                    }
                    _ => (path.clone(), Vec::new()),
                }
            } else {
                (path.clone(), Vec::new())
            };
            SearchHistory::record(&path, directory, cx);
            window.remove_window();
            cx.defer(move |cx| {
                crate::open_target(cx, &services, Target::Folder(folder), &select, None);
            });
            return;
        }
        self.error = None;
        self.opening = Some(cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let result = if reveal && path.parent().is_some() {
                        services.shell.reveal_in_explorer(&path, true)
                    } else {
                        services.shell.open(&path, None)
                    };
                    (path, result)
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.opening.take();
                match result {
                    (path, Ok(())) => {
                        SearchHistory::record(&path, directory, cx);
                        window.remove_window();
                    }
                    (path, Err(error)) => {
                        log::warn!("Plugin picker open {}: {error}", path.display());
                        this.error = Some(
                            t!(
                                "error.open_failed",
                                name = path.display(),
                                error = error.to_string()
                            )
                            .into_owned(),
                        );
                        cx.notify();
                    }
                }
            });
        }));
    }

    fn status(&self, cx: &App) -> SharedString {
        let label = match self.index_status {
            "disabled" => t!("plugins.index_picker_disabled"),
            "building" => t!("search.index_building"),
            _ if self.search.is_some() => t!("list.searching"),
            _ if self.input.read(cx).committed_text().trim().is_empty() => {
                return SharedString::default();
            }
            _ => t!("list.no_match"),
        };
        label.into_owned().into()
    }

    fn result_row(&self, ix: usize, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let row = self.rows.get(ix)?;
        let name = row
            .path
            .file_name()
            .unwrap_or(row.path.as_os_str())
            .to_string_lossy()
            .into_owned();
        let location = row
            .path
            .parent()
            .map_or_default(|path| path.to_string_lossy().into_owned());
        let icon = if row.is_dir {
            Icon::Folder
        } else {
            Icon::FileExt
        };
        Some(
            div()
                .id(("plugin-picker-row", ix))
                .role(gpui::Role::ListBoxOption)
                .aria_label(name.clone())
                .aria_selected(ix == self.selected)
                .h(theme::scaled_px(46.))
                .px(theme::s_12())
                .flex()
                .items_center()
                .gap(theme::s_12())
                .rounded(theme::r_row())
                .cursor_pointer()
                .relative()
                .child(crate::motion::selection_mark(
                    ix == self.selected,
                    div().bg(theme::selection()),
                ))
                .hover(|d| d.bg(theme::list_selection(false)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.choose(ix, false, window, cx);
                }))
                .child(svg().path(icon.path()).size(theme::icon()).flex_none())
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .child(div().truncate().child(name))
                        .child(
                            div()
                                .truncate()
                                .text_color(theme::text_muted())
                                .text_size(theme::fs_12())
                                .child(location),
                        ),
                ),
        )
    }

    fn results(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let list = uniform_list(
            "plugin-picker-results",
            self.rows.len(),
            cx.processor(|this, range: Range<usize>, _, cx| {
                range
                    .filter_map(|ix| this.result_row(ix, cx))
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll);
        let search_settings = self.index_status == "disabled"
            && permissions::allowed(&self.plugin, Permission::OpenSearchSettings, cx);
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .px(theme::s_8())
            .py(theme::s_4())
            .when(self.rows.is_empty(), |d| {
                d.child(
                    div()
                        .px(theme::s_8())
                        .py(theme::s_12())
                        .text_color(theme::text_muted())
                        .child(self.status(cx)),
                )
            })
            .when(search_settings, |d| {
                let plugin = self.plugin.clone();
                d.child(text_button(
                    "picker-search-settings",
                    t!("plugins.permission_open_settings"),
                    move |_, window, cx| {
                        if permissions::allowed(&plugin, Permission::OpenSearchSettings, cx) {
                            window.remove_window();
                            cx.defer(|cx| {
                                services::open_search_settings(cx);
                            });
                        }
                    },
                ))
            })
            .when(!self.rows.is_empty(), |d| {
                d.child(
                    div()
                        .id("plugin-picker-list")
                        .a11y(gpui::Role::ListBox, t!("a11y.results"))
                        .flex()
                        .flex_1()
                        .min_h_0()
                        .child(list.flex_1().min_h_0()),
                )
            })
    }
}

impl Render for Picker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("plugin-index-picker")
            .a11y(gpui::Role::Dialog, self.title.clone())
            .key_context(CONTEXT)
            .on_action(cx.listener(|this, _: &Previous, _, cx| this.select(-1, cx)))
            .on_action(cx.listener(|this, _: &Next, _, cx| this.select(1, cx)))
            .on_action(cx.listener(|this, _: &Reveal, window, cx| {
                this.choose(this.selected, true, window, cx);
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(if theme::mica() {
                theme::frame()
            } else {
                theme::overlay()
            })
            .ui_font()
            .text_size(theme::fs_14())
            .text_color(theme::text())
            .child(
                div()
                    .px(theme::s_16())
                    .pt(theme::s_8())
                    .text_color(theme::text_muted())
                    .text_size(theme::fs_12())
                    .truncate()
                    .child(self.title.clone()),
            )
            .child(
                div()
                    .h(theme::scaled_px(48.))
                    .px(theme::s_16())
                    .flex()
                    .items_center()
                    .gap(theme::s_12())
                    .border_b_1()
                    .border_color(theme::line())
                    .child(
                        svg()
                            .path(Icon::Search.path())
                            .size(theme::icon())
                            .flex_none(),
                    )
                    .child(div().flex_1().min_w_0().child(self.input.clone())),
            )
            .child(self.results(cx))
            .when_some(self.error.clone(), |d, error| {
                d.child(div().px(theme::s_16()).child(error))
            })
            .child(
                div()
                    .h(theme::scaled_px(32.))
                    .px(theme::s_16())
                    .flex()
                    .items_center()
                    .gap(theme::s_16())
                    .text_color(theme::text_muted())
                    .text_size(theme::fs_12())
                    .border_t_1()
                    .border_color(theme::line())
                    .child(format!("Enter  {}", t!("palette.hint_open")))
                    .child(format!("Shift+Enter  {}", t!("menu.open_file_location")))
                    .child(format!("Esc  {}", t!("palette.hint_close"))),
            )
            .map(|d| crate::motion::appear_in_place(d, "index-picker-enter"))
    }
}

#[cfg(all(test, windows))]
mod tests {
    use std::path::{Path, PathBuf};
    use std::time::Instant;

    use gpui::TestAppContext;
    use iris_core::{Entry, EntryKind, fake::FakeFs};

    use super::*;
    use crate::explorer::Services;
    use crate::global_search::Roots;
    use crate::plugins::{
        Lifecycle, PluginPreferences, loading, manifest, package, permissions::Approval, run_tray,
    };
    use crate::tests::FakeShell;

    fn wait_for<T>(
        cx: &TestAppContext,
        description: &str,
        mut check: impl FnMut(&mut App) -> Option<T>,
    ) -> T {
        let stop = Instant::now() + Duration::from_secs(8);
        loop {
            cx.run_until_parked();
            if let Some(value) = cx.update(&mut check) {
                return value;
            }
            assert!(Instant::now() < stop, "timed out waiting for {description}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn fixture_services(root: &Path) -> (Arc<FakeShell>, Services) {
        let fs = FakeFs::new();
        fs.insert_dir(
            root,
            vec![
                Entry::new("visible-launcher-fixture.txt", EntryKind::File, 1, None, 0),
                Entry::new("excluded-launcher-fixture.txt", EntryKind::File, 1, None, 0),
            ],
        );
        let shell = Arc::new(FakeShell::default());
        let services = Services {
            fs,
            shell: Arc::<FakeShell>::clone(&shell),
            remotes: crate::remote_shell::test_remotes(),
        };
        (shell, services)
    }

    #[gpui::test]
    #[ignore = "requires ARKE_LAUNCHER_PACKAGE and a non-elevated Windows desktop"]
    fn installed_launcher_plugin_opens_index_picker_from_tray(cx: &mut TestAppContext) {
        let source = std::env::var_os("ARKE_LAUNCHER_PACKAGE").unwrap();
        let install = tempfile::tempdir().unwrap();
        let id = package::install(install.path(), Path::new(&source)).unwrap();
        let scan = manifest::discover(install.path()).unwrap();
        let package = scan.plugins[0].package.clone();
        let permissions = scan.plugins[0].manifest.permissions.clone();
        let root = PathBuf::from(r"C:\");
        let file = root.join("visible-launcher-fixture.txt");
        let excluded = root.join("excluded-launcher-fixture.txt");
        let (shell, services) = fixture_services(&root);
        cx.executor().allow_parking();
        cx.update(|cx| {
            let store = SettingsStore::init(None, cx);
            store.update(cx, |store, cx| {
                store.update(
                    |settings| {
                        settings.global_search = true;
                        settings.plugins.enabled = true;
                        settings.plugins.entries.insert(
                            id.clone(),
                            PluginPreferences {
                                enabled: true,
                                approval: Some(Approval {
                                    package,
                                    permissions,
                                    reviewed: true,
                                }),
                                settings: [("excluded_files".into(), json!([excluded]))].into(),
                                ..PluginPreferences::default()
                            },
                        );
                    },
                    cx,
                );
            });
            GlobalSearch::init(
                Arc::clone(&services.fs),
                Arc::clone(&services.shell),
                Roots::Fixed(vec![root]),
                None,
                cx,
            );
            crate::text_input::bind_keys(cx);
            bind_keys(cx);
            cx.set_global(Host {
                resident: true,
                lifecycle: Lifecycle::Running,
                services: Some(services),
                scan: Some(scan),
                startup_ids: [id.clone()].into(),
                ..Host::default()
            });
            cx.on_window_closed(|cx, id| window_closed(id, cx)).detach();
            loading::start(cx);
        });
        wait_for(cx, "the index and tray command", |cx| {
            let host = cx.global::<Host>();
            assert!(host.failures.is_empty(), "{:?}", host.failures);
            (services::index_status(cx) == "ready" && !host.tray.is_empty()).then_some(())
        });
        cx.update(|cx| {
            assert!(cx.windows().is_empty());
            assert!(!crate::plugins::is_running(&id, cx.global::<Host>()));
            run_tray(0, cx);
        });
        for (i, key) in ["enter", "shift-enter"].into_iter().enumerate() {
            let window = wait_for(cx, "the tray command to open the picker", |cx| {
                let host = cx.global::<Host>();
                assert!(host.failures.is_empty(), "{:?}", host.failures);
                host.index_picker.as_ref().map(|active| active.window)
            });
            cx.simulate_input(window.into(), "launcher-fixture");
            cx.run_until_parked();
            cx.executor().advance_clock(DEBOUNCE);
            wait_for(cx, "indexed results after typing", |cx| {
                window
                    .update(cx, |picker, _, _| {
                        picker.rows.first().map(|row| {
                            assert_eq!(row.path, file);
                            assert_eq!(picker.rows.len(), 1);
                        })
                    })
                    .unwrap()
            });
            cx.simulate_keystrokes(window.into(), key);
            wait_for(cx, key, |cx| {
                cx.global::<Host>().index_picker.is_none().then_some(())
            });
            if i == 0 {
                assert_eq!(shell.opened.lock().as_slice(), std::slice::from_ref(&file));
                cx.update(|cx| run_tray(0, cx));
            }
        }
        assert_eq!(*shell.revealed.lock(), [(file, true)]);
    }
}
