use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

use gpui::{
    AnyElement, AnyWindowHandle, App, Context, CursorStyle, Entity, Focusable, IntoElement,
    MouseButton, PathPromptOptions, RenderOnce, SharedString, Subscription, Window, div,
    prelude::*,
};
use rust_i18n::t;
use serde_json::Value;

use crate::assets::Icon;
use crate::settings::GlobalSettings;
use crate::text_input::{InputEvent, TextInput};
use crate::theme;
use crate::workspace::settings_panel::{
    card, group, inline_switch, note_plugin_setting, set, switch, switch_action, text_button,
};

use super::manifest::{
    LocalizedText, MAX_SETTING_PATHS, PathPicker, Runtime, Setting, SettingIcon, SettingKind,
    TextInsertion, setting_path_key,
};
use super::permissions::{Approval, Permission};
use super::{
    DiskJob, Host, Installed, Lifecycle, Preferences, package, root, run_command, run_disk_job,
    scan, set_option, settings_for, ui,
};

mod choice;
mod form;
mod recovery;
pub(super) use recovery::Recovery;
mod window;
#[cfg(test)]
pub(crate) use window::PluginSettingsWindow;
pub(super) use window::close_missing;
pub(crate) use window::{SettingRow, open_window};
pub(super) use window::{
    command_form_label, command_form_values, has_command_form, open_command_form, open_rename_form,
    receive_rename_preview,
};

pub(crate) fn section(preferences: &Preferences, cx: &mut App) -> Vec<AnyElement> {
    let Some(host) = cx.try_global::<Host>() else {
        return Vec::new();
    };
    let loaded = cx.global::<GlobalSettings>().0.read(cx).loaded;
    if loaded && host.scan.is_none() && !host.busy && host.error.is_none() {
        cx.defer(scan_if_empty);
    }
    let host = cx.global::<Host>();
    let mut general = vec![card(
        Icon::Puzzle,
        t!("plugins.enable"),
        Some(t!("plugins.enable_desc")),
        if loaded {
            switch("native-plugins-enabled", preferences.enabled, |s| {
                s.plugins.enabled = !s.plugins.enabled;
            })
        } else {
            status(t!("plugins.loading"))
        },
    )];
    general.push(card(
        Icon::Tray,
        t!("plugins.tray"),
        None,
        switch(
            "native-plugins-tray",
            !preferences.hide_tray_commands,
            |settings| {
                settings.plugins.hide_tray_commands = !settings.plugins.hide_tray_commands;
            },
        ),
    ));
    general.push(management_card(loaded && !host.busy));
    if let Some(error) = &host.error {
        general.push(card(
            Icon::Info,
            t!("plugins.operation_failed"),
            Some(Cow::Owned(error.clone())),
            div().into_any_element(),
        ));
    }
    let mut sections = vec![group(None, general)];
    let mut installed = Vec::new();
    if let Some(scan) = &host.scan {
        for plugin in &scan.plugins {
            if loaded {
                note_options(plugin, preferences);
            }
            installed.push(plugin_group(plugin, preferences, host, loaded));
        }
        for (id, error) in &scan.errors {
            installed.push(plugin_error(
                id,
                error,
                loaded && !host.busy && !super::is_running(id, host),
                loaded && can_change_version(id, cx) && scan.rollback.contains(id),
                loaded
                    && preferences
                        .entries
                        .get(id)
                        .is_some_and(|entry| entry.enabled),
            ));
        }
    }
    if host.busy {
        installed.push(status(t!("plugins.loading")));
    } else if installed.is_empty() && host.error.is_none() {
        installed.push(status(if host.scan.is_some() {
            t!("plugins.empty")
        } else {
            t!("plugins.loading")
        }));
    }
    sections.push(group(Some(t!("plugins.installed")), installed));
    if let Some(recovery) = recovery::section(cx) {
        sections.push(recovery);
    }
    sections
}

fn management_card(available: bool) -> AnyElement {
    card(
        Icon::Folder,
        t!("plugins.management"),
        Some(t!("plugins.management_desc")),
        div()
            .flex()
            .flex_wrap()
            .gap(theme::s_4())
            .when(available, |row| {
                row.child(text_button(
                    "plugin-install-zip",
                    t!("plugins.install_zip"),
                    |_, window, cx| choose_package(None, window, cx),
                ))
            })
            .child(text_button(
                "plugin-folder",
                t!("plugins.folder"),
                |_, _, cx| open_folder(cx),
            ))
            .into_any_element(),
    )
}

fn scan_if_empty(cx: &mut App) {
    let host = cx.global::<Host>();
    if host.scan.is_none() && host.error.is_none() {
        scan(false, cx);
    }
}

fn package_details(manifest: &super::manifest::Manifest, state: &str) -> String {
    let runtime = match manifest.runtime {
        Runtime::Native => t!("plugins.runtime_native"),
        Runtime::Wasm => t!("plugins.runtime_wasm"),
    };
    let mut details = format!("{} · {} · {runtime}", manifest.id, manifest.version);
    if !manifest.author.is_empty() {
        details.push_str(" · ");
        details.push_str(&manifest.author);
    }
    details.push_str(" · ");
    details.push_str(state);
    details
}

fn note_options(plugin: &Installed, preferences: &Preferences) {
    let manifest = &plugin.manifest;
    if manifest.command_form.is_some() {
        return;
    }
    let name = manifest.name.current();
    let values = settings_for(plugin, preferences);
    for setting in manifest
        .settings
        .iter()
        .filter(|setting| setting.visible(&values))
    {
        note_plugin_setting(
            &manifest.id,
            name,
            &setting.id,
            setting.label.current(),
            setting.description(),
        );
    }
}

