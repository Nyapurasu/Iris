//! Starts a Wasm instance on a user command, or at startup with the host's opt-in.

use std::cell::RefCell;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::time::Duration;

use gpui::{App, BackgroundExecutor};
use iris_plugin_api as api;

use super::{Event, FollowUp, Wasm, Worker};
use crate::plugins::{
    Host, Implementation, Installed,
    delivery::{Activity, Lease, RequestId},
    keep_running, limits, loading, mailbox, package, permissions,
};

const IDLE: Duration = Duration::from_secs(30);

pub(in crate::plugins) const MAX_INSTANCES: usize = limits::WASM_TOTAL / limits::WASM_INSTANCE;

pub(in crate::plugins) struct Guest {
    installed: Installed,
    requests: mailbox::Sender,
    active: RefCell<Option<Active>>,
}

struct Active {
    worker: Option<Worker>,
    state: Arc<State>,
}

struct State {
    alive: Arc<AtomicBool>,
    resident: bool,
    activity: Activity,
}

impl Active {
    fn stop(&mut self) {
        self.state.alive.store(false, Ordering::Release);
        self.worker.take();
    }
}

impl Drop for Active {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Guest {
    pub(in crate::plugins) fn new(installed: Installed, requests: mailbox::Sender) -> Self {
        Self {
            installed,
            requests,
            active: RefCell::new(None),
        }
    }

    pub(in crate::plugins) fn running(&self) -> bool {
        self.active.borrow().is_some()
    }

    pub(in crate::plugins) fn hold(&self) -> Option<Lease> {
        self.active
            .borrow()
            .as_ref()
            .map(|active| active.state.activity.hold())
    }

    pub(in crate::plugins) fn update_approval(&self, approval: u32) {
        if let Some(worker) = self
            .active
            .borrow()
            .as_ref()
            .and_then(|active| active.worker.as_ref())
        {
            worker.update_approval(approval);
        }
    }

    pub(in crate::plugins) fn send(&self, event: u32, bytes: &[u8]) -> i32 {
        self.enqueue(event, bytes, FollowUp::None)
    }

    pub(in crate::plugins) fn reply(
        &self,
        id: RequestId,
        code: u32,
        bytes: &[u8],
        follow_up: FollowUp,
    ) -> i32 {
        self.active
            .borrow()
            .as_ref()
            .and_then(|active| active.worker.as_ref())
            .map_or(api::INVALID, |worker| {
                worker.events.reply(
                    id,
                    code,
                    bytes,
                    worker.generation.load(Ordering::Acquire),
                    follow_up,
                )
            })
    }

    fn enqueue(&self, event: u32, bytes: &[u8], follow_up: FollowUp) -> i32 {
        self.active
            .borrow()
            .as_ref()
            .filter(|active| active.state.alive.load(Ordering::Acquire))
            .and_then(|active| active.worker.as_ref())
            .map_or(api::INVALID, |worker| {
                worker.enqueue(event, bytes, follow_up)
            })
    }

    pub(in crate::plugins) fn start(&self, cx: &mut App) -> Result<(), String> {
        if let Some(active) = self.active.borrow().as_ref() {
            return active
                .state
                .alive
                .load(Ordering::Acquire)
                .then_some(())
                .ok_or_else(|| "plugin is stopping".into());
        }
        let init = loading::init_payload(&self.installed, cx)?
            .to_string()
            .into_bytes();
        let state = Arc::new(State {
            alive: Arc::new(AtomicBool::new(true)),
            resident: keep_running(&self.installed, cx),
            activity: Activity::default(),
        });
        let requests = self.requests.with_liveness(Arc::clone(&state.alive));
        let (worker, events) = Worker::channel(requests.clone());
        let plugin = self.installed.clone();
        let id = plugin.manifest.id.clone();
        worker.update_approval(permissions::mask(&id, cx));
        let generation = Arc::clone(&worker.generation);
        self.active.replace(Some(Active {
            worker: Some(worker),
            state: Arc::clone(&state),
        }));
        let executor = cx.background_executor().clone();
        let timer = executor.clone();
        let running = Arc::clone(&state);
        let task = executor.spawn(async move {
            let (result, restored) =
                run(plugin, init, requests, events, generation, &running, &timer).await;
            running.alive.store(false, Ordering::Release);
            (result, restored)
        });
        cx.spawn(async move |cx| {
            let (result, restored) = task.await;
            cx.update(|cx| finished(&id, &state, result, restored, cx));
        })
        .detach();
        Ok(())
    }

    pub(in crate::plugins) fn sync(&self, cx: &mut App) {
        let id = &self.installed.manifest.id;
        let resident = keep_running(&self.installed, cx);
        let allowed = permissions::active(id, cx);
        if let Some(active) = self.active.borrow_mut().as_mut() {
            if !allowed || resident != active.state.resident {
                active.stop();
            }
            return;
        }
        if allowed
            && resident
            && crate::plugins::wasm_count(cx) < MAX_INSTANCES
            && !cx.global::<Host>().failures.contains_key(id)
            && let Err(error) = self.start(cx)
        {
            cx.global_mut::<Host>().failures.insert(id.clone(), error);
        }
    }
}

async fn run(
    plugin: Installed,
    init: Vec<u8>,
    requests: mailbox::Sender,
    events: flume::Receiver<Event>,
    generation: Arc<AtomicU64>,
    state: &State,
    timer: &BackgroundExecutor,
) -> (Result<(), String>, bool) {
    let guest = (|| {
        let bytes = plugin.verified_entry().map_err(|error| error.to_string())?;
        let mut guest = Wasm::new(&bytes, plugin.manifest.id.clone(), requests)?;
        if !state.alive.load(Ordering::Acquire) {
            return Ok(None);
        }
        let status = guest.event(api::INIT, &init);
        if status != api::OK {
            guest.event(api::SHUTDOWN, b"null");
            return Err(format!("Plugin initialization returned {status}"));
        }
        Ok(Some(guest))
    })();
    let restored =
        state.alive.load(Ordering::Acquire) && package::record_trial(&plugin, guest.is_ok());
    let mut guest = match guest {
        Ok(Some(guest)) => guest,
        Ok(None) => return (Ok(()), restored),
        Err(error) => return (Err(error), restored),
    };
    while state.alive.load(Ordering::Acquire) {
        let event = if state.resident {
            events.recv_async().await
        } else {
            match limits::before_timeout(events.recv_async(), timer.timer(IDLE)).await {
                Some(event) => event,
                None if state.activity.busy() => {
                    continue;
                }
                None => break,
            }
        };
        let Ok(event) = event else { break };
        if state.alive.load(Ordering::Acquire) {
            guest.deliver(&event, &generation);
        }
    }
    state.alive.store(false, Ordering::Release);
    guest.event(api::SHUTDOWN, b"null");
    (Ok(()), restored)
}

fn finished(
    id: &str,
    state: &Arc<State>,
    result: Result<(), String>,
    restored: bool,
    cx: &mut App,
) {
    let Some(plugin) = cx
        .try_global::<Host>()
        .and_then(|host| host.loaded.get(id))
        .cloned()
    else {
        return;
    };
    let Implementation::Wasm(guest) = &plugin.implementation else {
        return;
    };
    if guest
        .active
        .borrow()
        .as_ref()
        .is_none_or(|active| !Arc::ptr_eq(&active.state, state))
    {
        return;
    }
    guest.active.take();
    crate::plugins::session_finished(id, plugin, result, restored, cx);
}
