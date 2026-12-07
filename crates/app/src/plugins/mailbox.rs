//! Bounded queues for work sent from plugins to Iris's UI thread.

use std::collections::VecDeque;
use std::sync::{Arc, atomic::AtomicBool};
use std::time::{Duration, Instant};

use gpui::AsyncApp;
use iris_plugin_api as api;
use parking_lot::Mutex;

use super::delivery::{REPLY_SLOTS, RequestId};
use super::limits::{self, Budget, Permit};
use super::services::{self, Request};

const PER_PLUGIN: usize = 8;
const TOTAL: usize = 64;
const CLEANUP_RESERVE: usize = 8;
const COMMANDS_PER_TURN: usize = 8;
const TIME_PER_TURN: Duration = Duration::from_millis(2);
const YIELD_TIME: Duration = Duration::from_millis(1);

pub(super) struct Message {
    pub plugin: String,
    pub request: Request,
    pub arrived: Instant,
}

struct Queued {
    request: Request,
    arrived: Instant,
    _bytes: Permit,
}

#[derive(Default)]
struct Pending {
    plugins: VecDeque<(Arc<str>, VecDeque<Queued>)>,
    count: usize,
    prioritized_last: bool,
}

#[derive(Clone)]
pub(super) struct Sender {
    plugin: Arc<str>,
    pending: Arc<Mutex<Pending>>,
    resources: Resources,
    wake: flume::Sender<()>,
    session: Option<(Option<u32>, Arc<AtomicBool>)>,
}

#[derive(Clone)]
struct Resources {
    incoming: Budget,
    cleanup: Budget,
    outgoing: Budget,
    replies: Budget,
    cleanup_replies: Budget,
    wasm: Budget,
}

impl Sender {
    pub(super) fn owns(&self, alive: &Arc<AtomicBool>) -> bool {
        self.session
            .as_ref()
            .is_some_and(|(_, current)| Arc::ptr_eq(current, alive))
    }

    pub(super) fn event_bytes(&self, size: usize) -> Option<Permit> {
        self.resources.outgoing.try_reserve(&self.plugin, size)
    }

    pub(super) fn wasm_instance(&self) -> Option<Permit> {
        self.resources
            .wasm
            .try_reserve(&self.plugin, limits::WASM_INSTANCE)
    }

    pub(super) fn with_session(&self, number: u32, alive: Arc<AtomicBool>) -> Self {
        Self {
            session: Some((Some(number), alive)),
            ..self.clone()
        }
    }

    pub(super) fn with_liveness(&self, alive: Arc<AtomicBool>) -> Self {
        Self {
            session: Some((None, alive)),
            ..self.clone()
        }
    }

    pub(super) fn submit(&self, bytes: &[u8]) -> i32 {
        self.submit_scoped(bytes, false)
    }

    pub(super) fn submit_transform(&self, bytes: &[u8]) -> i32 {
        self.submit_scoped(bytes, true)
    }

