//! One settings window per installed plugin.

use std::borrow::Cow;
use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, AnyWindowHandle, App, Bounds, Context, Entity, FocusHandle, Render, ScrollHandle,
    SharedString, Subscription, TitlebarOptions, Window, WindowBounds, WindowControlArea,
    WindowHandle, WindowOptions, div, prelude::*, size,
};
use iris_plugin_api::request::form::{Preview, PreviewId};
use rust_i18n::t;

use crate::settings::{GlobalSettings, SettingsStore};
use crate::theme::{self, UiFont as _};
use crate::workspace::settings_panel::{light_with_reveal, text_button};

use super::super::manifest::{Setting, SettingsRow};
use super::{
    Host, Installed, OptionView,
    form::{Action, Destination, Draft, Rename},
    group, settings_for, status,
};
use crate::plugins::{hotkeys, permissions};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum SettingRow {
    Option(SharedString),
}

pub(crate) struct PluginSettingsWindow {
    id: String,
    owner: AnyWindowHandle,
    focus: FocusHandle,
    scroll: ScrollHandle,
    target: Option<SettingRow>,
    reveal: Rc<Cell<bool>>,
    highlight: usize,
    recording: Option<SharedString>,
    title: String,
    form: Option<Form>,
    _subscriptions: Vec<Subscription>,
}

struct Form {
    package: String,
    draft: Entity<Draft>,
    action: Option<Action>,
}

fn installed<'a>(host: &'a Host, id: &str) -> Option<&'a Installed> {
    host.scan
        .as_ref()?
        .plugins
        .iter()
        .find(|plugin| plugin.manifest.id == id)
}

fn settings_windows(cx: &App) -> impl Iterator<Item = WindowHandle<PluginSettingsWindow>> + use<> {
    cx.windows()
        .into_iter()
        .filter_map(|handle| handle.downcast())
}

pub(super) fn record_shortcut(window: &mut Window, setting: Option<SharedString>, cx: &mut App) {
    if let Some(Some(view)) = window.root::<PluginSettingsWindow>() {
        view.update(cx, |view, cx| {
            view.set_recording(setting, cx);
            window.focus(&view.focus, cx);
        });
    }
}
pub(crate) fn open_window(
    id: &str,
    target: Option<SettingRow>,
    owner: AnyWindowHandle,
    cx: &mut App,
) {
    open(id, target, owner, None, cx);
}

pub(in crate::plugins) fn has_command_form(id: &str, command: &str, cx: &App) -> bool {
    command_form_label(id, command, cx).is_some()
}

pub(in crate::plugins) fn command_form_label(
    id: &str,
    command: &str,
    cx: &App,
) -> Option<SharedString> {
    installed(cx.global::<Host>(), id)
        .and_then(|plugin| plugin.manifest.command_form.as_ref())
        .filter(|form| form.command == command)
        .map(|form| form.title.current().to_owned().into())
}

pub(in crate::plugins) fn command_form_values(
    id: &str,
    cx: &App,
) -> Option<BTreeMap<String, serde_json::Value>> {
    let plugin = installed(cx.global::<Host>(), id)?;
    plugin.manifest.command_form.as_ref()?;
    let prefs = &cx.global::<GlobalSettings>().0.read(cx).settings.plugins;
    Some(settings_for(plugin, prefs))
}

pub(in crate::plugins) fn open_command_form(
    id: &str,
    owner: AnyWindowHandle,
    cx: &mut App,
    submit: impl FnOnce(&mut App) + 'static,
) {
    open(id, None, owner, Some(Action::Command(Box::new(submit))), cx);
}

pub(in crate::plugins) fn open_rename_form(
    id: &str,
    owner: AnyWindowHandle,
    originals: Vec<String>,
    cx: &mut App,
    request: impl Fn(PreviewId, &BTreeMap<String, serde_json::Value>, &mut App) + 'static,
    apply: impl Fn(Vec<String>, &mut App) -> Result<(), &'static str> + 'static,
) {
    open(
        id,
        None,
        owner,
        Some(Action::Rename(Rename::new(originals, request, apply))),
        cx,
    );
}

