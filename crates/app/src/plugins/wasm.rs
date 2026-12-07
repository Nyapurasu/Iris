//! Interpreter for packages without native OS access. The only linked import
//! sends a bounded request through the host's permission checks.

use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use iris_plugin_api as api;
use wasmi::{
    Caller, Config, EnforcedLimits, Engine, Error, Extern, Linker, Memory, Module, Store,
    StoreLimits, StoreLimitsBuilder, TypedFunc,
};

use super::{
    delivery::{Event, FollowUp, Outbox},
    limits, mailbox,
};

mod session;
pub(super) use session::{Guest, MAX_INSTANCES};

const CALLBACK_FUEL: u64 = 500_000;
const MAX_REQUESTS_PER_EVENT: u8 = 8;

/// The store belongs to one background task, which processes events in order.
pub(super) struct Worker {
    events: Outbox,
    approval: Cell<u32>,
    generation: Arc<AtomicU64>,
}

impl Worker {
    fn channel(requests: mailbox::Sender) -> (Self, flume::Receiver<Event>) {
        let (events, receiver) = Outbox::new(requests);
        let worker = Self {
            events,
            approval: Cell::new(0),
            generation: Arc::new(AtomicU64::new(0)),
        };
        (worker, receiver)
    }

    #[cfg(test)]
    pub(super) fn start(mut wasm: Wasm, executor: &gpui::BackgroundExecutor) -> Self {
        let requests = wasm.store.data().requests.clone();
        let (worker, receiver) = Self::channel(requests);
        let current = Arc::clone(&worker.generation);
        executor
            .spawn(async move {
                while let Ok(event) = receiver.recv_async().await {
                    wasm.deliver(&event, &current);
                }
                wasm.event(api::SHUTDOWN, b"null");
            })
            .detach();
        worker
    }

    pub(super) fn update_approval(&self, approval: u32) {
        if self.approval.replace(approval) != approval {
            self.generation.fetch_add(1, Ordering::AcqRel);
        }
    }

    #[cfg(test)]
    pub(super) fn send(&self, event: u32, bytes: &[u8]) -> i32 {
        self.enqueue(event, bytes, FollowUp::None)
    }

    #[cfg(test)]
    pub(super) fn send_confirmed_response(&self, bytes: &[u8]) -> i32 {
        self.enqueue(api::RESPONSE, bytes, FollowUp::Confirmed)
    }

    #[cfg(test)]
    pub(super) fn send_transform_response(&self, bytes: &[u8]) -> i32 {
        self.enqueue(api::RESPONSE, bytes, FollowUp::Transform)
    }

    fn enqueue(&self, event: u32, bytes: &[u8], follow_up: FollowUp) -> i32 {
        self.events.send(
            event,
            bytes,
            self.generation.load(Ordering::Acquire),
            follow_up,
        )
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
    }
}

struct Sandbox {
    limits: StoreLimits,
    _memory_budget: limits::Permit,
    plugin: String,
    requests: mailbox::Sender,
    requests_left: u8,
    transform_only: bool,
}

pub(super) struct Wasm {
    store: Store<Sandbox>,
    memory: Memory,
    alloc: TypedFunc<i32, i32>,
    free: TypedFunc<(i32, i32), ()>,
    event: TypedFunc<(i32, i32, i32), i32>,
}

impl Wasm {
    pub(super) fn new(
        bytes: &[u8],
        plugin: String,
        requests: mailbox::Sender,
    ) -> Result<Self, String> {
        Self::instantiate(bytes, plugin, requests).map_err(|error| error.to_string())
    }

