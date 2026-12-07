//! User-initiated transforms over bounded, session-scoped message streams.

use crate::plugins::delivery::RequestId;
use std::collections::BTreeMap;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use gpui::{App, AsyncApp, PathPromptOptions, WindowId};
use iris_plugin_api as api;
use iris_plugin_api::request::transform::Command;
use rust_i18n::t;
use serde_json::{Value, json};

use super::{Kind, Scope, allowed, journal, respond, respond_error};
use crate::plugins::{
    Host,
    limits::{Permit, before_timeout},
};
use crate::workspace::Workspace;

mod worker;

struct Reply(RequestId, Result<Value, &'static str>);

impl Reply {
    fn encode(self) -> (RequestId, Vec<u8>) {
        let Self(id, result) = self;
        let response = match result {
            Ok(result) => json!({"id": id.number, "result": result}),
            Err(error) => json!({"id": id.number, "error": error}),
        };
        (id, response.to_string().into_bytes())
    }
}

#[derive(Default)]
pub(in crate::plugins) struct Sessions {
    active: BTreeMap<String, Active>,
}

struct Active {
    session: u64,
    window: WindowId,
    requests: flume::Sender<(RequestId, Command)>,
    cancelled: Arc<AtomicBool>,
    _activity: Option<crate::plugins::delivery::Lease>,
    _picker: flume::Sender<()>,
    busy: bool,
}

impl Drop for Active {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

impl Sessions {
    pub(in crate::plugins) fn close_window(&mut self, window: WindowId) {
        self.active.retain(|_, active| active.window != window);
    }

    pub(in crate::plugins) fn close_plugin(&mut self, plugin: &str) {
        self.active.remove(plugin);
    }

    pub(in crate::plugins) fn clear(&mut self) {
        self.active.clear();
    }
}

pub(in crate::plugins) fn settings_changed(cx: &mut App) {
    let revoked: Vec<_> = cx
        .global::<Host>()
        .transforms
        .active
        .keys()
        .filter(|name| !allowed(name, Kind::Transform, cx))
        .cloned()
        .collect();
    let sessions = &mut cx.global_mut::<Host>().transforms;
    for name in revoked {
        sessions.close_plugin(&name);
    }
}

fn selected(scope: &Scope, cx: &App) -> bool {
    let Some(view) = scope.view.upgrade() else {
        return false;
    };
    scope
        .owner
        .downcast::<Workspace>()
        .and_then(|window| window.read(cx).ok())
        .and_then(|workspace| workspace.plugin_file_panes(&view, cx))
        .is_some_and(|(explorer, _)| explorer.plugin_files_selected(&scope.sources))
}

fn claim(plugin: &str, invocation: u64, cx: &mut App) -> Result<Scope, &'static str> {
    if !allowed(plugin, Kind::Transform, cx) {
        return Err("permission_denied");
    }
    let scope = cx
        .global::<Host>()
        .file_operations
        .pending
        .get(plugin)
        .filter(|scope| scope.id == invocation && scope.kind == Kind::Transform)
        .ok_or("invalid_transform_invocation")?;
    if scope.issued.elapsed() > super::INVOCATION_LIFETIME || !selected(scope, cx) {
        return Err("invalid_transform_invocation");
    }
    cx.global_mut::<Host>()
        .file_operations
        .pending
        .remove(plugin)
        .ok_or("invalid_transform_invocation")
}

pub(in crate::plugins) fn begin(plugin: &str, id: RequestId, invocation: u64, cx: &mut App) {
    if let Err(error) = start(plugin, id.clone(), invocation, cx) {
        respond_error(plugin, id, error, cx);
    }
}

fn start(plugin: &str, id: RequestId, invocation: u64, cx: &mut App) -> Result<(), &'static str> {
    let host = cx.global::<Host>();
    let root = host
        .file_operations
        .root
        .clone()
        .ok_or("file_journal_unavailable")?;
    let permit = host
        .file_operations
        .commits
        .try_reserve(&Arc::from(plugin), 1)
        .ok_or("transform_busy")?;
    let epoch = host.file_operations.epoch;
    let scope = claim(plugin, invocation, cx)?;
    let (send_request, requests) = flume::bounded(1);
    let (stop_prompt, prompt_cancelled) = flume::bounded::<()>(0);
    let cancelled = Arc::<AtomicBool>::default();
    let runtime_activity = crate::plugins::hold(plugin, cx);
    let active = Active {
        session: invocation,
        window: scope.owner.window_id(),
        requests: send_request,
        cancelled: Arc::clone(&cancelled),
        _activity: runtime_activity,
        _picker: stop_prompt,
        busy: true,
    };
    let host = cx.global_mut::<Host>();
    let owner = journal::Owner {
        plugin: plugin.to_owned(),
        package: host.loaded[plugin].package.clone(),
        kind: Kind::Transform,
    };
    host.transforms.active.insert(plugin.to_owned(), active);
    let prompt = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some(t!("plugins.transform_destination").into_owned().into()),
    });
    let plugin = plugin.to_owned();
    cx.spawn(async move |cx| {
        let choice = before_timeout(prompt, async {
            let _ = prompt_cancelled.recv_async().await;
        })
        .await;
        let destination = cx.update(|cx| {
            if !current(&plugin, invocation, cx) {
                return None;
            }
            if matches!(choice, Some(Ok(Ok(None)))) {
                finish(&plugin, invocation, cx);
                respond(&plugin, id.clone(), json!({"status": "cancelled"}), cx);
                return None;
            }
            let destination = match choice {
                Some(Ok(Ok(Some(paths)))) if paths.len() == 1 && selected(&scope, cx) => paths
                    .into_iter()
                    .next()
                    .filter(|path| super::drive_path(path)),
                _ => None,
            };
            if destination.is_none() {
                finish(&plugin, invocation, cx);
                respond_error(&plugin, id.clone(), "transform_destination_unavailable", cx);
            }
            destination
        });
        let Some(destination) = destination else {
            return;
        };
        let init = worker::Init {
            session: invocation,
            owner,
            epoch,
            root,
            paths: scope.sources,
            destination,
            cancelled,
        };
        supervise(id, init, permit, requests, cx).await;
    })
    .detach();
    Ok(())
}

