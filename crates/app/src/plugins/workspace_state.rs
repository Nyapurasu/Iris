//! Read the Integration API's published workspace without exposing HWNDs or search text.

use crate::plugins::delivery::RequestId;
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use gpui::{App, Task};
use serde_json::{Value, json};

use super::{
    Host,
    permissions::{self, Permission},
    services, try_dispatch,
};
use crate::api::{self, Location, WindowState};

const COALESCE: Duration = Duration::from_millis(50);
const MAX_SELECTION: usize = 256;
const MAX_PATH_BYTES: usize = 64 * 1024;

#[derive(Default)]
pub(super) struct Subscriptions {
    last: BTreeMap<String, Value>,
    pending: Option<Task<()>>,
}

impl Subscriptions {
    pub(super) fn remove(&mut self, plugin: &str) -> bool {
        let removed = self.last.remove(plugin).is_some();
        if self.last.is_empty() {
            self.pending.take();
        }
        removed
    }
}

fn active_window(cx: &App) -> Option<(u64, std::sync::Arc<WindowState>)> {
    let id = crate::app_windows::last_window(cx)?.window_id().as_u64();
    Some((id, api::published_window(id)?))
}

pub(super) fn read(plugin: &str, cx: &App) -> Value {
    let window = active_window(cx);
    snapshot(
        window.as_ref().map(|(id, window)| (*id, &**window)),
        permissions::allowed(plugin, Permission::Selection, cx),
    )
}

pub(super) fn subscribe(plugin: &str, request: RequestId, cx: &mut App) {
    let state = read(plugin, cx);
    cx.global_mut::<Host>()
        .workspace
        .last
        .insert(plugin.to_owned(), state.clone());
    services::respond(plugin, request, state, cx);
}

pub(super) fn settings_changed(cx: &mut App) {
    let revoked: Vec<_> = cx
        .global::<Host>()
        .workspace
        .last
        .keys()
        .filter(|plugin| !permissions::allowed(plugin, Permission::WorkspaceState, cx))
        .cloned()
        .collect();
    for plugin in revoked {
        cx.global_mut::<Host>().workspace.remove(&plugin);
    }
    changed(cx);
}

pub(crate) fn changed(cx: &mut App) {
    if cx
        .try_global::<Host>()
        .is_none_or(|host| host.workspace.last.is_empty() || host.workspace.pending.is_some())
    {
        return;
    }
    let timer = cx.background_executor().timer(COALESCE);
    let pending = cx.spawn(async move |cx| {
        timer.await;
        cx.update(flush);
    });
    cx.global_mut::<Host>().workspace.pending = Some(pending);
}

fn flush(cx: &mut App) {
    cx.global_mut::<Host>().workspace.pending.take();
    let window = active_window(cx);
    let window = window.as_ref().map(|(id, window)| (*id, &**window));
    let mut base = None;
    let mut with_selection = None;
    let updates: Vec<_> = cx
        .global::<Host>()
        .workspace
        .last
        .iter()
        .filter(|(plugin, _)| permissions::allowed(plugin, Permission::WorkspaceState, cx))
        .filter_map(|(plugin, last)| {
            let state = if permissions::allowed(plugin, Permission::Selection, cx) {
                with_selection.get_or_insert_with(|| snapshot(window, true))
            } else {
                base.get_or_insert_with(|| snapshot(window, false))
            };
            (last != state).then(|| (plugin.clone(), state.clone()))
        })
        .collect();
    let mut retry = false;
    for (plugin, state) in updates {
        match try_dispatch(&plugin, iris_plugin_api::WORKSPACE_CHANGED, &state, cx) {
            iris_plugin_api::OK => {
                cx.global_mut::<Host>().workspace.last.insert(plugin, state);
            }
            iris_plugin_api::BUSY => retry = true,
            _ => {}
        }
    }
    if retry {
        changed(cx);
    }
}