pub(in crate::plugins) fn receive_rename_preview(
    plugin: &str,
    preview: Preview,
    cx: &mut App,
) -> bool {
    if preview
        .message
        .as_ref()
        .is_some_and(|message| crate::plugins::ui::plain_text(message, 180, false).is_none())
    {
        return false;
    }
    let target = settings_windows(cx).find(|handle| {
        let window: AnyWindowHandle = (*handle).into();
        window.window_id().as_u64() == preview.id.window_id
    });
    target.is_some_and(|handle| {
        handle
            .update(cx, |view, _, cx| {
                if view.id == plugin
                    && let Some(rename) = view.rename_mut()
                {
                    let accepted = rename.receive(preview);
                    if accepted {
                        cx.notify();
                    }
                    accepted
                } else {
                    false
                }
            })
            .unwrap_or(false)
    })
}

fn open(
    id: &str,
    target: Option<SettingRow>,
    owner: AnyWindowHandle,
    mut action: Option<Action>,
    cx: &mut App,
) {
    let host = cx.global::<Host>();
    let Some(plugin) = installed(host, id) else {
        return;
    };
    let command_form = plugin.manifest.command_form.as_ref();
    if action.is_some() != command_form.is_some() {
        return;
    }
    let is_form = action.is_some();
    if is_form && !cx.windows().contains(&owner) {
        log::warn!("Cannot open command form for plugin {id}: owner window closed");
        return;
    }
    let package = plugin.package.clone();
    let title = settings_title(plugin);
    if let Some(existing) = settings_windows(cx).find(|handle| {
        handle.read(cx).is_ok_and(|view| {
            view.id == id
                && match (&view.form, &action) {
                    (None, None) => true,
                    (Some(form), Some(_)) => form.package == package,
                    _ => false,
                }
        })
    }) {
        let _ = existing.update(cx, |view, window, cx| {
            view.owner = owner;
            if let Some(form) = &mut view.form {
                if let (Some(Action::Rename(previous)), Some(Action::Rename(next))) =
                    (&form.action, &mut action)
                {
                    next.revision = previous.revision;
                }
                form.action = action;
            }
            view.schedule_preview(window.window_handle().window_id().as_u64(), cx);
            if target.is_some() {
                view.set_target(target, cx);
            }
            window.set_window_title(&title);
            window.activate_window();
            crate::app_windows::bring_to_front(window, None);
        });
        return;
    }

    let rename = matches!(action, Some(Action::Rename(_)));
    let form = action.map(|action| {
        let values = command_form_values(id, cx).unwrap_or_default();
        Form {
            package,
            draft: cx.new(|_| Draft::new(values)),
            action: Some(action),
        }
    });

    let display = owner
        .update(cx, |_, window, cx| {
            window.display(cx).map(|display| display.id())
        })
        .ok()
        .flatten();
    let bounds = Bounds::centered(
        display,
        size(
            theme::scaled_px(if rename { 980. } else { 660. }),
            theme::scaled_px(560.),
        ),
        cx,
    );
    let opened = cx.open_window(
        WindowOptions {
            display_id: display,
            titlebar: Some(TitlebarOptions {
                title: Some(title.clone().into()),
                appears_transparent: true,
                ..Default::default()
            }),
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(
                theme::scaled_px(if rename { 750. } else { 460. }),
                theme::scaled_px(330.),
            )),
            focus: true,
            ..Default::default()
        },
        |window, cx| {
            window.set_window_title(&title);
            cx.new(|cx| {
                let mut view =
                    PluginSettingsWindow::new(id.to_owned(), owner, target, form, window, cx);
                view.schedule_preview(window.window_handle().window_id().as_u64(), cx);
                view
            })
        },
    );
    match opened {
        Ok(handle) if is_form => activate_new_form(handle, id, cx),
        Ok(_) => {}
        Err(error) => log::warn!("Cannot open settings window for plugin {id}: {error:#}"),
    }
}

