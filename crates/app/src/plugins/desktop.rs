//! Broker Windows application discovery and user-selected desktop actions.
use crate::plugins::delivery::RequestId;
use gpui::App;
use iris_plugin_api::popup::Application;
use serde_json::json;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use super::{
    Host,
    permissions::{self, Permission},
    services,
};

#[derive(Default)]
pub(super) struct Catalog {
    apps: Vec<Application>,
    refreshed: Option<Instant>,
    pending: BTreeMap<String, Vec<RequestId>>,
    scanning: bool,
}

impl Catalog {
    pub(super) fn remove(&mut self, plugin: &str) {
        self.pending.remove(plugin);
    }
}

pub(super) fn applications(plugin: &str, id: RequestId, cx: &mut App) {
    let catalog = &mut cx.global_mut::<Host>().desktop;
    if catalog
        .refreshed
        .is_some_and(|at| at.elapsed() < Duration::from_secs(300))
    {
        let data = json!({ "applications": catalog.apps });
        services::respond(plugin, id, data, cx);
        return;
    }
    catalog
        .pending
        .entry(plugin.to_owned())
        .or_default()
        .push(id);
    if !catalog.scanning {
        catalog.scanning = true;
        cx.spawn(async |cx| {
            let apps = cx
                .background_executor()
                .spawn(async { crate::platform::plugins::desktop::scan() })
                .await;
            cx.update(|cx| {
                let catalog = &mut cx.global_mut::<Host>().desktop;
                catalog.scanning = false;
                let pending = std::mem::take(&mut catalog.pending);
                catalog.apps = apps;
                catalog.refreshed = Some(Instant::now());
                let data = json!({ "applications": catalog.apps });
                for (plugin, ids) in pending {
                    for id in ids {
                        if permissions::allowed(&plugin, Permission::ApplicationCatalog, cx) {
                            services::respond(&plugin, id, data.clone(), cx);
                        } else {
                            services::respond_error(&plugin, id, "permission_denied", cx);
                        }
                    }
                }
            });
        })
        .detach();
    }
}

pub(super) fn application<'a>(id: &str, cx: &'a App) -> Option<&'a Application> {
    cx.global::<Host>()
        .desktop
        .apps
        .iter()
        .find(|app| app.id == id)
}

pub(super) fn action_allowed(action: &str) -> bool {
    matches!(
        action,
        "settings"
            | "recycle"
            | "taskmgr"
            | "control"
            | "display"
            | "network"
            | "sound"
            | "bluetooth"
            | "appsfeatures"
            | "update"
            | "personalization"
            | "privacy"
            | "storage"
            | "time"
            | "power"
            | "cmd"
            | "powershell"
            | "devmgmt"
            | "services"
            | "regedit"
            | "lock"
            | "sleep"
            | "hibernate"
            | "signout"
            | "restart"
            | "shutdown"
    )
}

// Trusted labels for security-sensitive commands. Never use the plugin's label to confirm these.
pub(super) fn power_label(action: &str) -> Option<std::borrow::Cow<'static, str>> {
    use rust_i18n::t;
    Some(match action {
        "lock" => t!("plugins.desktop.lock"),
        "sleep" => t!("plugins.desktop.sleep"),
        "hibernate" => t!("plugins.desktop.hibernate"),
        "signout" => t!("plugins.desktop.signout"),
        "restart" => t!("plugins.desktop.restart"),
        "shutdown" => t!("plugins.desktop.shutdown"),
        _ => return None,
    })
}
