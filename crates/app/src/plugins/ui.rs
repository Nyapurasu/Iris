//! User-initiated dialogs rendered with Iris's own confirmation controls.

use crate::plugins::delivery::RequestId;
use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

use gpui::{
    AnyWindowHandle, App, Context, Entity, FocusHandle, Focusable as _, KeyDownEvent, Render,
    SharedString, Subscription, Window, WindowId, anchored, deferred, div, point, prelude::*, px,
};
use iris_plugin_api::request::dialog::{ConfirmationRequest, DialogRequest, TextRequest};
use rust_i18n::t;
use serde_json::json;

use super::{
    Host,
    permissions::{self, Permission},
    services::respond_error,
    settings_page::{self, EnableReview},
};
use crate::components::{Button, Dialog as HostDialog, DialogButtons};
use crate::text_input::{InputEvent, TextInput};
use crate::{theme, workspace::Workspace};

const INVOCATION_LIFETIME: Duration = Duration::from_secs(10);
const MAX_INPUT_LENGTH: usize = 1024;

#[derive(Default)]
pub(super) struct Dialogs {
    next: u64,
    invocations: BTreeMap<String, Invocation>,
    open: HashMap<WindowId, Entity<Dialog>>,
}

struct Invocation {
    id: u64,
    issued: Instant,
    owner: Option<AnyWindowHandle>,
}

pub(super) fn offer(plugin: &str, owner: Option<AnyWindowHandle>, cx: &mut App) -> Option<u64> {
    if !can_prompt(plugin, cx) {
        return None;
    }
    let state = &mut cx.global_mut::<Host>().ui;
    state.next = state.next.checked_add(1)?;
    let id = state.next;
    state.invocations.insert(
        plugin.to_owned(),
        Invocation {
            id,
            issued: Instant::now(),
            owner,
        },
    );
    Some(id)
}

fn can_prompt(plugin: &str, cx: &App) -> bool {
    permissions::allowed(plugin, Permission::ShowConfirmation, cx)
        || permissions::allowed(plugin, Permission::PromptText, cx)
        || permissions::allowed(plugin, Permission::PluginViews, cx)
        || permissions::allowed(plugin, Permission::IndexPicker, cx)
        || permissions::allowed(plugin, Permission::SearchPopup, cx)
}

enum Prompt {
    Confirmation {
        danger: bool,
    },
    Text {
        initial: String,
        placeholder: String,
        max: usize,
    },
}

enum Reply {
    Plugin {
        id: String,
        request: RequestId,
        _activity: Option<super::delivery::Lease>,
    },
    Enable {
        review: EnableReview,
        owner: AnyWindowHandle,
    },
    Restart,
}

pub(super) fn review_enable(
    owner: AnyWindowHandle,
    review: EnableReview,
    title: SharedString,
    body: SharedString,
    cx: &mut App,
) {
    if let Some(workspace) = owner.downcast::<Workspace>() {
        let label = t!("plugins.allow").into_owned().into();
        let _ = show_dialog(
            workspace,
            Reply::Enable { review, owner },
            title,
            body,
            label,
            Prompt::Confirmation { danger: false },
            cx,
        );
    }
}

pub(super) fn prompt_restart(owner: AnyWindowHandle, cx: &mut App) {
    if let Some(owner) = owner.downcast::<Workspace>() {
        let _ = show_dialog(
            owner,
            Reply::Restart,
            t!("plugins.restart_title").into_owned().into(),
            t!("plugins.restart_desc").into_owned().into(),
            t!("update.restart").into_owned().into(),
            Prompt::Confirmation { danger: false },
            cx,
        );
    }
}

pub(super) fn confirm(plugin: &str, id: RequestId, request: ConfirmationRequest, cx: &mut App) {
    let prompt = Prompt::Confirmation {
        danger: request.danger,
    };
    if let Err(error) = show(plugin, id.clone(), request.dialog, prompt, cx) {
        respond_error(plugin, id, error, cx);
    }
}

pub(super) fn prompt_text(plugin: &str, id: RequestId, request: TextRequest, cx: &mut App) {
    let max = request.max_length.unwrap_or(256);
    if !(1..=MAX_INPUT_LENGTH).contains(&max)
        || !valid_text(&request.initial_value, max, false)
        || !valid_text(&request.placeholder, 80, false)
    {
        respond_error(plugin, id, "invalid_text_prompt", cx);
        return;
    }
    let placeholder = if request.placeholder.trim().is_empty() {
        t!("plugins.text_placeholder").into_owned()
    } else {
        request.placeholder
    };
    let prompt = Prompt::Text {
        initial: request.initial_value,
        placeholder,
        max,
    };
    let result = show(plugin, id.clone(), request.dialog, prompt, cx);
    if let Err(error) = result {
        respond_error(plugin, id, error, cx);
    }
}

