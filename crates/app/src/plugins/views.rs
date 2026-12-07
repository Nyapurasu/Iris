//! Declarative workspace panels. Plugins supply content, and Iris owns the view.

use crate::plugins::delivery::RequestId;
use gpui::{AnyElement, App, SharedString, WindowHandle, div, prelude::*};
pub(crate) use iris_plugin_api::request::view::Placement;
use iris_plugin_api::request::view::{Content, Handle, Open, Row, Update};
use serde_json::{Value, json};

use super::{
    Host,
    permissions::{self, Permission},
    send_command,
    services::{respond, respond_error},
    ui,
};
use crate::theme;
use crate::workspace::{Workspace, settings_panel::text_button};

const MAX_ROWS: usize = 40;

#[derive(Eq, PartialEq)]
pub(crate) struct Panel {
    pub(crate) plugin: String,
    pub(crate) id: u64,
    pub(crate) title: SharedString,
    rows: Vec<Row>,
}

impl Panel {
    fn from_request(
        plugin: &str,
        id: u64,
        content: Content,
        cx: &App,
    ) -> Result<Self, &'static str> {
        let mut rows = content.rows;
        let title = ui::plain_text(&content.title, 80, false).ok_or("invalid_plugin_view")?;
        let commands = &cx
            .global::<Host>()
            .loaded
            .get(plugin)
            .ok_or("permission_denied")?
            .commands;
        if rows.len() > MAX_ROWS {
            return Err("invalid_plugin_view");
        }
        for row in &mut rows {
            match row {
                Row::Text { text } => {
                    *text = ui::plain_text(text, 600, true)
                        .ok_or("invalid_plugin_view")?
                        .to_string();
                }
                Row::Button { label, command } => {
                    if !commands.contains(command) {
                        return Err("unknown_view_command");
                    }
                    *label = ui::plain_text(label, 48, false)
                        .ok_or("invalid_plugin_view")?
                        .to_string();
                }
            }
        }
        Ok(Self {
            plugin: plugin.to_owned(),
            id,
            title,
            rows,
        })
    }

    pub(crate) fn rows(&self) -> impl Iterator<Item = AnyElement> + '_ {
        self.rows.iter().enumerate().map(|(row_id, row)| {
            let element = match row {
                Row::Text { text } => div().text_color(theme::text_muted()).child(text.clone())
                    .into_any_element(),
                Row::Button { label, command } => {
                    let plugin = self.plugin.clone();
                    let view = self.id;
                    let command = command.clone();
                    text_button("plugin-view-command", label, move |_, window, cx| {
                        if allowed(&plugin, cx) {
                            send_command(
                                &plugin,
                                json!({"id":command, "source":"view", "view_id":view, "window_id":window.window_handle().window_id().as_u64()}),
                                Some(window.window_handle()),
                                cx,
                            );
                        }
                    })
                }
            };
            div().id(("plugin-view-row", row_id)).child(element).into_any_element()
        })
    }
}

pub(super) fn open(plugin: &str, id: RequestId, request: Open, cx: &mut App) {
    let result = (|| {
        let owner = ui::claim(plugin, request.invocation, cx)?;
        let panel = Panel::from_request(plugin, request.invocation, request.content, cx)?;
        owner
            .update(cx, |workspace, window, cx| {
                workspace.open_plugin_view(panel, request.placement, window, cx)
            })
            .map_err(|_window_error| "window_unavailable")??;
        Ok(json!({"window_id":owner.window_id().as_u64(), "view_id":request.invocation}))
    })();
    answer(plugin, id, result, cx);
}

pub(super) fn update(plugin: &str, id: RequestId, request: Update, cx: &mut App) {
    let result = (|| {
        let owner = window(request.handle, cx)?;
        let panel = Panel::from_request(plugin, request.handle.view_id, request.content, cx)?;
        let updated = owner
            .update(cx, |workspace, _, cx| {
                workspace.update_plugin_view(panel, cx)
            })
            .map_err(|_window_error| "window_unavailable")?;
        updated
            .then(|| json!({"updated":true}))
            .ok_or("view_not_found")
    })();
    answer(plugin, id, result, cx);
}

pub(super) fn close(plugin: &str, id: RequestId, request: Handle, cx: &mut App) {
    let result = (|| {
        let owner = window(request, cx)?;
        let closed = owner
            .update(cx, |workspace, window, cx| {
                workspace.close_plugin_view(plugin, request.view_id, window, cx)
            })
            .map_err(|_window_error| "window_unavailable")?;
        closed
            .then(|| json!({"closed":true}))
            .ok_or("view_not_found")
    })();
    answer(plugin, id, result, cx);
}

fn window(handle: Handle, cx: &App) -> Result<WindowHandle<Workspace>, &'static str> {
    cx.windows()
        .into_iter()
        .find(|window| window.window_id().as_u64() == handle.window_id)
        .and_then(|window| window.downcast::<Workspace>())
        .ok_or("window_unavailable")
}

fn answer(plugin: &str, id: RequestId, result: Result<Value, &'static str>, cx: &App) {
    match result {
        Ok(value) => respond(plugin, id, value, cx),
        Err(error) => respond_error(plugin, id, error, cx),
    }
}

pub(crate) fn allowed(plugin: &str, cx: &App) -> bool {
    permissions::allowed(plugin, Permission::PluginViews, cx)
}

pub(super) fn settings_changed(cx: &mut App) {
    let possibly_revoked = cx.global::<Host>().loaded.iter().any(|(id, plugin)| {
        plugin.requested.contains(&Permission::PluginViews) && !allowed(id, cx)
    });
    if !possibly_revoked {
        return;
    }
    for owner in cx
        .windows()
        .into_iter()
        .filter_map(|window| window.downcast::<Workspace>())
    {
        let _ = owner.update(cx, Workspace::revoke_plugin_views);
    }
}
