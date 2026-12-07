//! Static file commands and selection snapshots delivered on explicit invocation.

use std::path::{Path, PathBuf};

use std::rc::Rc;

use gpui::{AnyWindowHandle, App, SharedString, WeakEntity};
use serde_json::json;

use super::{
    Host, file_operations, manifest,
    permissions::{self, Permission},
    send_command, settings_page,
};

const MAX_VISIBLE_COMMANDS: usize = 128;
const MAX_SELECTION: usize = 256;
const MAX_PATH_BYTES: usize = 256 * 1024;

#[derive(Clone)]
pub(super) struct Command {
    plugin: String,
    id: String,
    label: SharedString,
    context_menu: bool,
    toolbar: bool,
    operation: Option<file_operations::Kind>,
    batch: bool,
}

pub(crate) struct Invocation {
    pub(crate) owner: AnyWindowHandle,
    pub(crate) view: WeakEntity<crate::explorer::Explorer>,
    pub(crate) directory: Option<PathBuf>,
    pub(crate) selection: Vec<(PathBuf, bool)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Surface {
    ContextMenu,
    Toolbar,
}

impl Command {
    pub(super) fn new(plugin: &str, name: &str, command: &manifest::Command) -> Self {
        Self {
            plugin: plugin.to_owned(),
            id: command.id.clone(),
            label: format!("{} — {}", name.trim(), command.label.current().trim()).into(),
            context_menu: command.context_menu,
            toolbar: command.toolbar,
            operation: command.file_operation,
            batch: command.batch,
        }
    }

