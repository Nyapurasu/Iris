//! Opt-in, user-editable global shortcuts for manifest commands.

use std::collections::{BTreeMap, BTreeSet};

use gpui::{App, Task};
use serde_json::json;

use super::{
    Host, Lifecycle,
    permissions::{self, Permission},
    send_command, settings_for,
};
use crate::platform::hotkey::{Chord, register};
use crate::settings::GlobalSettings;

#[derive(Default)]
pub(super) struct State {
    keys: BTreeMap<String, Key>,
    recording: BTreeSet<String>,
}

struct Key {
    chord: String,
    command: String,
    registered: bool,
    _registration: Option<crate::platform::hotkey::Registration>,
    _dispatch: Option<Task<()>>,
}

pub(super) fn valid_setting(text: &str) -> bool {
    text.is_empty()
        || (text.len() <= 64
            && Chord::parse(text).is_some_and(|chord| chord.has_command_modifier()))
}

pub(super) fn sync(cx: &mut App) {
    let host = cx.global::<Host>();
    if cfg!(test) || !host.resident || host.lifecycle == Lifecycle::ShuttingDown {
        return;
    }
    let preferences = &cx.global::<GlobalSettings>().0.read(cx).settings.plugins;
    let desired: BTreeMap<_, _> = host
        .scan
        .iter()
        .flat_map(|scan| &scan.plugins)
        .filter_map(|plugin| {
            let id = &plugin.manifest.id;
            if !permissions::allowed(id, Permission::GlobalShortcut, cx)
                || host.hotkeys.recording.contains(id)
            {
                return None;
            }
            let shortcut = host.loaded.get(id)?.shortcut.as_ref()?;
            if plugin.package != host.loaded.get(id)?.package {
                return None;
            }
            let options = settings_for(plugin, preferences);
            if shortcut
                .enabled_setting
                .as_ref()
                .and_then(|id| options.get(id))
                .and_then(serde_json::Value::as_bool)
                == Some(false)
            {
                return None;
            }
            let chord = options.get(&shortcut.setting)?.as_str()?;
            (!chord.is_empty()).then(|| (id.clone(), (chord.to_owned(), shortcut.command.clone())))
        })
        .collect();
    let mut keys = std::mem::take(&mut cx.global_mut::<Host>().hotkeys.keys);
    keys.retain(|id, key| {
        desired
            .get(id)
            .is_some_and(|(chord, command)| chord == &key.chord && command == &key.command)
    });
    for (id, (chord, command)) in desired {
        keys.entry(id.clone())
            .or_insert_with(|| register_key(id, command, chord, cx));
    }
    cx.global_mut::<Host>().hotkeys.keys = keys;
}

fn register_key(plugin: String, command: String, chord: String, cx: &mut App) -> Key {
    let (tx, rx) = flume::bounded(1);
    let registration = Chord::parse(&chord).and_then(|key| match register(&key, tx) {
        Ok(registration) => Some(registration),
        Err(error) => {
            log::warn!("Global shortcut {chord} for {plugin}: {error}");
            None
        }
    });
    let registered = registration.is_some();
    let dispatch = registered.then(|| {
        let command = command.clone();
        cx.spawn(async move |cx| {
            while rx.recv_async().await.is_ok() {
                cx.update(|cx| {
                    if permissions::allowed(&plugin, Permission::GlobalShortcut, cx) {
                        send_command(
                            &plugin,
                            json!({"id": command, "source": "hotkey"}),
                            None,
                            cx,
                        );
                    }
                });
            }
        })
    });
    Key {
        command,
        chord,
        registered,
        _registration: registration,
        _dispatch: dispatch,
    }
}

pub(super) fn conflict(plugin: &str, cx: &App) -> bool {
    cx.global::<Host>()
        .hotkeys
        .keys
        .get(plugin)
        .is_some_and(|key| !key.registered)
}

pub(super) fn recording(plugin: &str, on: bool, cx: &mut App) {
    let state = &mut cx.global_mut::<Host>().hotkeys;
    if on {
        state.recording.insert(plugin.to_owned());
    } else {
        state.recording.remove(plugin);
    }
    sync(cx);
}

pub(super) fn shutdown(state: &mut State) {
    state.keys.clear();
}