fn plugin_group(
    plugin: &Installed,
    preferences: &Preferences,
    host: &Host,
    loaded: bool,
) -> AnyElement {
    let manifest = &plugin.manifest;
    let id = &manifest.id;
    let entry = preferences.entries.get(id);
    let approval = entry
        .and_then(|entry| entry.approval.as_ref())
        .filter(|approval| approval.package == plugin.package);
    let enabled = entry.is_some_and(|entry| entry.enabled);
    let reviewed = approval.is_some_and(|approval| approval.reviewed);
    let requested =
        enabled && approval.is_some_and(|approval| approval.permits_runtime(manifest.runtime));
    let active = requested
        && preferences.enabled
        && host
            .loaded
            .get(id)
            .is_some_and(|running| running.package == plugin.package);
    let incompatible = manifest.compatibility().err();
    let pending = requested && preferences.enabled && !active;
    let running = super::is_running(id, host);
    let state = if let Some(error) = host.failures.get(id).or(incompatible.as_ref()) {
        Cow::Borrowed(error.as_str())
    } else if enabled && !requested {
        t!("plugins.package_changed")
    } else if !host.resident {
        t!("plugins.resident_only")
    } else if pending {
        t!("plugins.pending")
    } else if active && !running {
        t!("plugins.dormant")
    } else if active {
        t!("plugins.active")
    } else if requested {
        t!("plugins.master_off")
    } else {
        t!("plugins.inactive")
    };
    let background = (loaded && requested && reviewed && incompatible.is_none())
        .then(|| entry.is_some_and(|entry| entry.keep_running));
    let can_remove = !host.busy && !running;
    let can_update = can_remove && host.resident && !enabled;
    let can_restore = host
        .scan
        .as_ref()
        .is_some_and(|scan| scan.rollback.contains(id));
    let actions = div()
        .children(background.map(|running| keep_running_switch(plugin, running)))
        .when(
            !host.busy && host.resident && pending && incompatible.is_none(),
            |row| row.child(restart_button()),
        )
        .when(
            !host.busy && incompatible.is_none() && (!requested || !reviewed),
            |row| row.child(enable_button(id, requested)),
        )
        .when(enabled, |row| row.child(disable_button(id)))
        .when(
            manifest.command_form.is_none() && !manifest.settings.is_empty(),
            |row| row.child(settings_button(id)),
        )
        .child(uninstall_button(id, can_remove))
        .when(can_update, |row| {
            row.child(update_button(plugin, PackageSource::Zip))
                .child(update_button(plugin, PackageSource::Folder))
                .when(can_restore, |row| row.child(rollback_button(id)))
        });
    let name = SharedString::from(manifest.name.current().to_owned());
    div()
        .id(SharedString::from(format!("plugin-{id}")))
        .flex()
        .flex_col()
        .child(card(
            Icon::Settings,
            name.clone(),
            Some(Cow::Owned(package_details(manifest, &state))),
            div().into_any_element(),
        ))
        .when(loaded, |row| row.child(plugin_controls(id, name, actions)))
        .into_any_element()
}

fn plugin_controls(id: &str, name: SharedString, actions: gpui::Div) -> AnyElement {
    let selector = format!("plugin-actions-{id}");
    let a11y = crate::a11y::active();
    actions
        .debug_selector(move || selector)
        .flex()
        .flex_wrap()
        .items_center()
        .justify_end()
        .gap(theme::s_4())
        .px(theme::s_16())
        .pb(theme::s_12())
        .when(a11y, |row| {
            div()
                .child(crate::a11y::label_scope(name))
                .child(row)
                .child(crate::a11y::end_label_scope())
        })
        .into_any_element()
}

fn enable_button(id: &str, requested: bool) -> AnyElement {
    let id = id.to_owned();
    let label = if requested {
        t!("plugins.review_permissions")
    } else {
        t!("plugins.allow")
    };
    text_button("plugin-enable", label, move |_, window, cx| {
        let owner = window.window_handle();
        let id = id.clone();
        cx.defer(move |cx| review_enable(&id, owner, false, cx));
    })
}

fn settings_button(id: &str) -> AnyElement {
    let id = id.to_owned();
    text_button(
        "plugin-settings",
        t!("settings.title"),
        move |_, window, cx| {
            let owner = window.window_handle();
            let id = id.clone();
            cx.defer(move |cx| open_window(&id, None, owner, cx));
        },
    )
}

fn restart_button() -> AnyElement {
    text_button("plugin-restart", t!("update.restart"), |_, window, cx| {
        let owner = window.window_handle();
        cx.defer(move |cx| ui::prompt_restart(owner, cx));
    })
}

fn keep_running_switch(plugin: &Installed, running: bool) -> AnyElement {
    let id = plugin.manifest.id.clone();
    let package = plugin.package.clone();
    let toggle = format!("plugin-keep-running-{id}");
    inline_switch(
        toggle.into(),
        t!("plugins.keep_process_running"),
        t!("plugins.keep_process_running_desc"),
        running,
        move |cx| {
            set(cx, |settings| {
                if let Some(entry) = settings.plugins.entries.get_mut(&id)
                    && entry.enabled
                    && entry
                        .approval
                        .as_ref()
                        .is_some_and(|approval| approval.reviewed && approval.package == package)
                {
                    entry.keep_running = !entry.keep_running;
                }
            });
        },
    )
}