fn snapshot(window: Option<(u64, &WindowState)>, selection: bool) -> Value {
    let Some((id, window)) = window else {
        return json!({ "workspace": null });
    };
    let Some((tab, pane)) = window
        .tabs
        .get(window.active_tab)
        .and_then(|tab| tab.panes.get(tab.active_pane).map(|pane| (tab, pane)))
    else {
        return json!({ "workspace": null });
    };
    let (kind, path) = match &pane.location {
        Location::Folder(path) => ("folder", safe_path(path)),
        Location::Search { path, .. } => ("search", path.as_deref().and_then(safe_path)),
        Location::Remote(_) => ("remote", None),
        Location::Home => ("home", None),
        Location::RecycleBin => ("recycle_bin", None),
        Location::Other => ("other", None),
    };
    let mut workspace = json!({
        "window_id": id,
        "active_tab": window.active_tab,
        "tab_count": window.tabs.len(),
        "active_pane": tab.active_pane,
        "location": { "kind": kind, "path": path },
    });
    if selection {
        let mut bytes = 0;
        let paths: Vec<_> = pane
            .selection
            .iter()
            .filter_map(|path| safe_path(Path::new(path)))
            .take(MAX_SELECTION)
            .take_while(|path| {
                bytes += path.len();
                bytes <= MAX_PATH_BYTES
            })
            .collect();
        workspace["selection_truncated"] = json!(paths.len() < pane.selection.len());
        workspace["selection"] = json!(paths);
    }
    json!({ "workspace": workspace })
}

fn safe_path(path: &Path) -> Option<&str> {
    if !path.is_absolute() || iris_core::remote::is_remote(path) {
        return None;
    }
    path.to_str()
        .filter(|path| path.len() <= MAX_PATH_BYTES && !path.contains(['\0', '\u{fffd}']))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{PaneState, TabState};

    #[test]
    fn plugin_workspace_hides_search_text_and_requires_selection_grant() {
        let window = WindowState {
            hwnd: 99,
            active_tab: 0,
            tabs: vec![TabState {
                active_pane: 0,
                panes: vec![PaneState {
                    rename: None,
                    location: Location::Search {
                        path: Some(r"C:\Work".into()),
                        query: "private".into(),
                    },
                    selection: vec![r"C:\Work\notes.txt".into(), "sftp://example.test/a".into()],
                }],
            }],
        };
        let state = snapshot(Some((9, &window)), false);
        assert_eq!(state["workspace"]["window_id"], 9);
        assert_eq!(
            state["workspace"]["location"],
            json!({"kind":"search","path":r"C:\Work"})
        );
        assert!(state["workspace"].get("hwnd").is_none());
        assert!(state["workspace"].get("selection").is_none());
        let state = snapshot(Some((9, &window)), true);
        assert_eq!(
            state["workspace"]["selection"],
            json!([r"C:\Work\notes.txt"])
        );
        assert_eq!(state["workspace"]["selection_truncated"], true);
        assert_eq!(snapshot(None, true), json!({ "workspace": null }));
    }
    #[gpui::test]
    fn plugin_workspace_retries_latest_snapshot_after_backpressure(cx: &mut gpui::TestAppContext) {
        use iris_plugin_api as api;
        use std::sync::atomic::{AtomicUsize, Ordering};
        static ATTEMPTS: AtomicUsize = AtomicUsize::new(0);
        unsafe extern "C" fn callback(
            _: *const crate::plugins::test_native::TestHost,
            code: u32,
            _: *const u8,
            _: usize,
        ) -> i32 {
            if code == api::WORKSPACE_CHANGED && ATTEMPTS.fetch_add(1, Ordering::Relaxed) == 0 {
                api::BUSY
            } else {
                api::OK
            }
        }
        let plugin = "org.test.workspace";
        cx.update(|cx| {
            crate::settings::SettingsStore::init(None, cx);
            crate::plugins::register_test_plugin(
                plugin,
                callback,
                &[Permission::WorkspaceState],
                &[Permission::WorkspaceState],
                cx,
            );
            cx.global_mut::<Host>()
                .workspace
                .last
                .insert(plugin.into(), json!({"workspace":{"window_id":1}}));
            flush(cx);
            assert_eq!(
                cx.global::<Host>().workspace.last[plugin]["workspace"]["window_id"],
                1
            );
        });
        cx.run_until_parked();
        cx.executor().advance_clock(COALESCE);
        cx.run_until_parked();
        cx.update(|cx| {
            assert_eq!(
                cx.global::<Host>().workspace.last[plugin],
                json!({"workspace":null})
            );
        });
        assert_eq!(ATTEMPTS.load(Ordering::Relaxed), 2);
    }
}
