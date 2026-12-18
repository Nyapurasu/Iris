use std::time::UNIX_EPOCH;

use gpui::{App, Task};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::global_search::{Found, GlobalSearch};
use crate::settings::GlobalSettings;

use super::{
    Host, desktop, file_operations,
    file_operations::transform,
    index_picker,
    limits::{self, Deadline},
    mailbox::Message,
    media_requests, notifications,
    permissions::{self, Permission},
    popup, previews, ui, views, workspace_state,
};

use super::delivery::{FollowUp, RequestId};
use iris_plugin_api::request::{self as wire, Operation, SearchQuery};

#[derive(Deserialize)]
pub(super) struct Request {
    #[serde(flatten)]
    wire: wire::Request,
    #[serde(skip)]
    pub(super) reply: Option<RequestId>,
    #[serde(skip)]
    superseded: bool,
}

impl Request {
    pub(super) fn is_transform(&self) -> bool {
        matches!(
            self.wire.operation,
            Operation::FileTransform { .. } | Operation::FileTransformClose { .. }
        )
    }

    pub(super) fn number(&self) -> u64 {
        self.wire.id
    }

    pub(super) fn supersede_with(&mut self, next: &Self) {
        if !self.wire.replace_pending
            || !next.wire.replace_pending
            || !RequestId::same_session(self.reply.as_ref(), next.reply.as_ref())
        {
            return;
        }
        self.superseded = match (&self.wire.operation, &next.wire.operation) {
            (Operation::Search(_), Operation::Search(_)) => true,
            (Operation::UpdateView(a), Operation::UpdateView(b)) => a.same_view(b),
            (Operation::UpdatePopup(a), Operation::UpdatePopup(b)) => a.replaces(b),
            _ => false,
        };
    }

    pub(super) const fn is_cleanup(&self) -> bool {
        matches!(
            self.wire.operation,
            Operation::CancelSearch { .. }
                | Operation::PreviewClose { .. }
                | Operation::WorkspaceUnsubscribe
                | Operation::CloseView(_)
                | Operation::ClosePopup(_)
                | Operation::FileTransformClose { .. }
        )
    }

    fn expires_in_queue(&self) -> bool {
        matches!(
            self.wire.operation,
            Operation::Search(_)
                | Operation::Media(_)
                | Operation::PreviewSet { path: Some(_), .. }
        )
    }
}

pub(super) struct Search {
    id: RequestId,
    _task: Task<()>,
}

fn capabilities(plugin: &str, cx: &App) -> Value {
    let runtime = cx.global::<Host>().loaded[plugin].kind;
    let supported = wire::OperationName::ALL
        .iter()
        .copied()
        .filter(|op| op.access().supported(runtime));
    let granted: Vec<_> = supported
        .clone()
        .filter(|op| op.access().granted(|p| permissions::allowed(plugin, p, cx)))
        .collect();
    json!({"operations": supported.collect::<Vec<_>>(), "granted_operations": granted, "request_options": ["replace_pending"]})
}

pub(super) fn preferences(cx: &App) -> Value {
    let settings = &cx.global::<GlobalSettings>().0.read(cx).settings;
    let dark = crate::workspace::resolved_dark(settings.theme, cx.window_appearance());
    let accent =
        crate::workspace::chosen_accent(settings.accent).unwrap_or(crate::theme::IRIS_ACCENT);
    json!({
        "dark": dark,
        "language": rust_i18n::locale().to_string(),
        "font": settings.font,
        "ui_scale": settings.ui_scale,
        "open_folders_in_iris": settings.open_folders_in_iris,
        "open_folders_in_arke": settings.open_folders_in_iris,
        "appearance": {
            "theme": settings.theme,
            "material": settings.material,
            "effective_material": crate::workspace::effective_material(settings.material),
            "accent": format!("#{:06x}", accent & 0xFF_FF_FF),
            "density": settings.density,
        },
    })
}

pub(super) fn index_status(cx: &App) -> &'static str {
    GlobalSearch::global(cx).map_or("disabled", |index| {
        let index = index.read(cx);
        if !index.enabled() {
            "disabled"
        } else if index.total_count().is_none() {
            "building"
        } else {
            "ready"
        }
    })
}