    fn visible(&self, surface: Surface, cx: &App) -> bool {
        let registered = match surface {
            Surface::ContextMenu => self.context_menu,
            Surface::Toolbar => self.toolbar,
        };
        registered
            && permissions::allowed(&self.plugin, Permission::Selection, cx)
            && self
                .operation
                .is_none_or(|operation| file_operations::allowed(&self.plugin, operation, cx))
    }
}

pub(crate) fn has_toolbar_commands(cx: &App) -> bool {
    cx.try_global::<Host>()
        .is_some_and(|host| host.toolbar_available)
}

pub(super) fn refresh_toolbar(cx: &mut App) {
    let available = cx
        .global::<Host>()
        .file_commands
        .iter()
        .any(|command| command.visible(Surface::Toolbar, cx));
    if cx.global::<Host>().toolbar_available != available {
        cx.global_mut::<Host>().toolbar_available = available;
        cx.refresh_windows();
    }
}

pub(crate) fn commands(
    surface: Surface,
    directory: Option<&Path>,
    selection: &[(PathBuf, bool)],
    peer: Option<&Path>,
    cx: &App,
) -> Vec<(usize, SharedString)> {
    let Some(host) = cx.try_global::<Host>() else {
        return Vec::new();
    };
    if host.file_commands.is_empty() || !valid_context(surface, directory, selection) {
        return Vec::new();
    }
    host.file_commands
        .iter()
        .enumerate()
        .filter(|(_, command)| command.visible(surface, cx))
        .filter(|(_, command)| {
            command.operation.is_none_or(|kind| {
                file_operations::targets(kind, command.batch, directory, selection, peer).is_some()
            })
        })
        .take(MAX_VISIBLE_COMMANDS)
        .map(|(index, command)| {
            let label = settings_page::command_form_label(&command.plugin, &command.id, cx)
                .unwrap_or_else(|| {
                    command.operation.map_or_else(
                        || command.label.clone(),
                        |kind| format!("{}: {}", kind.label(), command.label).into(),
                    )
                });
            (index, label)
        })
        .collect()
}

pub(crate) fn invoke(surface: Surface, index: usize, invocation: Invocation, cx: &mut App) {
    let Some(command) = cx
        .try_global::<Host>()
        .and_then(|host| host.file_commands.get(index))
    else {
        return;
    };
    let command = command.clone();
    if !valid_invocation(&command, surface, &invocation, cx) {
        return;
    }
    if settings_page::has_command_form(&command.plugin, &command.id, cx) {
        if command.operation == Some(file_operations::Kind::Rename) && command.batch {
            open_rename_form(command, surface, invocation, cx);
            return;
        }
        let plugin = command.plugin.clone();
        let owner = invocation.owner;
        settings_page::open_command_form(&plugin, owner, cx, move |cx| {
            deliver(surface, command, invocation, cx);
        });
        return;
    }
    deliver(surface, command, invocation, cx);
}

fn open_rename_form(command: Command, surface: Surface, invocation: Invocation, cx: &mut App) {
    let plugin = command.plugin.clone();
    let owner = invocation.owner;
    let original_names = invocation
        .selection
        .iter()
        .filter_map(|(path, _)| path.file_name()?.to_str().map(str::to_owned))
        .collect();
    let invocation = Rc::new(invocation);
    let preview_selection = Rc::clone(&invocation);
    let apply_plugin = plugin.clone();
    settings_page::open_rename_form(
        &plugin,
        owner,
        original_names,
        cx,
        move |preview_id, values, cx| {
            if valid_invocation(&command, surface, &preview_selection, cx) {
                let mut event = command_payload(surface, &command, &preview_selection);
                event["form_values"] = json!(values);
                event["rename_preview"] = json!(preview_id);
                send_command(&command.plugin, event, Some(owner), cx);
            }
        },
        move |names, cx| file_operations::apply_form_rename(&apply_plugin, &invocation, names, cx),
    );
}

fn valid_invocation(
    command: &Command,
    surface: Surface,
    invocation: &Invocation,
    cx: &App,
) -> bool {
    command.visible(surface, cx)
        && valid_context(
            surface,
            invocation.directory.as_deref(),
            &invocation.selection,
        )
}

fn deliver(surface: Surface, command: Command, invocation: Invocation, cx: &mut App) {
    if !valid_invocation(&command, surface, &invocation, cx) {
        return;
    }
    let mut event = command_payload(surface, &command, &invocation);
    if let Some(values) = settings_page::command_form_values(&command.plugin, cx) {
        event["form_values"] = json!(values);
    }
    if let Some(kind) = command.operation {
        let Some(scope) =
            file_operations::offer(&command.plugin, kind, command.batch, &invocation, cx)
        else {
            return;
        };
        let key = if kind == file_operations::Kind::Transform {
            "file_transform"
        } else {
            "file_operation"
        };
        event[key] = scope;
    }
    send_command(&command.plugin, event, Some(invocation.owner), cx);
}

fn command_payload(
    surface: Surface,
    command: &Command,
    invocation: &Invocation,
) -> serde_json::Value {
    let selection: Vec<_> = invocation
        .selection
        .iter()
        .map(|(path, is_dir)| json!({"path": path.to_str(), "directory": is_dir}))
        .collect();
    json!({
        "id": command.id,
        "source": match surface {
            Surface::ContextMenu => "context_menu",
            Surface::Toolbar => "toolbar",
        },
        "context": {
            "window_id": invocation.owner.window_id().as_u64(),
            "directory": invocation.directory.as_deref().and_then(Path::to_str),
            "selection": selection,
        },
    })
}

fn valid_context(
    surface: Surface,
    directory: Option<&Path>,
    selection: &[(PathBuf, bool)],
) -> bool {
    if selection.len() > MAX_SELECTION
        || (surface == Surface::ContextMenu && directory.is_none() && selection.is_empty())
    {
        return false;
    }
    let mut bytes = 0;
    directory
        .into_iter()
        .chain(selection.iter().map(|(path, _)| path.as_path()))
        .all(|path| {
            let Some(text) = path.to_str().filter(|text| !text.contains('\0')) else {
                return false;
            };
            bytes += text.len();
            path.is_absolute() && bytes <= MAX_PATH_BYTES
        })
}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::RefCell;

    use iris_plugin_api as api;
    use serde_json::Value;

    use super::*;
    use crate::plugins::register_test_plugin;

    const ID: &str = "org.arke.test";
    thread_local! {
        static RECEIVED: RefCell<Vec<(u32, Value)>> = const { RefCell::new(Vec::new()) };
    }

    pub(crate) fn install_context_command(cx: &mut App) {
        install_file_command(None, cx);
    }

    pub(crate) fn install_file_command(operation: Option<file_operations::Kind>, cx: &mut App) {
        install_command(operation, false, &[], cx);
    }

    pub(crate) fn install_confirmation_command(cx: &mut App) {
        install_command(None, false, &[Permission::ShowConfirmation], cx);
    }

    pub(crate) fn install_prompt_and_notification(cx: &mut App) {
        install_command(
            None,
            false,
            &[Permission::PromptText, Permission::ShowNotification],
            cx,
        );
    }

    pub(crate) fn install_view_command(cx: &mut App) {
        install_command(None, false, &[Permission::PluginViews], cx);
    }

    pub(crate) fn install_batch_command(kind: file_operations::Kind, cx: &mut App) {
        install_command(Some(kind), true, &[], cx);
    }