fn permission_label(permission: Permission) -> Cow<'static, str> {
    match permission {
        Permission::Selection => t!("plugins.permission_selection"),
        Permission::Search => t!("plugins.permission_search"),
        Permission::EnableIndex => t!("plugins.permission_index"),
        Permission::OpenSearchSettings => t!("plugins.permission_open_settings"),
        Permission::FileMedia => t!("plugins.permission_media"),
        Permission::EmbeddedPreview => t!("plugins.permission_preview"),
        Permission::WorkspaceState => t!("plugins.permission_workspace"),
        Permission::FileRename => t!("plugins.permission_rename"),
        Permission::FileCopy => t!("plugins.permission_copy"),
        Permission::FileMove => t!("plugins.permission_move"),
        Permission::FileRead => t!("plugins.permission_file_read"),
        Permission::FileExport => t!("plugins.permission_file_export"),
        Permission::ShowConfirmation => t!("plugins.permission_confirmation"),
        Permission::PromptText => t!("plugins.permission_text"),
        Permission::ShowNotification => t!("plugins.permission_notifications"),
        Permission::PluginViews => t!("plugins.permission_views"),
        Permission::IndexPicker => t!("plugins.permission_index_picker"),
        Permission::Unknown => t!("plugins.inactive"),
        Permission::GlobalShortcut => t!("plugins.permission_global_shortcut"),
        Permission::SearchPopup => t!("plugins.permission_search_popup"),
        Permission::ApplicationCatalog => t!("plugins.permission_application_catalog"),
        Permission::OpenTarget => t!("plugins.permission_open_target"),
        Permission::DesktopActions => t!("plugins.permission_desktop_actions"),
    }
}

fn disable_button(id: &str) -> AnyElement {
    let id = id.to_owned();
    text_button("plugin-disable", t!("plugins.disable"), move |_, _, cx| {
        set(cx, |settings| {
            if let Some(entry) = settings.plugins.entries.get_mut(&id) {
                entry.enabled = false;
            }
        });
    })
}

fn plugin_error(
    id: &str,
    error: &str,
    can_remove: bool,
    can_restore: bool,
    can_disable: bool,
) -> AnyElement {
    let actions = div()
        .when(can_disable, |row| row.child(disable_button(id)))
        .child(uninstall_button(id, can_remove))
        .when(can_restore, |row| row.child(rollback_button(id)));
    let name = SharedString::from(id.to_owned());
    div()
        .id(SharedString::from(format!("plugin-error-{id}")))
        .child(card(
            Icon::Info,
            name.clone(),
            Some(Cow::Owned(error.to_owned())),
            div().into_any_element(),
        ))
        .child(plugin_controls(id, name, actions))
        .into_any_element()
}

struct OptionView<'a> {
    plugin: &'a str,
    values: &'a BTreeMap<String, Value>,
    active: bool,
    owner: AnyWindowHandle,
    recording: Option<&'a str>,
    destination: form::Destination,
    invalid: Option<&'a BTreeMap<String, String>>,
    cx: &'a App,
}