fn show(
    plugin: &str,
    id: RequestId,
    request: DialogRequest,
    prompt: Prompt,
    cx: &mut App,
) -> Result<(), &'static str> {
    let owner = claim(plugin, request.invocation, cx)?;
    let window_id = owner.window_id();
    if is_open(window_id, cx) {
        return Err("dialog_busy");
    }
    show_in_window(plugin, id, request, prompt, owner, cx)
}

pub(super) fn claim(
    plugin: &str,
    id: u64,
    cx: &mut App,
) -> Result<gpui::WindowHandle<Workspace>, &'static str> {
    claim_invocation(plugin, id, cx)?
        .and_then(|owner| owner.downcast::<Workspace>())
        .ok_or("window_unavailable")
}

pub(super) fn claim_invocation(
    plugin: &str,
    id: u64,
    cx: &mut App,
) -> Result<Option<AnyWindowHandle>, &'static str> {
    let state = &mut cx.global_mut::<Host>().ui;
    if state
        .invocations
        .get(plugin)
        .is_none_or(|item| item.id != id)
    {
        return Err("invalid_ui_invocation");
    }
    state
        .invocations
        .remove(plugin)
        .filter(|item| item.issued.elapsed() <= INVOCATION_LIFETIME)
        .map(|invocation| invocation.owner)
        .ok_or("invalid_ui_invocation")
}

fn show_in_window(
    plugin: &str,
    id: RequestId,
    request: DialogRequest,
    prompt: Prompt,
    owner: gpui::WindowHandle<Workspace>,
    cx: &mut App,
) -> Result<(), &'static str> {
    let error = match prompt {
        Prompt::Confirmation { .. } => "invalid_confirmation",
        Prompt::Text { .. } => "invalid_text_prompt",
    };
    let title = plain_text(&request.title, 80, false).ok_or(error)?;
    let body = plain_text(&request.body, 1024, true).ok_or(error)?;
    let label = if let Some(label) = &request.confirm_label {
        plain_text(label, 32, false).ok_or(error)?
    } else {
        t!("plugins.confirmation_ok").into_owned().into()
    };
    show_dialog(
        owner,
        Reply::Plugin {
            id: plugin.to_owned(),
            request: id,
            _activity: super::hold(plugin, cx),
        },
        title,
        body,
        label,
        prompt,
        cx,
    )
}

fn show_dialog(
    owner: gpui::WindowHandle<Workspace>,
    reply: Reply,
    title: SharedString,
    body: SharedString,
    label: SharedString,
    prompt: Prompt,
    cx: &mut App,
) -> Result<(), &'static str> {
    let window_id = owner.window_id();
    if is_open(window_id, cx) {
        return Err("dialog_busy");
    }
    owner
        .update(cx, |workspace, window, cx| {
            if !workspace.plugin_confirmation_available(cx) {
                return Err("dialog_busy");
            }
            let previous = window.focused(cx);
            let dialog = cx.new(|cx| {
                let (danger, field) = match prompt {
                    Prompt::Confirmation { danger } => (danger, None),
                    Prompt::Text {
                        initial,
                        placeholder,
                        max,
                    } => {
                        let input = cx.new(|cx| {
                            let mut input = TextInput::new(placeholder, cx);
                            input.set_text(initial, cx);
                            input.select_all_text(cx);
                            input
                        });
                        let subscription = cx.subscribe_in(&input, window, Dialog::input_event);
                        (
                            false,
                            Some(TextField {
                                input,
                                max,
                                _subscription: subscription,
                            }),
                        )
                    }
                };
                Dialog {
                    reply,
                    title,
                    body,
                    label,
                    danger,
                    field,
                    focus: cx.focus_handle(),
                    cancel: cx.focus_handle(),
                    confirm: cx.focus_handle(),
                    previous,
                }
            });
            let focus = dialog.read(cx).field.as_ref().map_or_else(
                || dialog.read(cx).cancel.clone(),
                |field| field.input.read(cx).focus_handle(cx),
            );
            cx.global_mut::<Host>().ui.open.insert(window_id, dialog);
            window.focus(&focus, cx);
            if !window.is_window_active() {
                crate::app_windows::bring_to_front(window, None);
            }
            cx.notify();
            Ok(())
        })
        .unwrap_or(Err("window_unavailable"))
}

pub(super) fn plain_text(value: &str, max: usize, multiline: bool) -> Option<SharedString> {
    let value = value.trim();
    (!value.is_empty() && valid_text(value, max, multiline)).then(|| value.to_owned().into())
}

fn valid_text(value: &str, max: usize, multiline: bool) -> bool {
    value.chars().take(max + 1).count() <= max
        && !value.chars().any(|ch| {
            (ch.is_control() && !(multiline && ch == '\n'))
                || matches!(ch, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}'
                | '\u{2066}'..='\u{2069}')
        })
}