    fn instantiate(bytes: &[u8], plugin: String, requests: mailbox::Sender) -> Result<Self, Error> {
        static ENGINE: OnceLock<Engine> = OnceLock::new();
        let permit = requests
            .wasm_instance()
            .ok_or_else(|| Error::new("the Wasm plugin memory budget is full"))?;
        let engine = ENGINE.get_or_init(|| {
            let mut config = Config::default();
            config
                .consume_fuel(true)
                .enforced_limits(EnforcedLimits::strict())
                .wasm_memory64(false);
            Engine::new(&config)
        });
        let module = Module::new(engine, bytes)?;
        let mut linker = Linker::new(engine);
        linker.func_wrap("arke", "request", request)?;
        let mut store = Store::new(
            engine,
            Sandbox {
                limits: StoreLimitsBuilder::new()
                    .memory_size(limits::WASM_INSTANCE)
                    .memories(1)
                    .tables(1)
                    .table_elements(4096)
                    .instances(1)
                    .build(),
                _memory_budget: permit,
                plugin,
                requests,
                requests_left: 0,
                transform_only: false,
            },
        );
        store.limiter(|state| &mut state.limits);
        store.set_fuel(CALLBACK_FUEL)?;
        let instance = linker.instantiate_and_start(&mut store, &module)?;
        let memory = instance
            .get_memory(&store, "memory")
            .ok_or_else(|| Error::new("plugin must export memory"))?;
        let alloc = instance.get_typed_func(&store, "arke_plugin_alloc_v1")?;
        let free = instance.get_typed_func(&store, "arke_plugin_free_v1")?;
        let event = instance.get_typed_func(&store, "arke_plugin_event_v1")?;
        Ok(Self {
            store,
            memory,
            alloc,
            free,
            event,
        })
    }

    fn deliver(&mut self, event: &Event, current: &AtomicU64) {
        if event.generation == current.load(Ordering::Acquire) {
            self.event_with_follow_up(event.code, &event.body, event.follow_up);
        } else if let Some(bytes) = event.revoked_reply() {
            self.event(api::RESPONSE, &bytes);
        }
    }

    pub(super) fn event(&mut self, event: u32, bytes: &[u8]) -> i32 {
        self.event_with_follow_up(event, bytes, FollowUp::None)
    }

    fn event_with_follow_up(&mut self, event: u32, bytes: &[u8], follow_up: FollowUp) -> i32 {
        let requests = if matches!(
            event,
            api::INIT | api::COMMAND | api::SETTINGS_CHANGED | api::POPUP_EVENT
        ) {
            MAX_REQUESTS_PER_EVENT
        } else {
            u8::from(event == api::RESPONSE && follow_up != FollowUp::None)
        };
        self.store.data_mut().transform_only = follow_up == FollowUp::Transform;
        let result = self.run(event, bytes, requests);
        self.store.data_mut().requests_left = 0;
        match result {
            Ok(status) => status,
            Err(error) => {
                log::warn!("Wasm plugin {} trapped: {error}", self.store.data().plugin);
                api::INVALID
            }
        }
    }

    fn run(&mut self, event: u32, bytes: &[u8], requests: u8) -> Result<i32, Error> {
        // The same budget covers allocation, delivery, and cleanup. Exports
        // used to manage the buffer do not get to submit requests.
        self.store.set_fuel(CALLBACK_FUEL)?;
        let length = i32::try_from(bytes.len())
            .map_err(|error| Error::new(format!("oversize plugin event: {error}")))?;
        let ptr = self.alloc.call(&mut self.store, length)?;
        let offset = usize::try_from(ptr)
            .map_err(|error| Error::new(format!("invalid plugin allocation: {error}")))?;
        self.memory
            .write(&mut self.store, offset, bytes)
            .map_err(|error| Error::new(format!("could not write plugin event: {error}")))?;
        self.store.data_mut().requests_left = requests;
        let status = self
            .event
            .call(&mut self.store, (event.cast_signed(), ptr, length));
        self.store.data_mut().requests_left = 0;
        let status = status?;
        self.free.call(&mut self.store, (ptr, length))?;
        Ok(status)
    }
}