impl OptionView<'_> {
    fn row(&self, setting: &Setting) -> Option<AnyElement> {
        let (plugin, values, cx) = (self.plugin, self.values, self.cx);
        let id = &setting.id;
        let choice = |choices, value: &str| {
            choice::Control {
                key: format!("plugin-{plugin}-{id}-choice").into(),
                destination: self.destination.clone(),
                id: id.clone(),
                choices,
                value: value.to_owned(),
            }
            .into_any_element()
        };
        let button = match &setting.kind {
            SettingKind::Toggle { .. } => {
                let on = values.get(id)?.as_bool()?;
                let destination = self.destination.clone();
                let id = id.clone();
                switch_action(format!("plugin-toggle-{plugin}-{id}"), on, move |cx| {
                    destination.set(&id, Value::Bool(!on), cx);
                })
            }
            SettingKind::Choice { choices, .. } => {
                choice(choices.clone(), values.get(id)?.as_str()?)
            }
            SettingKind::Display { .. } => {
                let value = values.get(id)?.as_str()?;
                choice(super::popup::display_choices(value, cx), value)
            }
            SettingKind::Text { .. } => TextControl {
                key: SharedString::from(format!("plugin-{plugin}-{id}-text")),
                destination: self.destination.clone(),
                id: id.clone(),
                value: self
                    .invalid
                    .and_then(|invalid| invalid.get(id))
                    .cloned()
                    .unwrap_or_else(|| values[id].as_str().unwrap_or_default().to_owned()),
                placeholder: field_placeholder(setting),
                range: None,
                insertions: setting.insertions.clone(),
            }
            .into_any_element(),
            SettingKind::Shortcut { default } => shortcut_control(
                plugin,
                id,
                values.get(id)?.as_str()?,
                default,
                self.recording == Some(id.as_str()),
            ),
            SettingKind::Integer { min, max, .. } => TextControl {
                key: SharedString::from(format!("plugin-{plugin}-{id}-integer-{min}-{max}")),
                destination: self.destination.clone(),
                id: id.clone(),
                value: self
                    .invalid
                    .and_then(|invalid| invalid.get(id))
                    .cloned()
                    .unwrap_or_else(|| values[id].to_string()),
                placeholder: setting.placeholder.as_ref().map_or_else(
                    || t!("plugins.integer_placeholder").into_owned(),
                    |text| text.current().to_owned(),
                ),
                range: Some((*min, *max)),
                insertions: Vec::new(),
            }
            .into_any_element(),
            SettingKind::PathList {
                picker,
                remove_label,
                ..
            } => path_list(
                plugin,
                id,
                values.get(id)?.as_array()?,
                *picker,
                remove_label.as_ref(),
            ),
            SettingKind::Button { command, caption } => {
                self.command(id, command, caption.as_ref(), || t!("plugins.run"))
            }
        };
        let description = if matches!(setting.kind, SettingKind::Shortcut { .. })
            && super::hotkeys::conflict(plugin, cx)
        {
            Some(t!("plugins.shortcut_unavailable"))
        } else {
            setting
                .description()
                .map(|text| Cow::Owned(text.to_owned()))
        };
        Some(
            div()
                .id(SharedString::from(format!("plugin-option-{id}")))
                .debug_selector({
                    let id = id.clone();
                    move || format!("plugin-option-{id}")
                })
                .child(option_card(setting, description, button))
                .into_any_element(),
        )
    }

    fn command(
        &self,
        id: &str,
        command: &str,
        caption: Option<&LocalizedText>,
        default_label: impl FnOnce() -> Cow<'static, str>,
    ) -> AnyElement {
        let label = caption.map_or_else(default_label, |label| {
            Cow::Owned(label.current().to_owned())
        });
        let key = SharedString::from(format!("plugin-command-{id}"));
        if !self.active {
            return crate::components::Button::new(key, label.into_owned())
                .disabled(true)
                .into_any_element();
        }
        let (plugin, command, owner) = (self.plugin.to_owned(), command.to_owned(), self.owner);
        div()
            .id(key)
            .child(text_button("plugin-command", label, move |_, _, cx| {
                let owner = cx
                    .windows()
                    .contains(&owner)
                    .then_some(owner)
                    .or_else(|| crate::app_windows::last_window(cx).map(Into::into));
                run_command(&plugin, &command, owner, cx);
            }))
            .into_any_element()
    }

    fn actions(
        &self,
        label: &LocalizedText,
        description: Option<&LocalizedText>,
        icon: SettingIcon,
        settings: &[&Setting],
    ) -> Option<AnyElement> {
        if settings.is_empty() {
            return None;
        }
        let buttons = settings.iter().filter_map(|setting| match &setting.kind {
            SettingKind::Button { command, caption } => {
                Some(self.command(&setting.id, command, caption.as_ref(), || {
                    Cow::Owned(setting.label.current().to_owned())
                }))
            }
            SettingKind::PathList { picker, .. } => {
                let paths = self.values.get(&setting.id)?.as_array()?;
                (paths.len() < MAX_SETTING_PATHS).then(|| {
                    path_picker(
                        self.plugin,
                        &setting.id,
                        matches!(picker, PathPicker::Folder),
                        Some(&setting.label),
                    )
                })
            }
            _ => None,
        });
        let paths = settings
            .iter()
            .flat_map(|setting| self.action_paths(setting))
            .collect::<Vec<_>>();
        Some(
            div()
                .flex()
                .flex_col()
                .child(card(
                    setting_icon(icon),
                    label.current().to_owned(),
                    description.map(|text| Cow::Owned(text.current().to_owned())),
                    div()
                        .flex()
                        .flex_wrap()
                        .max_w(theme::scaled_px(240.))
                        .gap(theme::s_4())
                        .children(buttons)
                        .into_any_element(),
                ))
                .when(!paths.is_empty(), |row| {
                    row.child(
                        div()
                            .ml(theme::s_20())
                            .mr(theme::s_16())
                            .mb(theme::s_12())
                            .border_l_2()
                            .border_color(theme::line_strong())
                            .pl(theme::s_8())
                            .bg(theme::wash())
                            .children(paths.into_iter().enumerate().map(|(index, path)| {
                                div()
                                    .when(index > 0, |row| {
                                        row.border_t_1().border_color(theme::line())
                                    })
                                    .child(path)
                            })),
                    )
                })
                .into_any_element(),
        )
    }

    fn action_paths(&self, setting: &Setting) -> Vec<AnyElement> {
        let SettingKind::PathList { remove_label, .. } = &setting.kind else {
            return Vec::new();
        };
        self.values
            .get(&setting.id)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .enumerate()
            .map(|(index, path)| {
                div()
                    .id((SharedString::from(setting.id.clone()), index))
                    .child(card(
                        setting_icon(setting.icon),
                        path.to_owned(),
                        None,
                        path_remove(self.plugin, &setting.id, path, remove_label.as_ref()),
                    ))
                    .into_any_element()
            })
            .collect()
    }
}

fn option_card(
    setting: &Setting,
    description: Option<Cow<'static, str>>,
    control: AnyElement,
) -> AnyElement {
    let title = SharedString::from(setting.label.current().to_owned());
    let icon = setting_icon(setting.icon);
    if setting.insertions.is_empty() {
        return card(icon, title, description, control);
    }
    div()
        .child(card(
            icon,
            title.clone(),
            description,
            div().into_any_element(),
        ))
        .child(
            div()
                .px(theme::s_16())
                .pb(theme::s_12())
                .when(crate::a11y::active(), |d| {
                    d.child(crate::a11y::label_scope(title))
                })
                .child(control)
                .when(crate::a11y::active(), |d| {
                    d.child(crate::a11y::end_label_scope())
                }),
        )
        .into_any_element()
}

fn setting_icon(icon: SettingIcon) -> Icon {
    match icon {
        SettingIcon::Bolt => Icon::Bolt,
        SettingIcon::Clock => Icon::Clock,
        SettingIcon::EyeOff => Icon::EyeOff,
        SettingIcon::File => Icon::FileExt,
        SettingIcon::Folder => Icon::Folder,
        SettingIcon::Font => Icon::Font,
        SettingIcon::Open => Icon::Open,
        SettingIcon::Plus => Icon::Plus,
        SettingIcon::Power => Icon::Power,
        SettingIcon::Preview => Icon::Preview,
        SettingIcon::Restore => Icon::Restore,
        SettingIcon::Search => Icon::Search,
        SettingIcon::Settings => Icon::Settings,
        SettingIcon::Sort => Icon::Sort,
        SettingIcon::Theme => Icon::Theme,
        SettingIcon::ViewList => Icon::ViewList,
        SettingIcon::Window => Icon::Window,
        SettingIcon::WindowStart => Icon::WindowStart,
    }
}