    fn submit_scoped(&self, bytes: &[u8], transform_only: bool) -> i32 {
        if bytes.is_empty() || bytes.len() > api::MAX_REQUEST_BYTES || self.wake.is_disconnected() {
            return api::INVALID;
        }
        let Ok(mut request) = serde_json::from_slice::<Request>(bytes) else {
            return api::INVALID;
        };
        if transform_only && !request.is_transform() {
            return api::INVALID;
        }
        let cleanup = request.is_cleanup();
        if let Some((number, alive)) = &self.session {
            let id = request.number();
            if number.is_some_and(|number| id >> 32 != u64::from(number))
                || !alive.load(std::sync::atomic::Ordering::Acquire)
            {
                return api::INVALID;
            }
            let permit = self
                .resources
                .replies
                .try_reserve(&self.plugin, 1)
                .or_else(|| {
                    cleanup
                        .then(|| self.resources.cleanup_replies.try_reserve(&self.plugin, 1))
                        .flatten()
                });
            let Some(permit) = permit else {
                return api::BUSY;
            };
            request.reply = Some(RequestId::reserve(id, alive, permit));
        }
        let budget = if cleanup {
            &self.resources.cleanup
        } else {
            &self.resources.incoming
        };
        let Some(permit) = budget.try_reserve(&self.plugin, bytes.len()) else {
            return api::BUSY;
        };
        let queued = Queued {
            request,
            arrived: Instant::now(),
            _bytes: permit,
        };
        let mut pending = self.pending.lock();
        let capacity = if cleanup {
            TOTAL + CLEANUP_RESERVE
        } else {
            TOTAL
        };
        if pending.count >= capacity {
            return api::BUSY;
        }
        let was_empty = pending.count == 0;
        if let Some((_, requests)) = pending
            .plugins
            .iter_mut()
            .find(|(id, _)| *id == self.plugin)
        {
            if requests.len() >= PER_PLUGIN + usize::from(cleanup) {
                return api::BUSY;
            }
            if let Some(previous) = requests.back_mut() {
                previous.request.supersede_with(&queued.request);
            }
            requests.push_back(queued);
        } else {
            pending
                .plugins
                .push_back((Arc::clone(&self.plugin), VecDeque::from([queued])));
        }
        pending.count += 1;
        drop(pending);
        if was_empty {
            let _ = self.wake.try_send(());
        }
        api::OK
    }
}

pub(super) struct Inbox {
    pending: Arc<Mutex<Pending>>,
    resources: Resources,
    wake: flume::Sender<()>,
    ready: flume::Receiver<()>,
}

impl Inbox {
    pub(super) fn new() -> Self {
        let (wake, ready) = flume::bounded(1);
        Self {
            pending: Arc::default(),
            resources: Resources {
                incoming: Budget::new(limits::QUEUED_PER_PLUGIN, limits::QUEUED_TOTAL),
                cleanup: Budget::new(
                    api::MAX_REQUEST_BYTES,
                    CLEANUP_RESERVE * api::MAX_REQUEST_BYTES,
                ),
                replies: Budget::new(REPLY_SLOTS, TOTAL),
                cleanup_replies: Budget::new(1, CLEANUP_RESERVE),
                outgoing: Budget::new(limits::QUEUED_PER_PLUGIN, limits::QUEUED_TOTAL),
                wasm: Budget::new(limits::WASM_INSTANCE, limits::WASM_TOTAL),
            },
            wake,
            ready,
        }
    }

    pub(super) fn sender(&self, plugin: String) -> Sender {
        Sender {
            plugin: plugin.into(),
            pending: Arc::clone(&self.pending),
            resources: self.resources.clone(),
            wake: self.wake.clone(),
            session: None,
        }
    }

    pub(super) fn pop(&self) -> Option<Message> {
        let mut pending = self.pending.lock();
        // Only overtake queues belonging to other plugins. In particular, cancellation
        // must not pass the search it refers to, and closing must not pass a pending update.
        let slot = if pending.prioritized_last {
            0
        } else {
            pending
                .plugins
                .iter()
                .position(|(_, requests)| {
                    requests
                        .front()
                        .is_some_and(|item| item.request.is_cleanup())
                })
                .unwrap_or(0)
        };
        let (plugin, mut requests) = pending.plugins.remove(slot)?;
        let queued = requests.pop_front()?;
        pending.count -= 1;
        pending.prioritized_last = slot != 0;
        if !requests.is_empty() {
            pending.plugins.push_back((Arc::clone(&plugin), requests));
        }
        drop(pending);
        Some(Message {
            plugin: plugin.to_string(),
            request: queued.request,
            arrived: queued.arrived,
        })
    }