fn request(mut caller: Caller<'_, Sandbox>, ptr: i32, len: i32) -> i32 {
    let left = &mut caller.data_mut().requests_left;
    if *left == 0 {
        return api::BUSY;
    }
    *left -= 1;
    let (Ok(start), Ok(length)) = (usize::try_from(ptr), usize::try_from(len)) else {
        return api::INVALID;
    };
    if length == 0 || length > api::MAX_REQUEST_BYTES {
        return api::INVALID;
    }
    let Some(Extern::Memory(memory)) = caller.get_export("memory") else {
        return api::INVALID;
    };
    let Some(slice) = memory
        .data(&caller)
        .get(start..start.saturating_add(length))
    else {
        return api::INVALID;
    };
    if caller.data().transform_only {
        caller.data().requests.submit_transform(slice)
    } else {
        caller.data().requests.submit(slice)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plugin(extra: &str, event: &str) -> Vec<u8> {
        wat::parse_str(format!(
            r#"(module {extra}
              (memory (export "memory") 1)
              (func (export "arke_plugin_alloc_v1") (param i32) (result i32) i32.const 0)
              (func (export "arke_plugin_free_v1") (param i32 i32))
              (func (export "arke_plugin_event_v1") (param i32 i32 i32) (result i32) {event})
            )"#
        ))
        .unwrap()
    }

    fn requesting_plugin() -> Vec<u8> {
        plugin(
            r#"(import "arke" "request" (func $request (param i32 i32) (result i32)))
               (data (i32.const 2048) "{\22id\22:1,\22op\22:\22capabilities\22}")"#,
            "i32.const 2048 i32.const 28 call $request",
        )
    }

    #[gpui::test]
    fn wasm_plugin_starts_on_command_or_explicit_background_opt_in(cx: &mut gpui::TestAppContext) {
        use crate::plugins::{Approval, Host, Loaded, PluginPreferences, SettingsStore};
        use serde_json::json;
        use std::collections::BTreeSet;
        use std::time::Duration;

        let directory = tempfile::tempdir().unwrap();
        let id = "org.arke.wasm-test";
        let manifest = json!({
            "id": id, "name": "Wasm session test", "version": "1.0.0",
            "runtime": "wasm", "architecture": "wasm32",
            "api_version": api::ABI_VERSION, "library": "fixture.wasm",
        });
        std::fs::write(directory.path().join("plugin.json"), manifest.to_string()).unwrap();
        std::fs::write(directory.path().join("fixture.wasm"), requesting_plugin()).unwrap();
        let installed =
            crate::plugins::Installed::inspect(directory.path().to_owned(), id).unwrap();
        let inbox = mailbox::Inbox::new();
        let package = installed.package.clone();
        cx.update(|cx| {
            let store = SettingsStore::init(None, cx);
            cx.set_global(Host::default());
            let guest = Guest::new(installed, inbox.sender(id.to_owned()));
            cx.global_mut::<Host>().loaded.insert(
                id.to_owned(),
                std::rc::Rc::new(Loaded {
                    kind: crate::plugins::Runtime::Wasm,
                    package: package.clone(),
                    shortcut: None,
                    requested: BTreeSet::new(),
                    commands: BTreeSet::new(),
                    implementation: crate::plugins::Implementation::Wasm(Box::new(guest)),
                }),
            );
            store.update(cx, |store, cx| {
                store.update(
                    |settings| {
                        settings.plugins.enabled = true;
                        settings.plugins.entries.insert(
                            id.to_owned(),
                            PluginPreferences {
                                enabled: true,
                                approval: Some(Approval {
                                    package,
                                    permissions: BTreeSet::new(),
                                    reviewed: true,
                                }),
                                ..PluginPreferences::default()
                            },
                        );
                    },
                    cx,
                );
            });
            crate::plugins::sync_runtimes(cx);
        });
        let running = |cx: &mut gpui::TestAppContext| {
            cx.update(|cx| crate::plugins::is_running(id, cx.global::<Host>()))
        };
        cx.run_until_parked();
        assert!(!running(cx));
        assert!(inbox.pop().is_none());
        cx.update(|cx| crate::plugins::send_command(id, json!({"id":"test"}), None, cx));
        cx.run_until_parked();
        assert!(running(cx));
        assert_eq!(std::iter::from_fn(|| inbox.pop()).count(), 2);
        let waiting_for_user = cx.update(|cx| crate::plugins::hold(id, cx).unwrap());
        for _ in 0..2 {
            cx.executor().advance_clock(Duration::from_secs(31));
            cx.run_until_parked();
            assert!(running(cx));
        }
        drop(waiting_for_user);
        cx.executor().advance_clock(Duration::from_secs(31));
        cx.run_until_parked();
        assert!(!running(cx));

        cx.update(|cx| {
            SettingsStore::global(cx).update(cx, |store, cx| {
                store.update(
                    |settings| {
                        settings.plugins.entries.get_mut(id).unwrap().keep_running = true;
                    },
                    cx,
                );
            });
            crate::plugins::sync_runtimes(cx);
        });
        cx.run_until_parked();
        assert!(running(cx));
        assert!(inbox.pop().is_some());
        cx.executor().advance_clock(Duration::from_secs(31));
        cx.run_until_parked();
        assert!(running(cx));
    }

    #[test]
    fn wasm_plugin_imports_only_the_bounded_host_mailbox() {
        let inbox = mailbox::Inbox::new();
        let tx = inbox.sender("org.test".into());
        let invalid = plugin(
            r#"(import "wasi_snapshot_preview1" "path_open" (func))"#,
            "i32.const 0",
        );
        assert!(Wasm::new(&invalid, "org.test".into(), tx.clone()).is_err());

        let valid = requesting_plugin();
        let mut wasm = Wasm::new(&valid, "org.test".into(), tx).unwrap();
        assert_eq!(wasm.event(api::COMMAND, b"{}"), api::OK);
        assert_eq!(inbox.pop().unwrap().plugin, "org.test");
        assert_eq!(wasm.event(api::RESPONSE, b"{}"), api::BUSY);
        assert!(inbox.pop().is_none());
    }

    #[gpui::test]
    fn wasm_plugin_can_submit_one_request_after_user_confirms(cx: &mut gpui::TestAppContext) {
        let bytes = plugin(
            r#"(import "arke" "request" (func $request (param i32 i32) (result i32)))
               (data (i32.const 2048) "{\22id\22:1,\22op\22:\22capabilities\22}")"#,
            "i32.const 2048 i32.const 28 call $request drop i32.const 2048 i32.const 28 call $request",
        );
        let inbox = mailbox::Inbox::new();
        let tx = inbox.sender("org.test".into());
        let wasm = Wasm::new(&bytes, "org.test".into(), tx).unwrap();
        let worker = Worker::start(wasm, &cx.executor());
        assert_eq!(worker.send_confirmed_response(b"{}"), api::OK);
        cx.run_until_parked();
        assert_eq!(std::iter::from_fn(|| inbox.pop()).count(), 1);
        assert_eq!(worker.send(api::RESPONSE, b"{}"), api::OK);
        cx.run_until_parked();
        assert!(inbox.pop().is_none());
    }

    #[gpui::test]
    fn wasm_plugin_transform_reply_only_allows_scoped_follow_up(cx: &mut gpui::TestAppContext) {
        let command = br#"{"id":3,"op":"file_transform","session":20,"action":"read","source":0,"offset":0,"length":4}"#;
        let wat_data = String::from_utf8_lossy(command).replace('"', r"\22");
        let import = format!(
            r#"(import "arke" "request" (func $request (param i32 i32) (result i32)))
             (data (i32.const 2048) "{wat_data}")"#
        );
        let call = format!("i32.const 2048 i32.const {} call $request", command.len());
        let inbox = mailbox::Inbox::new();
        let tx = inbox.sender("org.test".into());
        let wasm = Wasm::new(&plugin(&import, &call), "org.test".into(), tx).unwrap();
        let worker = Worker::start(wasm, &cx.executor());
        assert_eq!(worker.send_transform_response(b"{}"), api::OK);
        cx.run_until_parked();
        assert!(inbox.pop().unwrap().request.is_transform());
        assert!(inbox.pop().is_none());

        let mut other = Wasm::new(
            &requesting_plugin(),
            "org.other".into(),
            inbox.sender("org.other".into()),
        )
        .unwrap();
        assert_eq!(
            other.event_with_follow_up(api::RESPONSE, b"{}", FollowUp::Transform),
            api::INVALID,
        );
        assert!(inbox.pop().is_none());
    }

    #[gpui::test]
    fn wasm_plugin_discards_queued_events_when_permission_changes(cx: &mut gpui::TestAppContext) {
        let inbox = mailbox::Inbox::new();
        let tx = inbox.sender("org.test".into());
        let wasm = Wasm::new(&requesting_plugin(), "org.test".into(), tx).unwrap();
        let worker = Worker::start(wasm, &cx.executor());
        worker.update_approval(1);
        assert_eq!(worker.send(api::COMMAND, b"{}"), api::OK);
        worker.update_approval(0);
        cx.run_until_parked();
        assert!(inbox.pop().is_none());

        worker.update_approval(1);
        assert_eq!(worker.send(api::COMMAND, b"{}"), api::OK);
        cx.run_until_parked();
        assert_eq!(inbox.pop().unwrap().plugin, "org.test");
    }

    #[test]
    fn wasm_plugin_stops_when_fuel_runs_out() {
        let inbox = mailbox::Inbox::new();
        let tx = inbox.sender("org.test".into());
        let bytes = plugin("", "(loop $again (br $again)) i32.const 0");
        let mut wasm = Wasm::new(&bytes, "org.test".into(), tx).unwrap();
        assert_eq!(wasm.event(api::COMMAND, b"{}"), api::INVALID);
    }
}