fn shortcut_control(
    plugin: &str,
    id: &str,
    chord: &str,
    default: &str,
    recording: bool,
) -> AnyElement {
    let label = if recording {
        t!("shortcuts.press").into_owned()
    } else if chord.is_empty() {
        t!("shortcuts.none").into_owned()
    } else {
        crate::commands::display(chord)
    };
    let key = SharedString::from(id.to_owned());
    let plugin = plugin.to_owned();
    let reset = (plugin.clone(), id.to_owned(), default.to_owned());
    let off = (plugin, id.to_owned());
    div()
        .flex()
        .flex_wrap()
        .gap(theme::s_4())
        .child(text_button(
            "plugin-record-shortcut",
            label,
            move |_, window, cx| {
                window::record_shortcut(window, Some(key.clone()), cx);
            },
        ))
        .child(text_button(
            "plugin-reset-shortcut",
            t!("shortcuts.reset"),
            move |_, window, cx| {
                set_option(&reset.0, &reset.1, Value::String(reset.2.clone()), cx);
                window::record_shortcut(window, None, cx);
            },
        ))
        .child(text_button(
            "plugin-disable-shortcut",
            t!("plugins.disable_shortcut"),
            move |_, window, cx| {
                set_option(&off.0, &off.1, Value::String(String::new()), cx);
                window::record_shortcut(window, None, cx);
            },
        ))
        .into_any_element()
}
#[derive(IntoElement)]
struct TextControl {
    key: SharedString,
    destination: form::Destination,
    id: String,
    value: String,
    placeholder: String,
    range: Option<(i32, i32)>,
    insertions: Vec<TextInsertion>,
}

fn field_placeholder(setting: &Setting) -> String {
    setting
        .placeholder
        .as_ref()
        .unwrap_or(&setting.label)
        .current()
        .to_owned()
}

struct TextState {
    input: Entity<TextInput>,
    _changes: Subscription,
}

impl RenderOnce for TextControl {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let destination = self.destination.clone();
        let id = self.id.clone();
        let selector = format!("plugin-input-{}", self.id);
        let in_form = matches!(self.destination, form::Destination::Draft(_));
        let saved = self
            .range
            .and_then(|range| integer_value(&self.value, range).ok());
        let state = window.use_keyed_state(self.key, cx, |_, cx: &mut Context<TextState>| {
            let input = cx.new(|cx| {
                let mut input = TextInput::new(self.placeholder, cx).key_stop();
                input.set_text(self.value, cx);
                input
            });
            let changes = cx.subscribe(&input, move |_, input, event, cx| {
                let text = input.read(cx).committed_text();
                if in_form && matches!(event, InputEvent::Changed | InputEvent::Confirm) {
                    let value = match self.range {
                        Some(range) => integer_value(&text, range).ok(),
                        None if text.len() <= 4096 => Some(Value::String(text.clone())),
                        None => None,
                    };
                    if let Some(value) = value {
                        destination.set(&id, value, cx);
                    } else {
                        destination.invalid(&id, text, cx);
                    }
                    return;
                }
                match (self.range, event) {
                    (None, InputEvent::Changed) => {
                        destination.set(&id, Value::String(text), cx);
                    }
                    (Some(range), InputEvent::Confirm) => {
                        if let Ok(value) = integer_value(&text, range) {
                            destination.set(&id, value, cx);
                        }
                    }
                    (Some(_), InputEvent::Changed) => cx.notify(),
                    _ => {}
                }
            });
            TextState {
                input,
                _changes: changes,
            }
        });
        let input = state.read(cx).input.clone();
        let current = input.read(cx).committed_text();
        let integer = self.range.map(|range| integer_value(&current, range));
        let hint = integer
            .as_ref()
            .and_then(|value| integer_hint(value.as_ref().err().copied(), &current));
        let save = integer
            .and_then(Result::ok)
            .filter(|value| !in_form && Some(value) != saved.as_ref());
        div()
            .debug_selector(move || selector)
            .flex()
            .flex_col()
            .gap(theme::s_4())
            .child(
                crate::components::field(&input, window, cx)
                    .cursor(CursorStyle::IBeam)
                    .on_mouse_down(MouseButton::Left, {
                        let focus = input.focus_handle(cx);
                        move |_, window, cx| {
                            window.focus(&focus, cx);
                            window.prevent_default();
                        }
                    })
                    .debug_selector({
                        let id = self.id.clone();
                        move || format!("plugin-field-{id}")
                    })
                    .when(self.insertions.is_empty(), |field| {
                        field.w(theme::scaled_px(180.))
                    })
                    .when_some(hint, |field, (message, invalid)| {
                        field
                            .gap(theme::s_8())
                            .when(invalid, |field| field.border_color(theme::danger()))
                            .child(field_hint(&self.id, message, invalid))
                    }),
            )
            .when(!self.insertions.is_empty(), |row| {
                row.child(text_insertions(&self.id, self.insertions, &input))
            })
            .when_some(save, |row, value| {
                row.child(text_button(
                    "plugin-integer-save",
                    t!("plugins.save"),
                    move |_, _, cx| {
                        self.destination.set(&self.id, value.clone(), cx);
                    },
                ))
            })
    }
}