fn activate_new_form(handle: WindowHandle<PluginSettingsWindow>, id: &str, cx: &mut App) {
    if let Err(error) = handle.update(cx, |_, window, _| {
        window.activate_window();
        crate::app_windows::bring_to_front(window, None);
        log::info!(
            "Opened command form for plugin {id} in window {:?}",
            window.window_handle().window_id()
        );
    }) {
        log::warn!("Cannot activate command form for plugin {id}: {error:#}");
    }
}

fn settings_title(plugin: &Installed) -> String {
    if let Some(form) = &plugin.manifest.command_form {
        return form.title.current().to_owned();
    }
    format!(
        "{} · {}",
        plugin.manifest.name.current(),
        t!("settings.title")
    )
}

pub(in crate::plugins) fn close_missing(cx: &mut App) {
    if cx.global::<Host>().scan.is_none() {
        return;
    }
    for handle in settings_windows(cx) {
        if handle.read(cx).is_ok_and(|view| {
            let plugin = installed(cx.global::<Host>(), &view.id);
            match (&view.form, plugin) {
                (_, None) => true,
                (None, Some(plugin)) => plugin.manifest.command_form.is_some(),
                (Some(form), Some(plugin)) => {
                    form.package != plugin.package || plugin.manifest.command_form.is_none()
                }
            }
        }) {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
    }
}

impl PluginSettingsWindow {
    fn new(
        id: String,
        owner: AnyWindowHandle,
        target: Option<SettingRow>,
        form: Option<Form>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        crate::workspace::apply_theme(window, cx);
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let store = SettingsStore::global(cx);
        let mut subscriptions = vec![
            cx.observe_in(&store, window, |_, _, window, cx| {
                crate::workspace::apply_theme(window, cx);
                cx.notify();
            }),
            cx.observe_window_appearance(window, |_, window, cx| {
                crate::workspace::apply_theme(window, cx);
                cx.notify();
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                if !window.is_window_active() {
                    this.set_recording(None, cx);
                }
            }),
            cx.on_release(|this, cx| {
                if this.recording.is_some() {
                    hotkeys::recording(&this.id, false, cx);
                }
            }),
        ];
        if let Some(form) = &form {
            let window_id = window.window_handle().window_id().as_u64();
            subscriptions.push(cx.observe(&form.draft, move |view, _, cx| {
                view.schedule_preview(window_id, cx);
                cx.notify();
            }));
        }
        Self {
            id,
            owner,
            focus,
            scroll: ScrollHandle::new(),
            reveal: Rc::new(Cell::new(target.is_some())),
            target,
            highlight: 0,
            recording: None,
            title: String::new(),
            form,
            _subscriptions: subscriptions,
        }
    }

    fn rename_mut(&mut self) -> Option<&mut Rename> {
        match self.form.as_mut()?.action.as_mut()? {
            Action::Rename(rename) => Some(rename),
            Action::Command(_) => None,
        }
    }

    fn rename(&self) -> Option<&Rename> {
        match self.form.as_ref()?.action.as_ref()? {
            Action::Rename(rename) => Some(rename),
            Action::Command(_) => None,
        }
    }

    fn schedule_preview(&mut self, window_id: u64, cx: &mut Context<Self>) {
        let Some(rename) = self.rename_mut() else {
            return;
        };
        rename.revision = rename.revision.wrapping_add(1);
        rename.requested = false;
        rename.result = None;
        rename.error = None;
        let revision = rename.revision;
        let delay = cx.background_executor().timer(Duration::from_millis(180));
        rename.task = Some(cx.spawn(async move |weak, cx| {
            delay.await;
            let id = PreviewId {
                window_id,
                revision,
            };
            let started = weak
                .update(cx, |view, cx| view.request_preview(id, cx))
                .unwrap_or(false);
            if started {
                cx.background_executor().timer(Duration::from_secs(3)).await;
                let _ = weak.update(cx, |view, cx| {
                    if let Some(rename) = view.rename_mut()
                        && rename.revision == revision
                        && rename.requested
                    {
                        rename.requested = false;
                        rename.error = Some("preview_unavailable");
                        cx.notify();
                    }
                });
            }
        }));
    }

    fn request_preview(&mut self, id: PreviewId, cx: &mut Context<Self>) -> bool {
        let Some(form) = &self.form else {
            return false;
        };
        let draft = form.draft.clone();
        let Some(plugin) = installed(cx.global::<Host>(), &self.id) else {
            return false;
        };
        if form.package != plugin.package
            || !permissions::active(&self.id, cx)
            || !draft.read(cx).valid(plugin)
        {
            return false;
        }
        let Some(rename) = self
            .rename_mut()
            .filter(|rename| rename.revision == id.revision)
        else {
            return false;
        };
        rename.requested = true;
        let request = Rc::clone(&rename.request);
        let values = draft.read(cx).values.clone();
        request(id, &values, cx);
        true
    }

    fn key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = &event.keystroke;
        if let Some(setting) = self.recording.clone() {
            if !key.modifiers.modified() && key.key == "escape" {
                self.set_recording(None, cx);
            } else {
                let chord = if !key.modifiers.modified() && key.key == "backspace" {
                    Some(String::new())
                } else {
                    crate::commands::chord_of(key).filter(|key| hotkeys::valid_setting(key))
                };
                if let Some(chord) = chord {
                    super::set_option(&self.id, &setting, serde_json::Value::String(chord), cx);
                    self.set_recording(None, cx);
                }
            }
            cx.stop_propagation();
            return;
        }
        if key.key == "tab"
            && !key.modifiers.control
            && !key.modifiers.alt
            && !key.modifiers.platform
        {
            if key.modifiers.shift {
                crate::keynav::prev(window, cx);
            } else {
                crate::keynav::next(window, cx);
            }
            cx.stop_propagation();
        }
        if self.form.is_some() && key.key == "escape" && !key.modifiers.modified() {
            window.remove_window();
            cx.stop_propagation();
        }
    }

    fn set_recording(&mut self, setting: Option<SharedString>, cx: &mut Context<Self>) {
        if self.recording != setting {
            self.recording = setting;
            hotkeys::recording(&self.id, self.recording.is_some(), cx);
            cx.notify();
        }
    }

    fn set_target(&mut self, target: Option<SettingRow>, cx: &mut Context<Self>) {
        self.target = target;
        self.reveal.set(self.target.is_some());
        self.highlight = self.highlight.wrapping_add(1);
        cx.notify();
    }

    fn mark(&self, row: AnyElement, matches: bool) -> AnyElement {
        if !matches {
            return row;
        }
        let reveal = Rc::clone(&self.reveal);
        light_with_reveal(div().child(row), Some(self.highlight), move || {
            reveal.replace(false)
        })
    }

    fn options(&self, plugin: &Installed, cx: &App) -> Vec<AnyElement> {
        let host = cx.global::<Host>();
        let prefs = &cx.global::<GlobalSettings>().0.read(cx).settings.plugins;
        let active = permissions::active(&self.id, cx)
            && host
                .loaded
                .get(&self.id)
                .is_some_and(|running| running.package == plugin.package);
        let saved;
        let (values, invalid, destination) = if let Some(form) = &self.form {
            let draft = form.draft.read(cx);
            (
                &draft.values,
                Some(&draft.invalid),
                Destination::Draft(form.draft.clone()),
            )
        } else {
            saved = settings_for(plugin, prefs);
            (&saved, None, Destination::Saved(self.id.clone()))
        };
        let view = OptionView {
            plugin: &self.id,
            values,
            active,
            owner: self.owner,
            recording: self.recording.as_deref(),
            destination,
            invalid,
            cx,
        };
        let mut sections = Vec::new();
        let mut by_id: BTreeMap<_, _> = plugin
            .manifest
            .settings
            .iter()
            .map(|setting| (setting.id.as_str(), setting))
            .collect();
        for section in &plugin.manifest.settings_groups {
            let rows = section
                .rows
                .iter()
                .filter_map(|row| self.render_row(row, &view, &mut by_id))
                .collect::<Vec<_>>();
            if !rows.is_empty() {
                let id = section.id.clone();
                let title = section
                    .title
                    .as_ref()
                    .map(|title| Cow::Owned(title.current().to_owned()));
                sections.push(
                    div()
                        .debug_selector(move || format!("plugin-settings-group-{id}"))
                        .child(group(title, rows))
                        .into_any_element(),
                );
            }
        }
        let rows: Vec<_> = plugin
            .manifest
            .settings
            .iter()
            .filter_map(|setting| {
                (by_id.contains_key(setting.id.as_str()) && setting.visible(values))
                    .then(|| view.row(setting))
                    .flatten()
                    .map(|row| self.mark(row, self.selected(&setting.id)))
            })
            .collect();
        if !rows.is_empty() {
            sections.push(group(None, rows));
        }
        sections
    }

    fn submit_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &mut self.form else {
            return;
        };
        let Some(plugin) = installed(cx.global::<Host>(), &self.id) else {
            return;
        };
        let draft = form.draft.read(cx);
        if form.package != plugin.package
            || !permissions::active(&self.id, cx)
            || !draft.valid(plugin)
        {
            return;
        }
        let values = draft.values.clone();
        if let Some(Action::Rename(rename)) = &mut form.action {
            let Some(names) = rename.names() else {
                return;
            };
            if let Err(error) = (rename.apply)(names, cx) {
                rename.error = Some(error);
                cx.notify();
                return;
            }
        }
        let action = form.action.take();
        let id = self.id.clone();
        SettingsStore::global(cx).update(cx, |store, cx| {
            store.update(
                |settings| {
                    settings
                        .plugins
                        .entries
                        .entry(id)
                        .or_default()
                        .settings
                        .extend(values);
                },
                cx,
            );
        });
        window.remove_window();
        if let Some(Action::Command(submit)) = action {
            cx.defer(submit);
        }
    }

    fn form_footer(&self, plugin: &Installed, cx: &Context<Self>) -> Option<AnyElement> {
        let form = self.form.as_ref()?;

        let form_label = plugin
            .manifest
            .command_form
            .as_ref()?
            .submit
            .current()
            .to_owned();
        let valid = form.package == plugin.package
            && permissions::active(&self.id, cx)
            && form.draft.read(cx).valid(plugin);
        let can_submit = valid && self.rename().is_none_or(Rename::can_apply);
        let weak = cx.weak_entity();
        let submit = crate::components::Button::new("plugin-form-submit", form_label)
            .variant(crate::components::ButtonVariant::Primary)
            .size(crate::components::ButtonSize::Regular)
            .disabled(!can_submit)
            .selector(if can_submit {
                "plugin-form-submit"
            } else {
                "plugin-form-submit-disabled"
            })
            .when(can_submit, |button| {
                button.key_stop().on_click(move |_, window, cx| {
                    let _ = weak.update(cx, |view, cx| view.submit_form(window, cx));
                })
            });
        Some(
            div()
                .flex_none()
                .flex()
                .justify_end()
                .items_center()
                .gap(theme::s_8())
                .p(theme::s_16())
                .child(text_button(
                    "plugin-form-cancel",
                    t!("confirm.cancel"),
                    |_, window, _| window.remove_window(),
                ))
                .child(submit)
                .when(!valid, |footer| {
                    footer.child(status(t!("plugins.form_invalid")))
                })
                .into_any_element(),
        )
    }

    fn selected(&self, id: &str) -> bool {
        matches!(&self.target, Some(SettingRow::Option(target)) if target.as_ref() == id)
    }

    fn render_row(
        &self,
        row: &SettingsRow,
        view: &OptionView<'_>,
        by_id: &mut BTreeMap<&str, &Setting>,
    ) -> Option<AnyElement> {
        match row {
            SettingsRow::Setting(id) => {
                let setting = by_id.remove(id.as_str())?;
                if !setting.visible(view.values) {
                    return None;
                }
                view.row(setting)
                    .map(|row| self.mark(row, self.selected(id)))
            }
            SettingsRow::Actions {
                label,
                description,
                icon,
                actions,
            } => {
                let settings = actions
                    .iter()
                    .filter_map(|id| by_id.remove(id.as_str()))
                    .filter(|setting| setting.visible(view.values))
                    .collect::<Vec<_>>();
                let selected = settings.iter().any(|setting| self.selected(&setting.id));
                view.actions(label, description.as_ref(), *icon, &settings)
                    .map(|row| self.mark(row, selected))
            }
        }
    }
}