async fn supervise(
    id: RequestId,
    init: worker::Init,
    permit: Permit,
    requests: flume::Receiver<(RequestId, Command)>,
    cx: &mut AsyncApp,
) {
    let plugin = init.owner.plugin.clone();
    let invocation = init.session;
    let (replies, receive) = flume::bounded(1);
    let worker_id = id.clone();
    if let Err(error) = std::thread::Builder::new()
        .name("plugin-transform".into())
        .spawn(move || {
            let _permit = permit;
            worker::run(worker_id, init, &requests, &replies);
        })
    {
        log::warn!("Cannot start plugin transform worker: {error}");
        cx.update(|cx| {
            finish(&plugin, invocation, cx);
            respond_error(&plugin, id, "transform_unavailable", cx);
        });
        return;
    }
    while let Ok((id, reply)) = receive.recv_async().await {
        let delivered = cx.update(|cx| {
            if !current(&plugin, invocation, cx) {
                return false;
            }
            if let Some(active) = cx.global_mut::<Host>().transforms.active.get_mut(&plugin) {
                active.busy = false;
            }
            crate::plugins::services::send_reply(
                &plugin,
                id,
                api::RESPONSE,
                &reply,
                crate::plugins::delivery::FollowUp::Transform,
                cx,
            )
        });
        if !delivered {
            break;
        }
    }
    cx.update(|cx| finish(&plugin, invocation, cx));
}

pub(in crate::plugins) fn request(
    plugin: &str,
    id: RequestId,
    session: u64,
    command: Command,
    cx: &mut App,
) {
    if !current(plugin, session, cx) {
        respond_error(plugin, id, "invalid_transform_session", cx);
        return;
    }
    let Some(active) = cx.global_mut::<Host>().transforms.active.get_mut(plugin) else {
        return;
    };
    if active.busy || active.requests.try_send((id.clone(), command)).is_err() {
        respond_error(plugin, id, "transform_busy", cx);
    } else {
        active.busy = true;
    }
}

pub(in crate::plugins) fn close(plugin: &str, id: RequestId, session: u64, cx: &mut App) {
    if current(plugin, session, cx) {
        finish(plugin, session, cx);
        respond(plugin, id, json!({"closing": true}), cx);
    } else {
        respond_error(plugin, id, "invalid_transform_session", cx);
    }
}

fn current(plugin: &str, session: u64, cx: &App) -> bool {
    allowed(plugin, Kind::Transform, cx)
        && cx
            .global::<Host>()
            .transforms
            .active
            .get(plugin)
            .is_some_and(|active| active.session == session)
}

fn finish(plugin: &str, session: u64, cx: &mut App) {
    let sessions = &mut cx.global_mut::<Host>().transforms.active;
    if sessions
        .get(plugin)
        .is_some_and(|active| active.session == session)
    {
        sessions.remove(plugin);
    }
}