fn field_hint(id: &str, message: Cow<'static, str>, invalid: bool) -> gpui::Div {
    let selector = if invalid {
        format!("plugin-integer-error-{id}")
    } else {
        format!("plugin-integer-hint-{id}")
    };
    div()
        .debug_selector(move || selector)
        .max_w(theme::scaled_px(120.))
        .truncate()
        .flex_none()
        .text_size(theme::fs_12())
        .text_color(if invalid {
            theme::danger()
        } else {
            theme::text_muted()
        })
        .child(message.into_owned())
}

fn text_insertions(
    id: &str,
    insertions: Vec<TextInsertion>,
    input: &Entity<TextInput>,
) -> gpui::Div {
    div()
        .flex()
        .flex_wrap()
        .gap(theme::s_4())
        .children(
            insertions
                .into_iter()
                .enumerate()
                .map(|(index, insertion)| {
                    let key = SharedString::from(format!("plugin-insert-{id}-{index}"));
                    let label = SharedString::from(insertion.label.current().to_owned());
                    let input = input.clone();
                    let selector = key.to_string();
                    crate::components::Button::new(key, label)
                        .selector(selector)
                        .key_stop()
                        .on_click(move |_, window, cx| {
                            window.focus(&input.focus_handle(cx), cx);
                            input.update(cx, |input, cx| {
                                input.insert_text(&insertion.text, window, cx);
                            });
                        })
                }),
        )
}

#[derive(Clone, Copy)]
enum IntegerError {
    Invalid,
    OutOfRange,
}

fn integer_value(text: &str, (min, max): (i32, i32)) -> Result<Value, IntegerError> {
    use std::num::IntErrorKind;
    let value: i32 = text
        .trim()
        .parse()
        .map_err(|error: std::num::ParseIntError| match error.kind() {
            IntErrorKind::PosOverflow | IntErrorKind::NegOverflow => IntegerError::OutOfRange,
            _ => IntegerError::Invalid,
        })?;
    (min..=max)
        .contains(&value)
        .then(|| Value::from(value))
        .ok_or(IntegerError::OutOfRange)
}

fn integer_hint(error: Option<IntegerError>, text: &str) -> Option<(Cow<'static, str>, bool)> {
    if text.is_empty() {
        return None;
    }
    Some(match error {
        Some(IntegerError::Invalid) => (t!("plugins.integer_invalid"), true),
        Some(IntegerError::OutOfRange) => (t!("plugins.integer_range"), true),
        None => (t!("plugins.integer_placeholder"), false),
    })
}

fn path_list(
    plugin: &str,
    id: &str,
    paths: &[Value],
    picker: PathPicker,
    remove_label: Option<&LocalizedText>,
) -> AnyElement {
    let items = paths
        .iter()
        .filter_map(Value::as_str)
        .enumerate()
        .map(|(index, path)| {
            div()
                .id(index)
                .debug_selector(move || format!("plugin-path-{index}"))
                .flex()
                .items_center()
                .gap(theme::s_4())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(theme::fs_12())
                        .child(path.to_owned()),
                )
                .child(path_remove(plugin, id, path, remove_label))
        });
    div()
        .w(theme::scaled_px(248.))
        .flex()
        .flex_col()
        .gap(theme::s_4())
        .children(items)
        .when(paths.len() < MAX_SETTING_PATHS, |row| {
            row.child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(theme::s_4())
                    .when(!matches!(picker, PathPicker::Folder), |actions| {
                        actions.child(path_picker(plugin, id, false, None))
                    })
                    .when(!matches!(picker, PathPicker::File), |actions| {
                        actions.child(path_picker(plugin, id, true, None))
                    }),
            )
        })
        .into_any_element()
}

fn path_remove(plugin: &str, id: &str, path: &str, label: Option<&LocalizedText>) -> AnyElement {
    let label = label.map_or_else(
        || t!("plugins.remove_path"),
        |label| Cow::Owned(label.current().to_owned()),
    );
    let (plugin, id, path) = (plugin.to_owned(), id.to_owned(), path.to_owned());
    text_button("plugin-path-remove", label, move |_, _, cx| {
        update_paths(&plugin, &id, |paths| paths.retain(|item| item != &path), cx);
    })
}

fn path_picker(
    plugin: &str,
    id: &str,
    directories: bool,
    caption: Option<&LocalizedText>,
) -> AnyElement {
    let (plugin, id) = (plugin.to_owned(), id.to_owned());
    let (key, label) = if directories {
        ("plugin-path-add-folder", t!("plugins.add_folder"))
    } else {
        ("plugin-path-add-file", t!("plugins.add_file"))
    };
    let label = caption.map_or(label, |caption| Cow::Owned(caption.current().to_owned()));
    text_button(key, label, move |_, _, cx| {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: !directories,
            directories,
            multiple: true,
            prompt: None,
        });
        let (plugin, id) = (plugin.clone(), id.clone());
        cx.spawn(async move |cx| {
            if let Ok(Ok(Some(picked))) = picked.await {
                cx.update(|cx| {
                    update_paths(&plugin, &id, |paths| append_paths(paths, picked), cx);
                });
            }
        })
        .detach();
    })
}

fn append_paths(paths: &mut Vec<String>, picked: Vec<PathBuf>) {
    let mut keys: BTreeSet<_> = paths
        .iter()
        .filter_map(|path| setting_path_key(path))
        .collect();
    for path in picked {
        if paths.len() >= MAX_SETTING_PATHS {
            break;
        }
        if let Some(text) = path.to_str()
            && let Some(key) = setting_path_key(text)
            && keys.insert(key)
        {
            paths.push(text.to_owned());
        }
    }
}