    pub(crate) fn install_rename_form_command(cx: &mut App) {
        crate::plugins::install_test_settings(cx);
        let mut scan = cx.global_mut::<Host>().scan.take().unwrap();
        let mut manifest: manifest::Manifest = serde_json::from_str(include_str!(
            "../../../../examples/batch-rename/plugin.json"
        ))
        .unwrap();
        manifest.id = ID.into();
        let command = Command::new(ID, manifest.name.current(), &manifest.commands[0]);
        scan.plugins[0].manifest = manifest;
        install_batch_command(file_operations::Kind::Rename, cx);
        let host = cx.global_mut::<Host>();
        host.scan = Some(scan);
        host.file_commands = vec![command];
    }

    pub(crate) fn install_transform_command(cx: &mut App) {
        install_command(
            Some(file_operations::Kind::Transform),
            true,
            &[Permission::FileRead],
            cx,
        );
    }

    pub(crate) fn revoke_confirmation(cx: &mut App) {
        revoke(Permission::ShowConfirmation, cx);
    }

    pub(crate) fn revoke_views(cx: &mut App) {
        revoke(Permission::PluginViews, cx);
        cx.defer(super::super::views::settings_changed);
    }

    fn revoke(permission: Permission, cx: &mut App) {
        crate::settings::SettingsStore::global(cx).update(cx, |store, cx| {
            store.update(
                |settings| {
                    if let Some(approval) = settings
                        .plugins
                        .entries
                        .get_mut(ID)
                        .and_then(|entry| entry.approval.as_mut())
                    {
                        approval.permissions.remove(&permission);
                    }
                },
                cx,
            );
        });
        cx.defer(super::super::ui::settings_changed);
    }

    fn install_command(
        operation: Option<file_operations::Kind>,
        batch: bool,
        extra: &[Permission],
        cx: &mut App,
    ) {
        unsafe extern "C" fn entry(
            _: *const crate::plugins::test_native::TestHost,
            event: u32,
            bytes: *const u8,
            len: usize,
        ) -> i32 {
            // SAFETY: the test host supplies a borrowed byte slice for each event.
            let data = unsafe { std::slice::from_raw_parts(bytes, len) };
            if matches!(event, api::COMMAND | api::RESPONSE | api::WORKSPACE_CHANGED)
                && let Ok(value) = serde_json::from_slice(data)
            {
                RECEIVED.with_borrow_mut(|events| events.push((event, value)));
            }
            api::OK
        }

        let command = manifest::Command {
            id: "inspect".into(),
            label: "Inspect".into(),
            tray: false,
            context_menu: true,
            toolbar: true,
            file_operation: operation,
            batch,
        };
        RECEIVED.with_borrow_mut(Vec::clear);
        cx.set_global(Host {
            file_commands: vec![Command::new(ID, "Test plugin", &command)],
            file_operations: file_operations::Invocations::for_test(),
            ..Default::default()
        });
        let mut grants = vec![Permission::Selection, Permission::WorkspaceState];
        grants.extend(operation.map(file_operations::Kind::permission));
        grants.extend_from_slice(extra);
        register_test_plugin(ID, entry, &grants, &grants, cx);
        refresh_toolbar(cx);
    }

    pub(crate) fn take_commands() -> Vec<Value> {
        take_events(api::COMMAND)
    }

    pub(crate) fn take_events(event: u32) -> Vec<Value> {
        RECEIVED.with_borrow_mut(|events| {
            events
                .extract_if(.., |(kind, _)| *kind == event)
                .map(|(_, value)| value)
                .collect()
        })
    }

    pub(crate) fn request(request: Value, cx: &mut App) {
        cx.defer(move |cx| {
            crate::plugins::services::handle(
                crate::plugins::mailbox::Message {
                    arrived: std::time::Instant::now(),
                    plugin: ID.into(),
                    request: serde_json::from_value(request).unwrap(),
                },
                cx,
            );
        });
    }

    #[test]
    fn plugin_context_limits_paths_and_rejects_virtual_targets() {
        let surface = Surface::ContextMenu;
        assert!(valid_context(surface, Some(Path::new(r"C:\work")), &[]));
        assert!(!valid_context(surface, None, &[]));
        assert!(valid_context(Surface::Toolbar, None, &[]));
        assert!(!valid_context(
            surface,
            None,
            &[("sftp://example.test/work".into(), true)]
        ));
        let paths = vec![(r"C:\work\file.txt".into(), false); MAX_SELECTION + 1];
        assert!(!valid_context(surface, None, &paths));
        let long_path = PathBuf::from(format!("C:\\{}", "x".repeat(MAX_PATH_BYTES)));
        assert!(!valid_context(surface, None, &[(long_path, false)]));
    }
}