    pub(super) async fn serve(self, cx: &mut AsyncApp) {
        let mut count = 0;
        let mut elapsed = Duration::ZERO;
        while self.ready.recv_async().await.is_ok() {
            while let Some(message) = self.pop() {
                // Include time inside the handler, not time spent waiting for a request.
                let before = Instant::now();
                cx.update(|cx| services::handle(message, cx));
                count += 1;
                elapsed += before.elapsed();
                if count == COMMANDS_PER_TURN || elapsed >= TIME_PER_TURN {
                    cx.background_executor().timer(YIELD_TIME).await;
                    elapsed = Duration::ZERO;
                    count = 0;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REQUEST: &[u8] = br#"{"id":1,"op":"capabilities"}"#;
    const CANCEL: &[u8] = br#"{"id":3,"op":"cancel_search","request_id":2}"#;
    const SEARCH: &[u8] = br#"{"id":2,"op":"search","query":"example","limit":12}"#;

    #[test]
    fn a_full_plugin_queue_leaves_room_for_another_plugin() {
        let inbox = Inbox::new();
        let busy = inbox.sender("busy".into());
        let other = inbox.sender("other".into());
        for _ in 0..PER_PLUGIN {
            assert_eq!(busy.submit(REQUEST), api::OK);
        }
        assert_eq!(busy.submit(REQUEST), api::BUSY);
        assert_eq!(other.submit(REQUEST), api::OK);
        assert_eq!(inbox.pop().unwrap().plugin, "busy");
        assert_eq!(inbox.pop().unwrap().plugin, "other");
        assert_eq!(busy.submit(REQUEST), api::OK);
        assert_eq!(std::iter::from_fn(|| inbox.pop()).count(), PER_PLUGIN);
    }

    #[test]
    fn total_pending_work_is_bounded_and_draining_returns_capacity() {
        let inbox = Inbox::new();
        for i in 0..TOTAL {
            assert_eq!(inbox.sender(i.to_string()).submit(REQUEST), api::OK);
        }
        let extra = inbox.sender("extra".into());
        assert_eq!(extra.submit(REQUEST), api::BUSY);
        assert!(inbox.pop().is_some());
        assert_eq!(extra.submit(REQUEST), api::OK);
        assert_eq!(std::iter::from_fn(|| inbox.pop()).count(), TOTAL);
        drop(inbox);
        assert_eq!(extra.submit(REQUEST), api::INVALID);
    }

    #[test]
    fn cleanup_can_overtake_another_plugin_but_not_its_own_search() {
        let inbox = Inbox::new();
        let other = inbox.sender("other".into());
        let search = inbox.sender("search".into());
        let preview = inbox.sender("preview".into());
        assert_eq!(other.submit(REQUEST), api::OK);
        assert_eq!(search.submit(SEARCH), api::OK);
        assert_eq!(search.submit(CANCEL), api::OK);
        assert_eq!(
            preview.submit(br#"{"id":4,"op":"preview_close","preview_id":1}"#),
            api::OK,
        );
        assert_eq!(inbox.pop().unwrap().plugin, "preview");
        assert_eq!(inbox.pop().unwrap().plugin, "other");
        assert!(!inbox.pop().unwrap().request.is_cleanup());
        assert!(inbox.pop().unwrap().request.is_cleanup());
    }

    #[test]
    fn a_saturated_queue_reserves_bounded_space_for_cleanup() {
        let inbox = Inbox::new();
        let senders: Vec<_> = (0..(TOTAL / PER_PLUGIN))
            .map(|id| inbox.sender(id.to_string()))
            .collect();
        for sender in &senders {
            for _ in 0..PER_PLUGIN {
                assert_eq!(sender.submit(REQUEST), api::OK);
            }
        }
        for sender in &senders {
            assert_eq!(sender.submit(REQUEST), api::BUSY);
            assert_eq!(sender.submit(CANCEL), api::OK);
            assert_eq!(sender.submit(CANCEL), api::BUSY);
        }
        assert_eq!(inbox.sender("extra".into()).submit(CANCEL), api::BUSY);
        assert_eq!(
            std::iter::from_fn(|| inbox.pop()).count(),
            TOTAL + CLEANUP_RESERVE
        );
    }
}
