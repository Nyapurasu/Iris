//! Optional native plugin host. GPUI and Iris internals stay on the host side of the ABI.

pub(crate) mod context_menu;
mod delivery;
mod desktop;
pub(crate) mod file_operations;
mod hotkeys;
mod index_picker;
pub(crate) mod limits;
mod loading;
mod mailbox;
mod manifest;
mod media_requests;
mod native;
pub(crate) mod notifications;
mod package;
mod permissions;
mod popup;
mod previews;
mod services;
#[cfg(test)]
mod test_native;
pub(crate) mod ui;
pub(crate) mod views;
mod wasm;
pub(crate) mod workspace_state;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::rc::Rc;

use gpui::{App, Entity, Global, Task};
use iris_plugin_api as api;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::explorer::Services;
use crate::settings::{GlobalSettings, SettingsStore};
use manifest::{Installed, Runtime, Scan};
use native::Native;
use permissions::{Approval, Permission};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Preferences {
    pub(crate) enabled: bool,
    pub(crate) hide_tray_commands: bool,
    pub(crate) entries: BTreeMap<String, PluginPreferences>,
}

impl Preferences {
    pub(crate) fn is_default(&self) -> bool {
        !self.enabled && !self.hide_tray_commands && self.entries.is_empty()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct PluginPreferences {
    pub(crate) enabled: bool,
    pub(crate) settings: BTreeMap<String, Value>,
    pub(crate) keep_running: bool,
    approval: Option<Approval>,
}

impl PluginPreferences {
    fn keeps_running(&self, package: &str) -> bool {
        self.enabled
            && self.keep_running
            && self
                .approval
                .as_ref()
                .is_some_and(|approval| approval.reviewed && approval.package == package)
    }
}

fn keep_running(plugin: &Installed, cx: &App) -> bool {
    cx.global::<GlobalSettings>()
        .0
        .read(cx)
        .settings
        .plugins
        .entries
        .get(&plugin.manifest.id)
        .is_some_and(|entry| entry.keeps_running(&plugin.package))
}

struct Loaded {
    kind: Runtime,
    shortcut: Option<manifest::GlobalShortcut>,
    package: String,
    requested: BTreeSet<Permission>,
    commands: BTreeSet<String>,
    implementation: Implementation,
}

enum Implementation {
    Native(Box<Native>),
    Wasm(Box<wasm::Guest>),
    #[cfg(test)]
    TestNative(test_native::TestNative),
}

impl Loaded {
    fn event(&self, event: u32, value: &Value) -> i32 {
        self.event_bytes(event, value.to_string().as_bytes())
    }

    fn reply(
        &self,
        id: delivery::RequestId,
        event: u32,
        bytes: &[u8],
        follow_up: delivery::FollowUp,
    ) -> i32 {
        match &self.implementation {
            Implementation::Native(native) => native.reply(id, event, bytes),
            Implementation::Wasm(wasm) => wasm.reply(id, event, bytes, follow_up),
            #[cfg(test)]
            Implementation::TestNative(native) => native.event_bytes(event, bytes),
        }
    }

    fn event_bytes(&self, event: u32, bytes: &[u8]) -> i32 {
        match &self.implementation {
            Implementation::Native(native) => native.send(event, bytes),
            Implementation::Wasm(wasm) => wasm.send(event, bytes),
            #[cfg(test)]
            Implementation::TestNative(native) => native.event_bytes(event, bytes),
        }
    }
}

#[derive(Default)]
struct Host {
    scan: Option<Scan>,
    busy: bool,
    error: Option<String>,
    failures: BTreeMap<String, String>,
    loaded: BTreeMap<String, Rc<Loaded>>,
    tray: Vec<TrayEntry>,
    file_commands: Vec<context_menu::Command>,
    toolbar_available: bool,
    loading: Option<Task<()>>,
    worker: Option<Task<()>>,
    searches: BTreeMap<String, services::Search>,
    media_jobs: media_requests::Jobs,
    previews: previews::Previews,
    workspace: workspace_state::Subscriptions,
    file_operations: file_operations::Invocations,
    transforms: file_operations::transform::Sessions,
    ui: ui::Dialogs,
    index_picker: Option<index_picker::Active>,
    desktop: desktop::Catalog,
    recovery: settings_page::Recovery,
    popups: popup::State,
    hotkeys: hotkeys::State,
    notices: notifications::Notices,
    services: Option<Services>,
    startup_ids: BTreeSet<String>,
    lifecycle: Lifecycle,
    resident: bool,
}

impl Global for Host {}

#[derive(Default, PartialEq, Eq)]
enum Lifecycle {
    #[default]
    WaitingForSettings,
    Running,
    ShuttingDown,
}

struct TrayEntry {
    plugin: String,
    command: String,
    label: String,
}

fn root() -> Option<PathBuf> {
    crate::paths::local_dir().map(|base| base.join("plugins"))
}

pub(crate) fn install(
    store: &Entity<SettingsStore>,
    services: &Services,
    resident: bool,
    cx: &mut App,
) {
    cx.set_global(Host {
        resident,
        file_operations: file_operations::Invocations::new(
            resident && crate::platform::plugins::current_process_elevation() == Some(false),
        ),
        services: resident.then(|| services.clone()),
        ..Host::default()
    });
    if !resident {
        return;
    }
    index_picker::bind_keys(cx);
    popup::bind_keys(cx);
    cx.observe(store, move |store, cx| {
        start_when_loaded(&store, cx);
        if !cx.global::<Host>().tray.is_empty() {
            publish_tray(cx);
        }
        sync_runtimes(cx);
        permissions::refresh_workers(cx);
        context_menu::refresh_toolbar(cx);
        previews::revoke_unapproved(cx);
        media_requests::settings_changed(cx);
        workspace_state::settings_changed(cx);
        file_operations::settings_changed(cx);
        file_operations::transform::settings_changed(cx);
        ui::settings_changed(cx);
        index_picker::settings_changed(cx);
        popup::settings_changed(cx);
        hotkeys::sync(cx);
        notifications::settings_changed(cx);
        views::settings_changed(cx);
    })
    .detach();
    start_when_loaded(store, cx);
    cx.on_window_closed(|cx, window| {
        cx.global_mut::<Host>().previews.closed(window);
        workspace_state::changed(cx);
        cx.global_mut::<Host>().file_operations.close(window);
        cx.global_mut::<Host>().transforms.close_window(window);
        ui::window_closed(window, cx);
        popup::window_closed(window, cx);
        index_picker::window_closed(window, cx);
        notifications::window_closed(window, cx);
    })
    .detach();
    cx.on_app_quit(|cx| {
        let host = cx.global_mut::<Host>();
        host.lifecycle = Lifecycle::ShuttingDown;
        host.searches.clear();
        host.media_jobs.clear();
        host.loading.take();
        host.worker.take();
        host.workspace = workspace_state::Subscriptions::default();
        host.file_operations = file_operations::Invocations::default();
        host.transforms.clear();
        host.ui = ui::Dialogs::default();
        host.index_picker = None;
        hotkeys::shutdown(&mut host.hotkeys);
        host.notices = notifications::Notices::default();
        let previews = std::mem::take(&mut host.previews);
        let loaded = std::mem::take(&mut host.loaded);
        previews.close_all(cx);
        drop(loaded);
        async {}
    })
    .detach();
}

fn start_when_loaded(store: &Entity<SettingsStore>, cx: &mut App) {
    let store = store.read(cx);
    if !store.loaded || cx.global::<Host>().lifecycle != Lifecycle::WaitingForSettings {
        return;
    }
    let preferences = &store.settings.plugins;
    let startup_ids = if preferences.enabled {
        preferences
            .entries
            .iter()
            .filter(|(_, entry)| entry.enabled)
            .map(|(id, _)| id.clone())
            .collect()
    } else {
        BTreeSet::new()
    };
    let host = cx.global_mut::<Host>();
    host.lifecycle = Lifecycle::Running;
    host.startup_ids = startup_ids;
    if !host.startup_ids.is_empty() {
        scan(true, cx);
    }
}

fn scan(load: bool, cx: &mut App) {
    run_disk_job(cx, DiskJob::Scan { load }, |_| Ok(None));
}

fn clear_approval(id: &str, cx: &mut App) {
    SettingsStore::global(cx).update(cx, |store, cx| {
        store.update(
            |settings| {
                if let Some(entry) = settings.plugins.entries.get_mut(id) {
                    entry.enabled = false;
                    entry.approval = None;
                    entry.keep_running = false;
                }
            },
            cx,
        );
    });
}

fn recovered_package(id: &str, cx: &mut App) {
    clear_approval(id, cx);
    let host = cx.global_mut::<Host>();
    host.scan = None;
    if !host.busy {
        scan(false, cx);
    }
}

enum DiskJob {
    Scan { load: bool },
    Change,
    Install(gpui::AnyWindowHandle),
}

fn run_disk_job(
    cx: &mut App,
    purpose: DiskJob,
    job: impl FnOnce(&std::path::Path) -> Result<Option<String>, String> + Send + 'static,
) {
    let Some(host) = cx.try_global::<Host>() else {
        return;
    };
    if host.busy || host.lifecycle == Lifecycle::ShuttingDown {
        return;
    }
    let host = cx.global_mut::<Host>();
    host.busy = true;
    host.error = None;
    let root = root();
    cx.refresh_windows();
    cx.spawn(async move |cx| {
        let result = cx
            .background_executor()
            .spawn(async move {
                let root = root.ok_or_else(|| "LOCALAPPDATA is unavailable".to_owned())?;
                let changed = job(&root)?;
                Ok::<_, String>((changed, manifest::discover(&root)))
            })
            .await;
        cx.update(|cx| {
            if cx.global::<Host>().lifecycle == Lifecycle::ShuttingDown {
                return;
            }
            let (changed, result) = match result {
                Ok((changed, scan)) => (changed, scan.map_err(|error| error.to_string())),
                Err(error) => (None, Err(error)),
            };
            if let Some(id) = &changed {
                clear_approval(id, cx);
                cx.global_mut::<Host>().failures.remove(id);
            }
            let host = cx.global_mut::<Host>();
            host.busy = false;
            match result {
                Ok(scan) => host.scan = Some(scan),
                Err(error) => host.error = Some(error),
            }
            settings_page::close_missing(cx);
            match purpose {
                DiskJob::Scan { load: true } => loading::start(cx),
                DiskJob::Install(owner) => {
                    if let Some(id) = changed {
                        settings_page::after_install(&id, owner, cx);
                    }
                }
                DiskJob::Change | DiskJob::Scan { load: false } => {}
            }
            cx.refresh_windows();
        });
    })
    .detach();
}

fn settings_for(plugin: &Installed, preferences: &Preferences) -> BTreeMap<String, Value> {
    let settings = preferences
        .entries
        .get(&plugin.manifest.id)
        .map(|entry| &entry.settings);
    plugin
        .manifest
        .settings
        .iter()
        .filter_map(|setting| {
            let value = settings
                .and_then(|values| values.get(&setting.id))
                .filter(|value| setting.kind.accepts(value))
                .cloned()
                .or_else(|| setting.kind.default_value())?;
            Some((setting.id.clone(), value))
        })
        .collect()
}

fn publish_tray(cx: &App) {
    let host = cx.global::<Host>();
    let hide = cx
        .global::<GlobalSettings>()
        .0
        .read(cx)
        .settings
        .plugins
        .hide_tray_commands;
    let entries = if hide {
        Vec::new()
    } else {
        host.tray
            .iter()
            .enumerate()
            .filter(|(_, item)| permissions::active(&item.plugin, cx))
            .map(|(index, item)| (index, item.label.clone()))
            .collect()
    };
    crate::platform::tray::set_plugins(entries);
}

pub(crate) fn run_tray(index: usize, cx: &mut App) {
    if let Some((plugin, command)) = cx
        .global::<Host>()
        .tray
        .get(index)
        .map(|item| (item.plugin.clone(), item.command.clone()))
    {
        let owner = crate::app_windows::last_window(cx).map(Into::into);
        run_command(&plugin, &command, owner, cx);
    }
}

fn run_command(id: &str, command: &str, owner: Option<gpui::AnyWindowHandle>, cx: &mut App) {
    send_command(id, json!({ "id": command }), owner, cx);
}

pub(crate) fn send_command(
    id: &str,
    mut payload: Value,
    owner: Option<gpui::AnyWindowHandle>,
    cx: &mut App,
) {
    if let Some(plugin) = cx
        .try_global::<Host>()
        .and_then(|host| host.loaded.get(id))
        .cloned()
    {
        if !permissions::active(id, cx) {
            return;
        }
        let was_running = plugin.running();
        let result = match &plugin.implementation {
            Implementation::Native(native)
                if was_running || native_count(cx) < native::MAX_PROCESSES =>
            {
                native.start(cx)
            }
            Implementation::Wasm(wasm) if was_running || wasm_count(cx) < wasm::MAX_INSTANCES => {
                wasm.start(cx)
            }
            Implementation::Native(_) => Err("too many native plugins are running".into()),
            Implementation::Wasm(_) => Err("too many Wasm plugins are running".into()),
            #[cfg(test)]
            Implementation::TestNative(_) => Ok(()),
        };
        if let Err(error) = result {
            cx.global_mut::<Host>()
                .failures
                .insert(id.to_owned(), error);
            cx.refresh_windows();
            return;
        }
        if !was_running {
            cx.global_mut::<Host>().failures.remove(id);
            cx.refresh_windows();
        }
    }
    if let Some(invocation) = ui::offer(id, owner, cx) {
        payload["ui_invocation"] = json!(invocation);
    }
    if try_dispatch(id, api::COMMAND, &payload, cx) != api::OK {
        cx.global_mut::<Host>().error = Some(format!(
            "{id}: {}",
            rust_i18n::t!("plugins.command_unavailable")
        ));
        cx.refresh_windows();
    }
}

fn native_count(cx: &App) -> usize {
    cx.global::<Host>().loaded.values()
        .filter(|plugin| matches!(&plugin.implementation, Implementation::Native(native) if native.running()))
        .count()
}

fn wasm_count(cx: &App) -> usize {
    cx.global::<Host>()
        .loaded
        .values()
        .filter(
            |plugin| matches!(&plugin.implementation, Implementation::Wasm(wasm) if wasm.running()),
        )
        .count()
}

fn sync_runtimes(cx: &mut App) {
    let plugins: Vec<_> = cx.global::<Host>().loaded.values().cloned().collect();
    for plugin in plugins {
        match &plugin.implementation {
            Implementation::Native(native) => native.sync(cx),
            Implementation::Wasm(wasm) => wasm.sync(cx),
            #[cfg(test)]
            Implementation::TestNative(_) => {}
        }
    }
}

fn is_running(id: &str, host: &Host) -> bool {
    host.loaded.get(id).is_some_and(|plugin| plugin.running())
}

impl Loaded {
    fn running(&self) -> bool {
        match &self.implementation {
            Implementation::Native(native) => native.running(),
            Implementation::Wasm(wasm) => wasm.running(),
            #[cfg(test)]
            Implementation::TestNative(_) => false,
        }
    }
}

fn hold(plugin: &str, cx: &App) -> Option<delivery::Lease> {
    match &cx.global::<Host>().loaded.get(plugin)?.implementation {
        Implementation::Native(native) => native.hold(),
        Implementation::Wasm(wasm) => wasm.hold(),
        #[cfg(test)]
        Implementation::TestNative(_) => None,
    }
}

fn session_finished(
    id: &str,
    plugin: Rc<Loaded>,
    result: Result<(), String>,
    restored: bool,
    cx: &mut App,
) {
    let keep_views = plugin.kind == Runtime::Wasm
        && result.is_ok()
        && !restored
        && permissions::allowed(id, Permission::PluginViews, cx);
    // Let existing permission-based owners dispose of session resources.
    let host = cx.global_mut::<Host>();
    host.loaded.remove(id);
    host.searches.remove(id);
    host.media_jobs.cancel_plugin(id);
    host.transforms.close_plugin(id);
    host.workspace.remove(id);
    host.desktop.remove(id);
    previews::revoke_unapproved(cx);
    file_operations::settings_changed(cx);
    ui::settings_changed(cx);
    popup::settings_changed(cx);
    notifications::settings_changed(cx);
    if !keep_views {
        views::settings_changed(cx);
    }
    if restored {
        recovered_package(id, cx);
        let error = result.err().unwrap_or_default();
        cx.global_mut::<Host>().failures.insert(
            id.to_owned(),
            format!("The previous version was restored. {error}"),
        );
    } else {
        let host = cx.global_mut::<Host>();
        host.loaded.insert(id.to_owned(), plugin);
        if let Err(error) = result {
            log::warn!("Plugin {id}: {error}");
            host.failures.insert(id.to_owned(), error);
        } else {
            host.failures.remove(id);
        }
    }
    sync_runtimes(cx);
    cx.refresh_windows();
}

fn dispatch(id: &str, event: u32, payload: &Value, cx: &App) {
    if try_dispatch(id, event, payload, cx) == api::BUSY {
        log::debug!("Plugin {id} event queue busy for event {event}");
    }
}

fn try_dispatch(id: &str, event: u32, payload: &Value, cx: &App) -> i32 {
    if !permissions::active(id, cx) {
        return api::INVALID;
    }
    cx.global::<Host>()
        .loaded
        .get(id)
        .map_or(api::INVALID, |plugin| plugin.event(event, payload))
}

fn set_option(plugin: &str, key: &str, value: Value, cx: &mut App) {
    let host = cx.global::<Host>();
    let valid = host.scan.as_ref().is_some_and(|scan| {
        scan.plugins.iter().any(|candidate| {
            candidate.manifest.id == plugin
                && candidate
                    .manifest
                    .settings
                    .iter()
                    .any(|setting| setting.id == key && setting.kind.accepts(&value))
        })
    });
    if !valid {
        return;
    }
    SettingsStore::global(cx).update(cx, |store, cx| {
        store.update(
            |settings| {
                settings
                    .plugins
                    .entries
                    .entry(plugin.to_owned())
                    .or_default()
                    .settings
                    .insert(key.to_owned(), value.clone());
            },
            cx,
        );
    });
    dispatch(
        plugin,
        api::SETTINGS_CHANGED,
        &json!({ "id": key, "value": value }),
        cx,
    );
}

pub(crate) mod settings_page;

#[cfg(test)]
pub(crate) fn install_test_settings(cx: &mut App) {
    let manifest = serde_json::from_value(json!({
        "id": "org.arke.test",
        "name": "Test plugin",
        "version": "1.0.0",
        "architecture": "wasm32",
        "runtime": "wasm",
        "api_version": api::ABI_VERSION,
        "library": "test.wasm",
        "permissions": ["enable_index"],
        "settings": [{
            "id": "follow",
            "label": "Follow test signals",
            "type": "toggle",
            "default": false
        }, {
            "id": "limit",
            "label": "Test result limit",
            "type": "integer",
            "default": 40,
            "min": 1,
            "max": 200
        }, {
            "id": "paths",
            "label": "Test excluded paths",
            "type": "path_list"
        }]
    }))
    .unwrap();
    cx.set_global(Host {
        scan: Some(Scan {
            plugins: vec![Installed {
                directory: PathBuf::new(),
                manifest,
                package: "test".into(),
            }],
            rollback: BTreeSet::from(["org.arke.test".into()]),
            ..Scan::default()
        }),
        resident: true,
        ..Host::default()
    });
    SettingsStore::global(cx).update(cx, SettingsStore::mark_loaded);
}

#[cfg(test)]
fn register_test_plugin(
    id: &str,
    callback: test_native::TestEntry,
    requested: &[Permission],
    granted: &[Permission],
    cx: &mut App,
) {
    let send = mailbox::Inbox::new().sender(id.into());
    let plugin = Loaded {
        kind: Runtime::Native,
        shortcut: None,
        package: "test".into(),
        requested: requested.iter().copied().collect(),
        commands: BTreeSet::from(["inspect".into()]),
        implementation: Implementation::TestNative(test_native::TestNative::with_entry(
            callback, send,
        )),
    };
    if cx.try_global::<Host>().is_none() {
        cx.set_global(Host::default());
    }
    cx.global_mut::<Host>()
        .loaded
        .insert(id.into(), Rc::new(plugin));
    SettingsStore::global(cx).update(cx, |store, cx| {
        store.update(
            |settings| {
                settings.plugins.enabled = true;
                settings.plugins.entries.insert(
                    id.into(),
                    PluginPreferences {
                        enabled: true,
                        approval: Some(Approval {
                            package: "test".into(),
                            permissions: granted.iter().copied().collect(),
                            reviewed: true,
                        }),
                        ..Default::default()
                    },
                );
            },
            cx,
        );
    });
}

/// Namespaces per-launch AppContainer profiles by the owning data directory.
pub(crate) fn profile_prefix(data: &std::path::Path) -> String {
    use sha2::{Digest as _, Sha256};
    let hash = Sha256::digest(iris_core::path::key(data).as_bytes());
    let mut prefix = [0; 8];
    prefix.copy_from_slice(&hash[..8]);
    format!("Iris.Plugin.{:016x}.", u64::from_le_bytes(prefix))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[gpui::test]
    fn approved_wasm_plugin_loads_through_the_host(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let id = "org.arke.wasm-test";
        let package = dir.path().join(id);
        std::fs::create_dir(&package).unwrap();
        std::fs::write(package.join(manifest::MANIFEST), json!({
            "id": id, "name": "Wasm test", "version": "1.0.0",
            "runtime": "wasm", "architecture": "wasm32", "api_version": 1, "library": "test.wasm",
            "permissions": ["search"],
        }).to_string()).unwrap();
        let code = wat::parse_str(
            r#"(module
            (import "arke" "request" (func $request (param i32 i32) (result i32)))
            (memory (export "memory") 1)
            (data (i32.const 4096) "{\22id\22:1,\22op\22:\22capabilities\22}")
            (func (export "arke_plugin_alloc_v1") (param i32) (result i32) i32.const 0)
            (func (export "arke_plugin_free_v1") (param i32 i32))
            (func (export "arke_plugin_event_v1") (param i32 i32 i32) (result i32)
                i32.const 4096 i32.const 28 call $request))"#,
        )
        .unwrap();
        std::fs::write(package.join("test.wasm"), code).unwrap();
        let scanned = manifest::discover(dir.path()).unwrap();
        let package_id = scanned.plugins[0].package.clone();
        let store = cx.update(|cx| {
            let store = SettingsStore::init(None, cx);
            cx.set_global(Host {
                scan: Some(scanned),
                startup_ids: BTreeSet::from([id.into()]),
                ..Host::default()
            });
            loading::start(cx);
            store
        });
        cx.run_until_parked();
        cx.update(|cx| {
            assert!(!cx.global::<Host>().loaded.contains_key(id));
            assert!(cx.global::<Host>().failures.contains_key(id));
            store.update(cx, |store, cx| {
                store.update(
                    |settings| {
                        settings.plugins.enabled = true;
                        settings.plugins.entries.insert(
                            id.into(),
                            PluginPreferences {
                                enabled: true,
                                approval: Some(Approval {
                                    package: package_id,
                                    permissions: BTreeSet::new(),
                                    reviewed: false,
                                }),
                                ..PluginPreferences::default()
                            },
                        );
                    },
                    cx,
                );
            });
            cx.global_mut::<Host>().startup_ids.insert(id.into());
            loading::start(cx);
        });
        cx.run_until_parked();
        cx.update(|cx| {
            assert!(permissions::active(id, cx));
            assert!(!permissions::allowed(id, Permission::Search, cx));
        });
    }

    #[gpui::test]
    fn tray_dispatches_to_a_plugin_with_no_open_window(cx: &mut gpui::TestAppContext) {
        static CALLED: AtomicBool = AtomicBool::new(false);
        unsafe extern "C" fn entry(
            _: *const crate::plugins::test_native::TestHost,
            event: u32,
            data: *const u8,
            len: usize,
        ) -> i32 {
            // SAFETY: the host passes a readable payload until we return.
            let bytes = unsafe { std::slice::from_raw_parts(data, len) };
            CALLED.store(
                event == api::COMMAND && bytes == br#"{"id":"toggle"}"#,
                Ordering::Relaxed,
            );
            api::OK
        }

        cx.update(|cx| {
            register_test_plugin("org.arke.test", entry, &[], &[], cx);
            cx.global_mut::<Host>().tray = vec![TrayEntry {
                plugin: "org.arke.test".into(),
                command: "toggle".into(),
                label: "Test".into(),
            }];
            assert!(cx.windows().is_empty());
            run_tray(0, cx);
            assert!(CALLED.load(Ordering::Relaxed));
        });
    }
}