pub(crate) fn is_open(id: WindowId, cx: &App) -> bool {
    cx.try_global::<Host>()
        .is_some_and(|host| host.ui.open.contains_key(&id))
}

pub(crate) fn dialog(window: &Window, cx: &App) -> Option<Entity<Dialog>> {
    cx.try_global::<Host>()?
        .ui
        .open
        .get(&window.window_handle().window_id())
        .cloned()
}

pub(super) fn settings_changed(cx: &mut App) {
    let state = &cx.global::<Host>().ui;
    let revoked: Vec<_> = state
        .invocations
        .keys()
        .filter(|plugin| !can_prompt(plugin, cx))
        .cloned()
        .collect();
    let dialogs: Vec<_> = state
        .open
        .iter()
        .filter_map(|(id, dialog)| {
            let dialog = dialog.read(cx);
            (!dialog.authorized(cx)).then_some((*id, dialog.previous.clone()))
        })
        .collect();
    let state = &mut cx.global_mut::<Host>().ui;
    for plugin in revoked {
        state.invocations.remove(&plugin);
    }
    for (id, _) in &dialogs {
        state.open.remove(id);
    }
    for (id, previous) in dialogs {
        let owner = gpui::WindowHandle::<Workspace>::new(id);
        let _ = owner.update(cx, |_, window, cx| {
            if let Some(previous) = previous {
                window.focus(&previous, cx);
            }
            cx.notify();
        });
    }
}

pub(super) fn window_closed(window: WindowId, cx: &mut App) {
    let state = &mut cx.global_mut::<Host>().ui;
    state
        .invocations
        .retain(|_, item| item.owner.is_none_or(|owner| owner.window_id() != window));
    if let Some(dialog) = state.open.remove(&window) {
        dialog.update(cx, |dialog, cx| dialog.reply(false, cx));
    }
}

struct TextField {
    input: Entity<TextInput>,
    max: usize,
    _subscription: Subscription,
}

impl TextField {
    fn render(&self, valid: bool, window: &Window, cx: &App) -> impl IntoElement {
        let focused = self.input.read(cx).focus_handle(cx).is_focused(window);
        div()
            .flex()
            .flex_col()
            .gap(theme::s_4())
            .child(
                div()
                    .id("plugin-text-field")
                    .debug_selector(|| "plugin-text-field".to_owned())
                    .border_1()
                    .border_color(if focused {
                        theme::signal()
                    } else {
                        theme::line_strong()
                    })
                    .rounded(theme::r_8())
                    .bg(theme::wash())
                    .h(theme::h_ctl())
                    .px(theme::s_8())
                    .flex()
                    .items_center()
                    .child(self.input.clone()),
            )
            .when(!valid, |field| {
                field.child(
                    div()
                        .text_color(theme::danger())
                        .text_size(theme::fs_12())
                        .child(t!("plugins.text_invalid", max = self.max).into_owned()),
                )
            })
    }
}

pub(crate) struct Dialog {
    reply: Reply,
    title: SharedString,
    body: SharedString,
    label: SharedString,
    danger: bool,
    field: Option<TextField>,
    focus: FocusHandle,
    cancel: FocusHandle,
    confirm: FocusHandle,
    previous: Option<FocusHandle>,
}

impl Dialog {
    fn permission(&self) -> Permission {
        if self.field.is_some() {
            Permission::PromptText
        } else {
            Permission::ShowConfirmation
        }
    }

    fn authorized(&self, cx: &App) -> bool {
        match &self.reply {
            Reply::Plugin { id, .. } => permissions::allowed(id, self.permission(), cx),
            Reply::Enable { .. } | Reply::Restart => true,
        }
    }

    fn reply(&self, confirmed: bool, cx: &mut App) {
        let (id, request) = match &self.reply {
            Reply::Plugin { id, request, .. } => (id, request.clone()),
            Reply::Enable { review, owner } => {
                if confirmed && settings_page::confirm_enable(review, cx) {
                    let owner = *owner;
                    cx.defer(move |cx| prompt_restart(owner, cx));
                }
                return;
            }
            Reply::Restart => {
                if confirmed {
                    cx.defer(settings_page::restart);
                }
                return;
            }
        };
        if !self.authorized(cx) {
            return;
        }
        let result = if let Some(field) = &self.field {
            json!({ "text": confirmed.then(|| field.input.read(cx).committed_text()) })
        } else {
            json!({ "confirmed": confirmed })
        };
        let reply = json!({ "id": request.number, "result": result });
        let follow_up = if confirmed {
            super::delivery::FollowUp::Confirmed
        } else {
            super::delivery::FollowUp::None
        };
        super::services::send_reply(
            id,
            request,
            iris_plugin_api::RESPONSE,
            reply.to_string().as_bytes(),
            follow_up,
            cx,
        );
    }

