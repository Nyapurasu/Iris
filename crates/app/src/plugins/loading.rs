//! Prepare approved packages off-thread, then publish their capabilities on the UI thread.

use std::rc::Rc;

use gpui::App;
use serde_json::{Value, json};

use super::{
    Host, Implementation, Lifecycle, Loaded, Native, Preferences, TrayEntry, context_menu, mailbox,
    manifest::{Installed, Runtime},
    publish_tray, services, settings_for, wasm,
};
use crate::settings::GlobalSettings;

pub(super) fn start(cx: &mut App) {
    let host = cx.global_mut::<Host>();
    let ids = std::mem::take(&mut host.startup_ids);
    let pending: Vec<_> = host
        .scan
        .iter()
        .flat_map(|scan| &scan.plugins)
        .filter(|plugin| ids.contains(&plugin.manifest.id))
        .cloned()
        .collect();
    if pending.is_empty() {
        return;
    }
    host.busy = true;
    let task = cx.spawn(async move |cx| {
        let inbox = mailbox::Inbox::new();
        for plugin in pending {
            let id = plugin.manifest.id.clone();
            if let Err(error) = cx.update(|cx| load(&plugin, inbox.sender(id.clone()), cx)) {
                log::warn!("Plugin {id}: {error}");
                cx.update(|cx| {
                    cx.global_mut::<Host>().failures.insert(id, error);
                });
            }
        }
        cx.update(|cx| {
            let host = cx.global_mut::<Host>();
            host.busy = false;
            if !host.loaded.is_empty() {
                let worker = cx.spawn(async move |cx| inbox.serve(cx).await);
                cx.global_mut::<Host>().worker = Some(worker);
                publish_tray(cx);
                super::hotkeys::sync(cx);
            }
            cx.refresh_windows();
        });
    });
    cx.global_mut::<Host>().loading = Some(task);
}

fn load(plugin: &Installed, send: mailbox::Sender, cx: &mut App) -> Result<(), String> {
    let implementation = match plugin.manifest.runtime {
        Runtime::Native => Implementation::Native(Box::new(Native::new(plugin.clone(), send))),
        Runtime::Wasm => Implementation::Wasm(Box::new(wasm::Guest::new(plugin.clone(), send))),
    };
    activate(plugin, implementation, cx)
}

fn approved<'a>(plugin: &Installed, cx: &'a App) -> Result<&'a Preferences, String> {
    if cx.global::<Host>().lifecycle == Lifecycle::ShuttingDown {
        return Err("Iris is shutting down".into());
    }
    let manifest = &plugin.manifest;
    manifest.compatibility()?;
    let preferences = &cx.global::<GlobalSettings>().0.read(cx).settings.plugins;
    if !preferences.enabled
        || !preferences.entries.get(&manifest.id).is_some_and(|entry| {
            entry.enabled
                && entry.approval.as_ref().is_some_and(|approval| {
                    approval.package == plugin.package && approval.permits_runtime(manifest.runtime)
                })
        })
    {
        return Err("Approve the current plugin package in Settings → Plugins".into());
    }
    Ok(preferences)
}

pub(super) fn init_payload(plugin: &Installed, cx: &App) -> Result<Value, String> {
    let preferences = approved(plugin, cx)?;
    let manifest = &plugin.manifest;
    Ok(json!({
        "id": manifest.id,
        "settings": settings_for(plugin, preferences),
        "preferences": services::preferences(cx),
    }))
}

fn activate(
    plugin: &Installed,
    implementation: Implementation,
    cx: &mut App,
) -> Result<(), String> {
    approved(plugin, cx)?;
    let manifest = &plugin.manifest;
    let host = cx.global_mut::<Host>();
    host.failures.remove(&manifest.id);
    host.loaded.insert(
        manifest.id.clone(),
        Rc::new(Loaded {
            kind: manifest.runtime,
            shortcut: manifest.global_shortcut.clone(),
            package: plugin.package.clone(),
            requested: manifest.permissions.clone(),
            commands: manifest
                .commands
                .iter()
                .map(|command| command.id.clone())
                .collect(),
            implementation,
        }),
    );
    host.file_commands.extend(
        manifest
            .commands
            .iter()
            .filter(|command| command.context_menu || command.toolbar)
            .map(|command| {
                context_menu::Command::new(&manifest.id, manifest.name.current(), command)
            }),
    );
    host.tray.extend(
        manifest
            .commands
            .iter()
            .filter(|command| command.tray)
            .map(|command| TrayEntry {
                plugin: manifest.id.clone(),
                command: command.id.clone(),
                // Ampersands in Win32 labels mark mnemonics.
                label: command.label.current().replace('&', "&&"),
            }),
    );
    super::permissions::refresh_workers(cx);
    context_menu::refresh_toolbar(cx);
    super::sync_runtimes(cx);
    Ok(())
}
