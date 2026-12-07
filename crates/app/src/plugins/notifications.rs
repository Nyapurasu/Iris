//! Bounded, non-modal notices drawn with Iris's regular toast.

use crate::plugins::delivery::RequestId;
use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

use gpui::{AnyElement, App, ClickEvent, Task, Window, WindowId, div, prelude::*};
use iris_plugin_api::request::notice::Request;
use rust_i18n::t;
use serde_json::json;

use super::{
    Host,
    permissions::{self, Permission},
    services::{respond, respond_error},
    ui::plain_text,
};
use crate::theme;

const VISIBLE_FOR: Duration = Duration::from_secs(5);
const MIN_INTERVAL: Duration = Duration::from_secs(10);

#[derive(Default)]
pub(super) struct Notices {
    next: u64,
    displayed: HashMap<WindowId, Notice>,
    last: BTreeMap<String, Instant>,
}

struct Notice {
    id: u64,
    plugin: String,
    message: String,
    _timer: Task<()>,
}

pub(super) fn request(plugin: &str, id: RequestId, request: Request, cx: &mut App) {
    match show(plugin, &request.message, cx) {
        Ok(()) => respond(plugin, id, json!({ "accepted": true }), cx),
        Err(error) => respond_error(plugin, id, error, cx),
    }
}

fn show(plugin: &str, message: &str, cx: &mut App) -> Result<(), &'static str> {
    let message = plain_text(message, 180, false).ok_or("invalid_notification")?;
    let window = crate::app_windows::last_window(cx)
        .ok_or("window_unavailable")?
        .window_id();
    let now = cx.background_executor().now();
    let state = &mut cx.global_mut::<Host>().notices;
    if state
        .last
        .get(plugin)
        .is_some_and(|last| now.duration_since(*last) < MIN_INTERVAL)
    {
        return Err("notification_rate_limited");
    }
    if state.displayed.contains_key(&window) {
        return Err("notification_busy");
    }
    state.next = state.next.checked_add(1).ok_or("notification_busy")?;
    let id = state.next;
    let timer = cx.background_executor().timer(VISIBLE_FOR);
    let task = cx.spawn(async move |cx| {
        timer.await;
        cx.update(|cx| dismiss(window, id, cx));
    });
    let state = &mut cx.global_mut::<Host>().notices;
    state.last.insert(plugin.to_owned(), now);
    state.displayed.insert(
        window,
        Notice {
            id,
            plugin: plugin.to_owned(),
            message: message.to_string(),
            _timer: task,
        },
    );
    cx.refresh_windows();
    Ok(())
}

fn dismiss(window: WindowId, id: u64, cx: &mut App) {
    let state = &mut cx.global_mut::<Host>().notices;
    if state
        .displayed
        .get(&window)
        .is_some_and(|notice| notice.id == id)
    {
        state.displayed.remove(&window);
        cx.refresh_windows();
    }
}

pub(super) fn window_closed(window: WindowId, cx: &mut App) {
    cx.global_mut::<Host>().notices.displayed.remove(&window);
}

pub(super) fn settings_changed(cx: &mut App) {
    let state = &cx.global::<Host>().notices;
    let revoked: Vec<_> = state
        .last
        .keys()
        .filter(|plugin| !permissions::allowed(plugin, Permission::ShowNotification, cx))
        .cloned()
        .collect();
    if revoked.is_empty() {
        return;
    }
    let state = &mut cx.global_mut::<Host>().notices;
    for plugin in &revoked {
        state.last.remove(plugin);
    }
    let before = state.displayed.len();
    state
        .displayed
        .retain(|_, notice| !revoked.contains(&notice.plugin));
    if before != state.displayed.len() {
        cx.refresh_windows();
    }
}

pub(crate) fn render(window: &Window, cx: &App) -> Option<AnyElement> {
    let window_id = window.window_handle().window_id();
    let notice = cx.try_global::<Host>()?.notices.displayed.get(&window_id)?;
    let id = notice.id;
    let text = t!(
        "plugins.notification_from",
        id = notice.plugin.as_str(),
        message = notice.message.as_str()
    );
    Some(
        div()
            .id("plugin-notification")
            .debug_selector(|| "plugin-notification".to_owned())
            .absolute()
            .top(theme::h_bar() + theme::s_16())
            .right(theme::s_16())
            .w(theme::scaled_px(360.)
                .min((window.viewport_size().width - theme::s_32()).max(gpui::px(0.))))
            .child(crate::explorer::plugin_notification_toast(
                text.into_owned(),
                move |_: &ClickEvent, _, cx| {
                    dismiss(window_id, id, cx);
                },
            ))
            .into_any_element(),
    )
}