#[expect(
    clippy::too_many_lines,
    reason = "keep versioned operation dispatch alongside its access checks"
)]
pub(super) fn handle(message: Message, cx: &mut App) {
    let plugin = &message.plugin;
    if message.request.reply.as_ref().is_some_and(|id| !id.live())
        || !permissions::active(plugin, cx)
    {
        return;
    }
    let id = message
        .request
        .reply
        .clone()
        .unwrap_or_else(|| RequestId::unscoped(message.request.number()));
    let access = message.request.wire.operation.name().access();
    if !access.granted(|p| permissions::allowed(plugin, p, cx)) {
        respond_error(plugin, id, "permission_denied", cx);
        return;
    }
    if message.request.superseded {
        respond_error(plugin, id, "superseded", cx);
        return;
    }
    if message.request.expires_in_queue() && message.arrived.elapsed() >= limits::INTERACTIVE_QUEUE
    {
        respond_error(plugin, id, "deadline_exceeded", cx);
        return;
    }
    match message.request.wire.operation {
        Operation::Capabilities => {
            respond(plugin, id, capabilities(plugin, cx), cx);
        }
        Operation::UiDispatch => respond(plugin, id, Value::Null, cx),
        Operation::Preferences => respond(plugin, id, preferences(cx), cx),
        Operation::IndexStatus => respond(plugin, id, json!({ "status": index_status(cx) }), cx),
        Operation::IndexEnable => {
            if GlobalSearch::global(cx).is_some() {
                GlobalSearch::enable(cx);
                respond(plugin, id, json!({ "accepted": true }), cx);
            } else {
                respond_error(plugin, id, "index_unavailable", cx);
            }
        }
        Operation::OpenSearchSettings => {
            if open_search_settings(cx) {
                respond(plugin, id, json!({ "opened": true }), cx);
            } else {
                respond_error(plugin, id, "window_unavailable", cx);
            }
        }
        Operation::Search(query) => search(
            plugin,
            id,
            query,
            Deadline::after(message.arrived, limits::SEARCH_TIMEOUT),
            cx,
        ),
        Operation::CancelSearch { request_id } => {
            let searches = &mut cx.global_mut::<Host>().searches;
            let cancelled = searches
                .get(plugin)
                .is_some_and(|search| search.id.number == request_id);
            if cancelled {
                searches.remove(plugin);
            }
            respond(plugin, id, json!({ "cancelled": cancelled }), cx);
        }
        Operation::Media(request) => media_requests::request(
            plugin,
            id,
            request,
            Deadline::after(message.arrived, limits::MEDIA_TIMEOUT),
            cx,
        ),
        Operation::PreviewAttach { parent_hwnd } => previews::attach(plugin, id, &parent_hwnd, cx),
        Operation::PreviewSet { preview_id, path } => {
            previews::select(plugin, id, preview_id, path, cx);
        }
        Operation::PreviewResize { preview_id } => previews::resize(plugin, id, preview_id, cx),
        Operation::PreviewClose { preview_id } => previews::close(plugin, id, preview_id, cx),
        Operation::WorkspaceState => respond(plugin, id, workspace_state::read(plugin, cx), cx),
        Operation::WorkspaceSubscribe => workspace_state::subscribe(plugin, id, cx),
        Operation::WorkspaceUnsubscribe => {
            let unsubscribed = cx.global_mut::<Host>().workspace.remove(plugin);
            respond(plugin, id, json!({ "unsubscribed": unsubscribed }), cx);
        }
        Operation::RunFileCommand {
            invocation,
            operation_id,
            new_name,
            new_names,
        } => {
            file_operations::request(
                plugin,
                id,
                invocation,
                operation_id,
                new_name,
                new_names,
                cx,
            );
        }
        Operation::FileOperationStatus { operation_id } => {
            file_operations::status(plugin, id, operation_id, cx);
        }
        Operation::FileTransformBegin { invocation } => {
            transform::begin(plugin, id, invocation, cx);
        }
        Operation::FileTransform { session, command } => {
            transform::request(plugin, id, session, command, cx);
        }
        Operation::FileTransformClose { session } => transform::close(plugin, id, session, cx),
        Operation::ShowConfirmation(request) => ui::confirm(plugin, id, request, cx),
        Operation::PromptText(request) => ui::prompt_text(plugin, id, request, cx),
        Operation::RenameFormPreview(preview) => {
            if super::settings_page::receive_rename_preview(plugin, preview, cx) {
                respond(plugin, id, json!({"accepted": true}), cx);
            } else {
                respond_error(plugin, id, "stale_or_invalid_rename_preview", cx);
            }
        }
        Operation::ShowNotification(request) => notifications::request(plugin, id, request, cx),
        Operation::OpenView(request) => views::open(plugin, id, request, cx),
        Operation::UpdateView(request) => views::update(plugin, id, request, cx),
        Operation::CloseView(request) => views::close(plugin, id, request, cx),
        Operation::OpenIndexPicker(request) => index_picker::open(plugin, id, request, cx),
        Operation::Applications => desktop::applications(plugin, id, cx),
        Operation::Displays => respond(plugin, id, popup::display_info(cx), cx),
        Operation::OpenPopup(request) => popup::open(plugin, id, request, cx),
        Operation::UpdatePopup(request) => popup::update(plugin, id, request, cx),
        Operation::ClosePopup(request) => popup::close(plugin, id, request, cx),
        Operation::GetState => respond(plugin, id, plugin_state(plugin, cx), cx),
        Operation::SetState { state } => set_state(plugin, id, state, cx),
    }
}