fn update_paths(plugin: &str, id: &str, update: impl FnOnce(&mut Vec<String>), cx: &mut App) {
    let Some(installed) = cx
        .global::<Host>()
        .scan
        .as_ref()
        .and_then(|scan| scan.plugins.iter().find(|item| item.manifest.id == plugin))
    else {
        return;
    };
    let prefs = &cx.global::<GlobalSettings>().0.read(cx).settings.plugins;
    let values = settings_for(installed, prefs);
    let Some(saved) = values.get(id).and_then(Value::as_array) else {
        return;
    };
    let mut paths = saved
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    update(&mut paths);
    let value = serde_json::json!(paths);
    if value.as_array() != Some(saved) {
        set_option(plugin, id, value, cx);
    }
}

fn status(text: impl std::fmt::Display) -> AnyElement {
    div()
        .text_size(theme::fs_12())
        .text_color(theme::text_muted())
        .child(text.to_string())
        .into_any_element()
}

pub(super) struct EnableReview {
    pub(super) id: String,
    package: String,
}

fn reviewable<'a>(id: &str, cx: &'a App) -> Option<&'a Installed> {
    let host = cx.try_global::<Host>()?;
    if host.busy
        || host.lifecycle == Lifecycle::ShuttingDown
        || !cx.global::<GlobalSettings>().0.read(cx).loaded
    {
        return None;
    }
    host.scan
        .as_ref()?
        .plugins
        .iter()
        .find(|plugin| plugin.manifest.id == id && plugin.manifest.compatibility().is_ok())
}

pub(crate) fn after_install(id: &str, owner: AnyWindowHandle, cx: &mut App) {
    let owner = if cx.windows().contains(&owner) {
        Some(owner)
    } else {
        crate::app_windows::last_window(cx).map(Into::into)
    };
    if let Some(owner) = owner {
        review_enable(id, owner, true, cx);
    }
}

fn review_enable(id: &str, owner: AnyWindowHandle, installed: bool, cx: &mut App) {
    let Some(plugin) = reviewable(id, cx) else {
        return;
    };
    let manifest = &plugin.manifest;
    let title = if installed {
        t!("plugins.installed_title", name = manifest.name.current())
    } else {
        t!("plugins.enable_title", name = manifest.name.current())
    };
    let mut body = Vec::new();
    if installed {
        let enabled = cx
            .global::<GlobalSettings>()
            .0
            .read(cx)
            .settings
            .plugins
            .enabled;
        body.push(
            if enabled {
                t!("plugins.installed_activate")
            } else {
                t!("plugins.installed_disabled")
            }
            .into_owned(),
        );
    }
    if manifest.runtime == Runtime::Native {
        body.push(t!("plugins.enable_native_risk").into_owned());
    }
    let labels: Vec<_> = manifest
        .permissions
        .iter()
        .copied()
        .filter(|permission| permission.supported(manifest.runtime))
        .map(|permission| format!("• {}", permission_label(permission)))
        .collect();
    if labels.is_empty() {
        body.push(t!("plugins.enable_no_permissions").into_owned());
    } else {
        body.push(format!(
            "{}\n{}",
            t!("plugins.enable_permissions"),
            labels.join("\n")
        ));
    }
    let review = EnableReview {
        id: id.to_owned(),
        package: plugin.package.clone(),
    };
    ui::review_enable(
        owner,
        review,
        title.into_owned().into(),
        body.join("\n\n").into(),
        cx,
    );
}

pub(super) fn confirm_enable(review: &EnableReview, cx: &mut App) -> bool {
    let Some(plugin) = reviewable(&review.id, cx).filter(|plugin| plugin.package == review.package)
    else {
        return false;
    };
    let permissions = plugin
        .manifest
        .permissions
        .iter()
        .copied()
        .filter(|permission| permission.supported(plugin.manifest.runtime))
        .collect();
    set(cx, |settings| {
        let entry = settings
            .plugins
            .entries
            .entry(review.id.clone())
            .or_default();
        entry.enabled = true;
        if !entry
            .approval
            .as_ref()
            .is_some_and(|approval| approval.reviewed && approval.package == review.package)
        {
            entry.keep_running = false;
        }
        entry.approval = Some(Approval {
            package: review.package.clone(),
            permissions,
            reviewed: true,
        });
    });
    cx.global_mut::<Host>().failures.remove(&review.id);
    let host = cx.global::<Host>();
    host.resident
        && cx
            .global::<GlobalSettings>()
            .0
            .read(cx)
            .settings
            .plugins
            .enabled
        && host
            .loaded
            .get(&review.id)
            .is_none_or(|loaded| loaded.package != review.package)
}

pub(super) fn restart(cx: &mut App) {
    if cx.global::<Host>().lifecycle == Lifecycle::ShuttingDown {
        return;
    }
    let message = if crate::update_quiet::ops_running(cx) {
        t!("plugins.restart_busy").into_owned()
    } else {
        match std::env::current_exe().and_then(|exe| crate::update::spawn_after_exit(&exe)) {
            Ok(()) => {
                crate::update_quiet::quit(crate::update_quiet::QuitReason::Other, cx);
                return;
            }
            Err(error) => {
                log::warn!("Could not restart Iris for plugins: {error}");
                t!("plugins.restart_failed", error = error.to_string()).into_owned()
            }
        }
    };
    cx.global_mut::<Host>().error = Some(message);
    cx.refresh_windows();
}

#[cfg(test)]
#[gpui::test]
fn a_new_package_cannot_inherit_an_open_review(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        let store = crate::settings::SettingsStore::init(None, cx);
        super::install_test_settings(cx);
        let id = "org.arke.test";
        let review = EnableReview {
            id: id.to_owned(),
            package: "old".into(),
        };
        assert!(!confirm_enable(&review, cx));
        assert!(!store.read(cx).settings.plugins.entries.contains_key(id));
    });
}