    fn finish(&self, confirmed: bool, window: &mut Window, cx: &mut Context<Self>) {
        if confirmed && !self.input_valid(cx) {
            return;
        }
        let id = window.window_handle().window_id();
        let entity = cx.entity();
        let state = &mut cx.global_mut::<Host>().ui;
        if state.open.get(&id) != Some(&entity) {
            return;
        }
        state.open.remove(&id);
        if let Some(previous) = &self.previous {
            window.focus(previous, cx);
        }
        window.refresh();
        self.reply(confirmed, cx);
    }

    fn input_valid(&self, cx: &App) -> bool {
        self.field
            .as_ref()
            .is_none_or(|field| valid_text(field.input.read(cx).text(), field.max, false))
    }

    fn input_event(
        &mut self,
        _: &Entity<TextInput>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Confirm => self.finish(true, window, cx),
            InputEvent::Cancel => self.finish(false, window, cx),
            InputEvent::Changed => cx.notify(),
        }
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let input = self
            .field
            .as_ref()
            .map(|field| field.input.read(cx).focus_handle(cx));
        let editing = input.as_ref().is_some_and(|focus| focus.is_focused(window));
        if editing && event.keystroke.key != "tab" {
            return;
        }
        let confirm = self.confirm.is_focused(window);
        if !event.is_held {
            match event.keystroke.key.as_str() {
                "escape" => self.finish(false, window, cx),
                "enter" | "space" if event.keystroke.modifiers == gpui::Modifiers::none() => {
                    self.finish(confirm, window, cx);
                }
                "tab" if input.is_some() => {
                    let shift = event.keystroke.modifiers.shift;
                    let focus = match (editing, confirm, shift) {
                        (true, _, false) | (false, false, true) => &self.confirm,
                        (true, _, true) | (false, true, false) => &self.cancel,
                        _ => input.as_ref().unwrap_or(&self.cancel),
                    };
                    window.focus(focus, cx);
                    cx.notify();
                }
                "tab" | "left" | "right" => {
                    window.focus(if confirm { &self.cancel } else { &self.confirm }, cx);
                    cx.notify();
                }
                _ => {}
            }
        }
        window.prevent_default();
        cx.stop_propagation();
    }
}

impl Render for Dialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        let (source, selector) = match &self.reply {
            Reply::Plugin { id, .. } => (
                t!("plugins.confirmation_from", id = id.as_str()).into_owned(),
                "plugin-confirmation",
            ),
            Reply::Enable { review, .. } => (review.id.clone(), "plugin-enable-review"),
            Reply::Restart => (String::new(), "plugin-restart-prompt"),
        };
        let cancel_label = if matches!(self.reply, Reply::Restart) {
            t!("plugins.restart_later")
        } else {
            t!("confirm.cancel")
        };
        let cancel = Button::new("plugin-confirm-cancel", cancel_label.into_owned())
            .track_focus(&self.cancel)
            .on_click(cx.listener(|this, _, window, cx| this.finish(false, window, cx)));
        let valid = self.input_valid(cx);
        let confirm = Button::new("plugin-confirm-ok", self.label.clone())
            .track_focus(&self.confirm)
            .disabled(!valid)
            .on_click(cx.listener(|this, _, window, cx| this.finish(true, window, cx)));
        let panel = HostDialog::new("plugin-confirmation", self.title.clone())
            .viewport(viewport)
            .alert(self.field.is_none())
            .debug_selector(move || selector.to_owned())
            .aria_description(format!("{source}\n{}", self.body))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .on_dismiss(cx.listener(|this, _, w, cx| this.finish(false, w, cx)))
            .when(!source.is_empty(), |panel| {
                panel.child(
                    div()
                        .text_size(theme::fs_12())
                        .text_color(theme::text_muted())
                        .truncate()
                        .child(source),
                )
            })
            .child(
                div()
                    .id("plugin-confirm-body")
                    .text_color(theme::text_muted())
                    .max_h(viewport.height * 0.4)
                    .overflow_y_scroll()
                    .child(self.body.clone()),
            )
            .children(
                self.field
                    .as_ref()
                    .map(|field| field.render(valid, window, cx)),
            )
            .buttons(DialogButtons::new(cancel, confirm).danger(self.danger));
        deferred(anchored().position(point(px(0.), px(0.))).child(panel)).with_priority(3)
    }
}

#[cfg(test)]
mod tests {
    use super::plain_text;

    #[test]
    fn plugin_confirmation_text_is_bounded_and_plain() {
        assert!(plain_text("写入\n选中文件", 7, true).is_some());
        assert!(plain_text("打开\n设置", 80, false).is_none());
        assert!(plain_text("   ", 80, false).is_none());
        assert!(plain_text("short\u{202e}title", 80, false).is_none());
        assert!(plain_text("保存", 1, false).is_none());
    }
}