impl Render for PluginSettingsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let host = cx.global::<Host>();
        let plugin = installed(host, &self.id);
        let title = plugin.map_or_else(|| t!("settings.title").into_owned(), settings_title);
        if self.title != title {
            window.set_window_title(&title);
            self.title.clone_from(&title);
        }
        let options = plugin.map_or_else(Vec::new, |plugin| self.options(plugin, cx));
        let form_footer = plugin.and_then(|plugin| self.form_footer(plugin, cx));
        let preview = self.rename().map(Rename::render);
        let split = preview.is_some();
        crate::keynav::set_view(Some(self.scroll.clone()));
        div()
            .id("plugin-settings-window")
            .debug_selector(|| "plugin-settings-window".to_owned())
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::frame())
            .text_color(theme::text())
            .text_size(theme::fs_14())
            .ui_font()
            .child(
                div()
                    .flex_none()
                    .h(theme::scaled_px(44.))
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .id("plugin-settings-titlebar")
                            .window_control_area(WindowControlArea::Drag)
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .px(theme::s_16())
                            .flex()
                            .items_center()
                            .child(div().truncate().text_size(theme::fs_13()).child(title)),
                    )
                    .child(crate::explorer::caption_buttons(window)),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(
                        div()
                            .id("plugin-settings-scroll")
                            .when(split, Styled::w_1_2)
                            .when(!split, Styled::w_full)
                            .min_w_0()
                            .h_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(theme::s_12())
                                    .p(theme::s_16())
                                    .when(plugin.is_none(), |column| {
                                        column.child(status(t!("plugins.settings_unavailable")))
                                    })
                                    .children(options),
                            ),
                    )
                    .children(preview),
            )
            .children(form_footer)
            .map(|d| crate::motion::appear_in_place(d, "plugin-settings-enter"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn command_form_keeps_drafts_out_of_saved_settings_and_commits_on_submit(
        cx: &mut gpui::TestAppContext,
    ) {
        let owner = cx
            .add_empty_window()
            .update(|window, _| window.window_handle());
        let id = "org.arke.test";
        let submitted = Rc::new(Cell::new(false));
        let open_form = |cx: &mut App| {
            let submitted = Rc::clone(&submitted);
            open_command_form(id, owner, cx, move |_| submitted.set(true));
            settings_windows(cx).next().unwrap()
        };
        let handle = cx.update(|cx| {
            SettingsStore::init(None, cx);
            crate::text_input::bind_keys(cx);
            crate::plugins::install_test_settings(cx);
            let scan = cx.global_mut::<Host>().scan.take();
            crate::plugins::context_menu::tests::install_view_command(cx);
            let host = cx.global_mut::<Host>();
            host.scan = scan;
            let mut manifest = serde_json::from_str::<crate::plugins::manifest::Manifest>(
                include_str!("../../../../../examples/batch-rename/plugin.json"),
            )
            .unwrap();
            manifest.id = id.to_owned();
            host.scan.as_mut().unwrap().plugins[0].manifest = manifest;
            open_window(id, None, owner, cx);
            assert_eq!(settings_windows(cx).count(), 0);
            open_form(cx)
        });
        let mut view = gpui::VisualTestContext::from_window(handle.into(), cx);
        let settle = |view: &mut gpui::VisualTestContext| {
            for _ in 0..3 {
                view.update(|window, _| window.refresh());
                view.run_until_parked();
            }
        };
        let click = |view: &mut gpui::VisualTestContext, selector| {
            let bounds = view.debug_bounds(selector).expect(selector);
            view.simulate_click(bounds.center(), gpui::Modifiers::none());
        };
        let set = |view: &mut gpui::VisualTestContext, key, value| {
            view.update(|window, cx| {
                let root = window.root::<PluginSettingsWindow>().flatten().unwrap();
                let draft = root.read(cx).form.as_ref().unwrap().draft.clone();
                Destination::Draft(draft).set(key, value, cx);
            });
        };
        settle(&mut view);
        assert!(view.debug_bounds("plugin-input-template").is_some());
        assert!(view.debug_bounds("plugin-input-prefix").is_none());
        set(&mut view, "mode", serde_json::json!("affix"));
        settle(&mut view);
        assert!(view.debug_bounds("plugin-input-template").is_none());
        assert!(view.debug_bounds("plugin-input-prefix").is_some());
        click(&mut view, "plugin-input-prefix");
        view.simulate_input("Archive_");
        assert_eq!(
            view.update(|_, cx| command_form_values(id, cx).unwrap()["prefix"].clone()),
            ""
        );
        click(&mut view, "plugin-form-cancel");
        view.run_until_parked();
        assert!(!submitted.get());

        let handle = cx.update(open_form);
        let mut view = gpui::VisualTestContext::from_window(handle.into(), cx);
        set(&mut view, "mode", serde_json::json!("number"));
        settle(&mut view);
        let field = view.debug_bounds("plugin-field-padding").unwrap();
        let hint = view.debug_bounds("plugin-integer-hint-padding").unwrap();
        assert!(field.contains(&hint.center()));
        view.simulate_click(hint.center(), gpui::Modifiers::none());
        view.simulate_keystrokes("ctrl-a");
        view.simulate_input("1.5");
        settle(&mut view);
        assert!(view.debug_bounds("plugin-integer-error-padding").is_some());
        assert!(view.debug_bounds("plugin-form-submit").is_none());
        view.simulate_keystrokes("ctrl-a");
        view.simulate_input("0");
        settle(&mut view);
        assert!(view.debug_bounds("plugin-form-submit").is_none());
        view.simulate_keystrokes("ctrl-a");
        view.simulate_input("4");
        settle(&mut view);
        assert!(view.debug_bounds("plugin-integer-error-padding").is_none());
        assert!(view.debug_bounds("plugin-form-submit").is_some());
        set(&mut view, "mode", serde_json::json!("affix"));
        set(&mut view, "prefix", serde_json::json!("Archive_"));
        settle(&mut view);
        click(&mut view, "plugin-form-submit");
        view.run_until_parked();
        assert!(submitted.get());
        assert_eq!(
            cx.update(|cx| command_form_values(id, cx).unwrap()["prefix"].clone()),
            "Archive_"
        );
    }

    #[gpui::test]
    fn launcher_settings_groups_show_pinyin_controls_and_keep_choices_overlaid(
        cx: &mut gpui::TestAppContext,
    ) {
        let owner = cx
            .add_empty_window()
            .update(|window, _| window.window_handle());
        let id = "org.arke.launcher";
        let handle = cx.update(|cx| {
            SettingsStore::init(None, cx);
            crate::plugins::install_test_settings(cx);
            let scan = cx.global_mut::<Host>().scan.as_mut().unwrap();
            scan.plugins[0].manifest =
                serde_json::from_str(include_str!("../../../../../examples/launcher/plugin.json"))
                    .unwrap();
            open_window(
                id,
                Some(SettingRow::Option("double_pinyin".into())),
                owner,
                cx,
            );
            settings_windows(cx).next().unwrap()
        });
        let mut view = gpui::VisualTestContext::from_window(handle.into(), cx);
        let settle = |view: &mut gpui::VisualTestContext| {
            for _ in 0..3 {
                view.update(|window, _| window.refresh());
                view.run_until_parked();
            }
        };
        let reveal = |view: &mut gpui::VisualTestContext, id: &'static str| {
            handle
                .update(view, |window, _, cx| {
                    window.set_target(Some(SettingRow::Option(id.into())), cx);
                })
                .unwrap();
            settle(view);
        };
        let click = |view: &mut gpui::VisualTestContext, selector| {
            let bounds = view.debug_bounds(selector).expect(selector);
            view.simulate_click(bounds.center(), gpui::Modifiers::none());
            settle(view);
        };
        settle(&mut view);
        assert!(view.debug_bounds("plugin-settings-group-general").is_some());
        assert!(
            view.debug_bounds("plugin-settings-group-search-input")
                .is_some()
        );
        assert!(view.debug_bounds("plugin-option-pinyin").is_none());
        assert!(view.debug_bounds("plugin-option-double_pinyin").is_some());
        assert!(view.debug_bounds("plugin-option-pinyin_layout").is_none());
        click(&mut view, "plugin-toggle-org.arke.launcher-double_pinyin");
        reveal(&mut view, "pinyin_layout");
        let before = view.debug_bounds("plugin-settings-group-sources").unwrap();
        click(&mut view, "plugin-choice-pinyin_layout");
        assert!(view.debug_bounds("plugin-choice-list").is_some());
        assert_eq!(
            view.debug_bounds("plugin-settings-group-sources"),
            Some(before)
        );
        click(&mut view, "plugin-choice-item-1");
        assert!(view.debug_bounds("plugin-choice-list").is_none());
        let value = view.update(|_, cx| {
            let host = cx.global::<Host>();
            let prefs = &cx.global::<GlobalSettings>().0.read(cx).settings.plugins;
            settings_for(installed(host, id).unwrap(), prefs)["pinyin_layout"].clone()
        });
        assert_eq!(value, "3");
    }

    #[gpui::test]
    fn plugin_settings_windows_are_independent_and_close_on_removal(cx: &mut gpui::TestAppContext) {
        let owner = cx
            .add_empty_window()
            .update(|window, _| window.window_handle());
        cx.update(|cx| {
            SettingsStore::init(None, cx);
            crate::plugins::install_test_settings(cx);
            let first_id = "org.arke.test";
            let second_id = "org.arke.second";
            let scan = cx.global_mut::<Host>().scan.as_mut().unwrap();
            let mut second = scan.plugins[0].clone();
            second.manifest.id = second_id.to_owned();
            scan.plugins.push(second);

            open_window(first_id, None, owner, cx);
            open_window(second_id, None, owner, cx);
            let opened: Vec<_> = settings_windows(cx).collect();
            assert_eq!(opened.len(), 2);
            let first = opened
                .iter()
                .copied()
                .find(|window| window.read(cx).unwrap().id == first_id)
                .unwrap();
            open_window(
                first_id,
                Some(SettingRow::Option("limit".into())),
                owner,
                cx,
            );
            assert_eq!(settings_windows(cx).count(), 2);
            assert_eq!(
                first.read(cx).unwrap().target,
                Some(SettingRow::Option("limit".into()))
            );

            cx.global_mut::<Host>()
                .scan
                .as_mut()
                .unwrap()
                .plugins
                .retain(|plugin| plugin.manifest.id != first_id);
            close_missing(cx);
        });
        cx.run_until_parked();
        cx.update(|cx| {
            let mut windows = settings_windows(cx);
            assert_eq!(
                windows.next().unwrap().read(cx).unwrap().id,
                "org.arke.second"
            );
            assert!(windows.next().is_none());
        });
    }
}