#[derive(Clone, Copy)]
enum PackageSource {
    Zip,
    Folder,
}

impl PackageSource {
    fn update_label(self) -> Cow<'static, str> {
        match self {
            Self::Zip => t!("plugins.update_zip"),
            Self::Folder => t!("plugins.update"),
        }
    }
}

fn choose_package(
    update: Option<(String, String, PackageSource)>,
    window: &mut Window,
    cx: &mut App,
) {
    let owner = window.window_handle();
    let (source, title) = update.as_ref().map_or_else(
        || (PackageSource::Zip, t!("plugins.install_zip")),
        |(_, _, source)| (*source, source.update_label()),
    );
    let title = title.into_owned();
    let picked = match source {
        PackageSource::Zip => pick_package_zip(title, window, cx),
        PackageSource::Folder => {
            let picked = cx.prompt_for_paths(PathPromptOptions {
                files: false,
                directories: true,
                multiple: false,
                prompt: Some(title.into()),
            });
            cx.background_executor().spawn(async move {
                let paths = picked
                    .await
                    .map_err(|error| error.to_string())?
                    .map_err(|error| error.to_string())?;
                Ok(paths.and_then(|paths| paths.into_iter().next()))
            })
        }
    };
    cx.spawn(async move |cx| match picked.await {
        Ok(Some(path)) => cx.update(|cx| {
            if let Some((id, expected, _)) = update {
                if can_change_version(&id, cx) {
                    run_disk_job(cx, DiskJob::Change, move |root| {
                        package::update(root, &path, &id, &expected)
                            .map_err(|error| error.to_string())?;
                        Ok(Some(id))
                    });
                }
            } else {
                install(path, owner, cx);
            }
        }),
        Ok(None) => {}
        Err(error) => cx.update(|cx| {
            cx.global_mut::<Host>().error = Some(error);
            cx.refresh_windows();
        }),
    })
    .detach();
}

fn pick_package_zip(
    title: String,
    window: &Window,
    cx: &App,
) -> gpui::Task<Result<Option<PathBuf>, String>> {
    let request = crate::shell::PickRequest {
        title,
        filter_name: t!("plugins.zip_filter").into_owned(),
        patterns: "*.zip".to_owned(),
        folder: None,
    };
    let shell = cx.global::<Host>().services.as_ref().map_or_else(
        || Arc::new(crate::platform::SystemShell) as Arc<dyn crate::shell::Shell>,
        |services| Arc::clone(&services.shell),
    );
    let owner = crate::explorer::Explorer::owner_from(window);
    let (tx, rx) = flume::bounded(1);
    crate::explorer::spawn_thread("pick-plugin-package", move || {
        let _ = tx.send(shell.pick_file(&request, owner));
    });
    cx.background_executor().spawn(async move {
        match rx.recv_async().await {
            Ok(result) => result.map_err(|error| error.to_string()),
            Err(_) => Ok(None),
        }
    })
}

fn can_change_version(id: &str, cx: &App) -> bool {
    let host = cx.global::<Host>();
    let store = cx.global::<GlobalSettings>().0.read(cx);
    host.resident
        && !host.busy
        && !super::is_running(id, host)
        && store.loaded
        && !store
            .settings
            .plugins
            .entries
            .get(id)
            .is_some_and(|entry| entry.enabled)
}

fn update_button(plugin: &Installed, source: PackageSource) -> AnyElement {
    let choice = (plugin.manifest.id.clone(), plugin.package.clone(), source);
    let id = match source {
        PackageSource::Zip => "plugin-update-zip",
        PackageSource::Folder => "plugin-update",
    };
    text_button(id, source.update_label(), move |_, window, cx| {
        if can_change_version(&choice.0, cx) {
            choose_package(Some(choice.clone()), window, cx);
        }
    })
}

fn rollback_button(id: &str) -> AnyElement {
    let id = id.to_owned();
    text_button(
        "plugin-rollback",
        t!("plugins.rollback"),
        move |_, _, cx| {
            if can_change_version(&id, cx) {
                let id = id.clone();
                run_disk_job(cx, DiskJob::Change, move |root| {
                    package::rollback(root, &id).map_err(|error| error.to_string())?;
                    Ok(Some(id))
                });
            }
        },
    )
}

fn install(path: PathBuf, owner: AnyWindowHandle, cx: &mut App) {
    run_disk_job(cx, DiskJob::Install(owner), move |root| {
        package::install_zip(root, &path)
            .map(Some)
            .map_err(|error| error.to_string())
    });
}

fn uninstall_button(id: &str, enabled: bool) -> AnyElement {
    let id = id.to_owned();
    iris_ui::components::Button::new("plugin-uninstall", t!("plugins.uninstall"))
        .key_stop()
        .in_row()
        .disabled(!enabled)
        .on_click(move |_, _, cx| {
            let host = cx.global::<Host>();
            if super::is_running(&id, host) || host.busy {
                return;
            }
            let id = id.clone();
            run_disk_job(cx, DiskJob::Change, move |root| {
                package::uninstall(root, &id).map_err(|error| error.to_string())?;
                Ok(Some(id))
            });
        })
        .into_any_element()
}

fn open_folder(cx: &mut App) {
    let Some(path) = root() else { return };
    cx.spawn(async move |cx| {
        let result = cx
            .background_executor()
            .spawn(async move {
                std::fs::create_dir_all(&path)?;
                crate::platform::sys::open_in_explorer(&path.to_string_lossy());
                Ok::<_, std::io::Error>(())
            })
            .await;
        if let Err(error) = result {
            cx.update(|cx| {
                cx.global_mut::<Host>().error = Some(error.to_string());
                cx.refresh_windows();
            });
        }
    })
    .detach();
}