pub(super) fn open_search_settings(cx: &mut App) -> bool {
    let window = crate::app_windows::last_window(cx).or_else(|| {
        let services = cx.global::<Host>().services.clone()?;
        if crate::open_explorer(cx, &services, None, None, std::time::Instant::now()) {
            crate::app_windows::last_window(cx)
        } else {
            None
        }
    });
    let Some(window) = window else { return false };
    let opened = window
        .update(cx, |workspace, window, cx| {
            workspace.open_plugin_search_settings(window, cx);
            crate::app_windows::bring_to_front(window, None);
        })
        .is_ok();
    if opened {
        cx.activate(true);
    }
    opened
}

fn search(
    plugin: &str,
    id: RequestId,
    SearchQuery {
        query,
        limit,
        similar,
        use_history,
    }: SearchQuery,
    deadline: Deadline,
    cx: &mut App,
) {
    if let Some(previous) = cx.global_mut::<Host>().searches.remove(plugin) {
        respond_error(plugin, previous.id, "superseded", cx);
    }
    if !(1..=1024).contains(&limit) || query.trim().is_empty() || query.len() > 4096 {
        respond_error(plugin, id, "invalid_search", cx);
        return;
    }
    GlobalSearch::ensure_query_index(cx);
    let status = index_status(cx);
    if status != "ready" {
        respond(plugin, id, json!({ "status": status }), cx);
        return;
    }
    let task = GlobalSearch::global(cx).and_then(|index| {
        let index = index.read(cx);
        if use_history.unwrap_or(true) {
            index.search(query, limit, similar, cx)
        } else {
            index.search_with_history(query, limit, similar, None, cx)
        }
    });
    let Some(task) = task else {
        respond(plugin, id, json!({ "status": "building" }), cx);
        return;
    };
    let owner = plugin.to_owned();
    let number = id.number;
    let pending_id = id.clone();
    let task = cx.spawn(async move |cx| {
        let executor = cx.background_executor();
        let data = limits::before_timeout(
            async {
                executor
                    .spawn(async move { results(number, task.await, limit) })
                    .await
            },
            executor.timer(deadline.remaining(std::time::Instant::now())),
        )
        .await;
        cx.update(|cx| {
            let searches = &mut cx.global_mut::<Host>().searches;
            if searches
                .get(&owner)
                .is_some_and(|search| search.id.number == number)
            {
                if !permissions::allowed(&owner, Permission::Search, cx) {
                    respond_error(&owner, id, "permission_denied", cx);
                } else if let Some(data) = data {
                    send_reply(
                        &owner,
                        id,
                        iris_plugin_api::RESPONSE,
                        &data,
                        FollowUp::None,
                        cx,
                    );
                } else {
                    respond_error(&owner, id, "deadline_exceeded", cx);
                }
                cx.global_mut::<Host>().searches.remove(&owner);
            }
        });
    });
    cx.global_mut::<Host>().searches.insert(
        plugin.to_owned(),
        Search {
            id: pending_id,
            _task: task,
        },
    );
}

