use std::collections::BTreeSet;

use gpui::App;
use serde::{Deserialize, Serialize};

use super::{Host, Implementation, manifest::Runtime};
use crate::settings::GlobalSettings;

pub(super) use iris_plugin_api::request::Permission;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(super) struct Approval {
    pub(super) package: String,
    #[serde(default)]
    pub(super) permissions: BTreeSet<Permission>,
    #[serde(default)]
    pub(super) reviewed: bool,
}

impl Approval {
    pub(super) fn permits_runtime(&self, runtime: Runtime) -> bool {
        runtime == Runtime::Wasm || self.reviewed
    }
}

pub(super) fn active(plugin: &str, cx: &App) -> bool {
    authorized(plugin, None, cx)
}

pub(super) fn allowed(plugin: &str, permission: Permission, cx: &App) -> bool {
    authorized(plugin, Some(permission), cx)
}

pub(super) fn refresh_workers(cx: &App) {
    for (id, plugin) in &cx.global::<Host>().loaded {
        let Implementation::Wasm(worker) = &plugin.implementation else {
            continue;
        };
        worker.update_approval(mask(id, cx));
    }
}

pub(super) fn mask(plugin: &str, cx: &App) -> u32 {
    if !active(plugin, cx) {
        return 0;
    }
    cx.global::<Host>().loaded[plugin]
        .requested
        .iter()
        .filter(|&&permission| allowed(plugin, permission, cx))
        .fold(1, |mask, &permission| mask | (2 << permission as u32))
}

fn authorized(plugin: &str, permission: Option<Permission>, cx: &App) -> bool {
    let Some(loaded) = cx.try_global::<Host>().and_then(|h| h.loaded.get(plugin)) else {
        return false;
    };
    let settings = &cx.global::<GlobalSettings>().0.read(cx).settings.plugins;
    if !settings.enabled {
        return false;
    }
    settings.entries.get(plugin).is_some_and(|entry| {
        entry.enabled
            && entry.approval.as_ref().is_some_and(|approval| {
                approval.package == loaded.package
                    && approval.permits_runtime(loaded.kind)
                    && permission.is_none_or(|permission| {
                        permission.supported(loaded.kind)
                            && loaded.requested.contains(&permission)
                            && approval.permissions.contains(&permission)
                    })
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_execution_requires_completed_package_review() {
        let mut approval: Approval = serde_json::from_value(serde_json::json!({
            "package": "test",
            "permissions": ["enable_index"]
        }))
        .unwrap();
        assert!(!approval.permits_runtime(Runtime::Native));
        assert!(approval.permits_runtime(Runtime::Wasm));
        assert_eq!(
            approval.permissions,
            BTreeSet::from([Permission::EnableIndex])
        );
        approval.reviewed = true;
        assert!(approval.permits_runtime(Runtime::Native));
    }
}