fn results(id: u64, found: Found, limit: usize) -> Vec<u8> {
    // Keep space for both array delimiters and the response envelope.
    const PAGE_BYTES: usize = 256 * 1024;
    fn append_hits(buffer: &mut Vec<u8>, hits: Vec<iris_core::index::IndexHit>) -> bool {
        buffer.push(b'[');
        let mut truncated = false;
        for (index, hit) in hits.into_iter().enumerate() {
            let before = buffer.len();
            if index != 0 {
                buffer.push(b',');
            }
            let modified = hit
                .modified
                .map(|time| match time.duration_since(UNIX_EPOCH) {
                    Ok(duration) => duration.as_secs_f64(),
                    Err(error) => -error.duration().as_secs_f64(),
                });
            let record = json!({
                    "path": hit.path.to_string_lossy(),
                    "directory": hit.is_dir,
                    "size": hit.size,
                    "modified_unix_seconds": modified,
                    "attributes": hit.attributes(),
            });
            if serde_json::to_writer(&mut *buffer, &record).is_err()
                || buffer.len() > PAGE_BYTES - 96
            {
                buffer.truncate(before);
                truncated = true;
                break;
            }
        }
        buffer.push(b']');
        truncated
    }

    let may_have_more = found.exact.len() >= limit
        || found
            .similar
            .as_ref()
            .is_some_and(|hits| hits.len() >= limit);
    let mut buffer = format!(r#"{{"id":{id},"result":{{"status":"ready","exact":"#).into_bytes();
    let exact_truncated = append_hits(&mut buffer, found.exact);
    buffer.extend_from_slice(br#","similar":"#);
    let similar_truncated = if let Some(hits) = found.similar {
        append_hits(&mut buffer, hits)
    } else {
        buffer.extend_from_slice(b"null");
        false
    };
    buffer.extend_from_slice(if may_have_more || exact_truncated || similar_truncated {
        br#","may_have_more":true}}"#
    } else {
        br#","may_have_more":false}}"#
    });
    buffer
}

fn plugin_state(plugin: &str, cx: &App) -> Value {
    let store = cx.global::<GlobalSettings>().0.read(cx);
    store
        .settings
        .plugins
        .entries
        .get(plugin)
        .and_then(|entry| entry.settings.get(".data"))
        .cloned()
        .unwrap_or(Value::Null)
}

fn set_state(plugin: &str, id: RequestId, state: Value, cx: &mut App) {
    if (!state.is_object() && !state.is_null()) || state.to_string().len() > 48 * 1024 {
        respond_error(plugin, id, "invalid_plugin_state", cx);
        return;
    }
    crate::workspace::settings_panel::set(cx, |settings| {
        let options = &mut settings
            .plugins
            .entries
            .entry(plugin.to_owned())
            .or_default()
            .settings;
        if state.is_null() {
            options.remove(".data");
        } else {
            options.insert(".data".into(), state);
        }
    });
    respond(plugin, id, json!({"saved": true}), cx);
}

pub(super) fn respond(plugin: &str, id: RequestId, data: Value, cx: &App) {
    let reply = wire::Response {
        id: id.number,
        outcome: wire::Outcome::Success { result: data },
    };
    let Ok(bytes) = serde_json::to_vec(&reply) else {
        respond_error(plugin, id, "invalid_response", cx);
        return;
    };
    send_reply(
        plugin,
        id,
        iris_plugin_api::RESPONSE,
        &bytes,
        FollowUp::None,
        cx,
    );
}

pub(super) fn respond_error(plugin: &str, id: RequestId, error: &str, cx: &App) {
    let reply = wire::Response::<Value> {
        id: id.number,
        outcome: wire::Outcome::Failure {
            error: wire::ErrorCode(error.to_owned()),
        },
    };
    let Ok(bytes) = serde_json::to_vec(&reply) else {
        log::error!("Unable to encode plugin reply");
        return;
    };
    send_reply(
        plugin,
        id,
        iris_plugin_api::RESPONSE,
        &bytes,
        FollowUp::None,
        cx,
    );
}

pub(super) fn send_reply(
    plugin: &str,
    id: RequestId,
    event: u32,
    bytes: &[u8],
    follow_up: FollowUp,
    cx: &App,
) -> bool {
    permissions::active(plugin, cx)
        && id.live()
        && cx
            .global::<Host>()
            .loaded
            .get(plugin)
            .is_some_and(|loaded| loaded.reply(id, event, bytes, follow_up) == iris_plugin_api::OK)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn plugin_preferences_report_selected_and_effective_material(cx: &mut gpui::TestAppContext) {
        use crate::settings::{Accent, Material, SettingsStore, ThemeMode};

        cx.update(|cx| {
            let store = SettingsStore::init(None, cx);
            store.update(cx, |store, cx| {
                store.update(
                    |settings| {
                        settings.theme = ThemeMode::Dark;
                        settings.material = Material::Acrylic;
                        settings.accent = Accent::Color(0x12_34_56);
                    },
                    cx,
                );
            });
            let prefs = preferences(cx);
            assert_eq!(prefs["appearance"]["theme"], "dark");
            assert_eq!(prefs["appearance"]["material"], "acrylic");
            assert_eq!(prefs["appearance"]["accent"], "#123456");
            assert_eq!(
                prefs["appearance"]["effective_material"],
                if crate::theme::mica_available() {
                    "acrylic"
                } else {
                    "solid"
                }
            );
            store.update(cx, |store, cx| {
                store.update(|settings| settings.material = Material::Solid, cx);
            });
            let prefs = preferences(cx);
            assert_eq!(prefs["appearance"]["material"], "solid");
            assert_eq!(prefs["appearance"]["effective_material"], "solid");
        });
    }

    #[test]
    fn parses_version_one_search_request() {
        let request: Request = serde_json::from_value(json!({
            "id": 42, "op": "search", "query": "report", "limit": 16,
        }))
        .unwrap();
        assert_eq!(request.wire.id, 42);
        assert!(
            matches!(request.wire.operation, Operation::Search(SearchQuery { query, limit: 16, similar: false, .. }) if query == "report")
        );
    }

    #[test]
    fn only_opted_in_adjacent_requests_for_the_same_target_are_replaced() {
        let inbox = super::super::mailbox::Inbox::new();
        let sender = inbox.sender("example".into());
        let view = |id, window_id, replace_pending| {
            json!({
                "id": id, "op": "update_view", "window_id": window_id, "view_id": 7,
                "title": "Example", "rows": [], "replace_pending": replace_pending
            })
        };
        for request in [
            view(1, 1, false),
            view(2, 1, true),
            view(3, 2, true),
            view(4, 2, true),
        ] {
            assert_eq!(
                sender.submit(&serde_json::to_vec(&request).unwrap()),
                iris_plugin_api::OK
            );
        }
        for id in [1, 2] {
            let request = inbox.pop().unwrap().request;
            assert_eq!(request.wire.id, id);
            assert!(matches!(request.wire.operation, Operation::UpdateView(_)));
        }
        let replaced = inbox.pop().unwrap().request;
        assert_eq!(replaced.wire.id, 3);
        assert!(replaced.superseded);
        assert!(matches!(
            inbox.pop().unwrap().request.wire.operation,
            Operation::UpdateView(_)
        ));
        assert_eq!(
            sender.submit(br#"{"id":5,"op":"superseded","permission":"search"}"#),
            iris_plugin_api::INVALID
        );
    }

    #[test]
    fn parses_media_requests_through_the_version_one_envelope() {
        let request: Request = serde_json::from_value(json!({
            "id": 42, "op": "media", "kind": "icon",
            "target": {"kind": "shell", "name": "shell:RecycleBinFolder"}, "size": 32,
        }))
        .unwrap();
        assert_eq!(request.wire.id, 42);
        assert!(matches!(request.wire.operation, Operation::Media(_)));
    }

    #[gpui::test]
    fn plugin_index_enable_requires_persisted_permission(cx: &mut gpui::TestAppContext) {
        use std::sync::Arc;

        use crate::global_search::Roots;
        use crate::plugins::register_test_plugin;
        use crate::settings::SettingsStore;

        unsafe extern "C" fn entry(
            _: *const crate::plugins::test_native::TestHost,
            _: u32,
            _: *const u8,
            _: usize,
        ) -> i32 {
            iris_plugin_api::OK
        }

        // Enabling the setting wakes GPUI from the index worker thread.
        cx.executor().allow_parking();
        cx.update(|cx| {
            let store = SettingsStore::init(None, cx);
            store.update(cx, |s, cx| s.update(|s| s.global_search = false, cx));
            let fs = iris_core::fake::FakeFs::new();
            fs.insert_dir(r"C:\", vec![]);
            GlobalSearch::init(
                fs,
                Arc::new(crate::platform::SystemShell),
                Roots::Fixed(vec![r"C:\".into()]),
                None,
                cx,
            );
            let plugin = "org.arke.test";
            register_test_plugin(plugin, entry, &[Permission::EnableIndex], &[], cx);
            let enable = |cx: &mut App| {
                handle(
                    Message {
                        plugin: plugin.into(),
                        arrived: std::time::Instant::now(),
                        request: Request {
                            wire: wire::Request {
                                id: 1,
                                replace_pending: false,
                                operation: Operation::IndexEnable,
                            },
                            reply: None,
                            superseded: false,
                        },
                    },
                    cx,
                );
            };
            enable(cx);
            assert!(!store.read(cx).settings.global_search);
            register_test_plugin(
                plugin,
                entry,
                &[Permission::EnableIndex],
                &[Permission::EnableIndex],
                cx,
            );
            enable(cx);
            assert!(store.read(cx).settings.global_search);
        });
    }
}
