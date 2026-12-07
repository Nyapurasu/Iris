//! Session-bound replies and bounded outbound queues shared by both runtimes.

use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

use iris_plugin_api as api;

use super::{limits::Permit, mailbox};

/// One reservation stays with the request until the guest consumes its reply.
pub(super) const REPLY_SLOTS: usize = 16;
const EVENT_SLOTS: usize = 16;
const COMMAND_RESERVE: usize = 2;
const SMALL_REPLY: usize = 1024;

#[derive(Clone)]
pub(super) struct RequestId {
    pub number: u64,
    slot: Option<Arc<Slot>>,
}

struct Slot {
    alive: Arc<AtomicBool>,
    delivered: AtomicBool,
    _permit: Permit,
}

impl RequestId {
    pub(super) fn unscoped(number: u64) -> Self {
        Self { number, slot: None }
    }

    pub(super) fn reserve(number: u64, alive: &Arc<AtomicBool>, permit: Permit) -> Self {
        Self {
            number,
            slot: Some(Arc::new(Slot {
                alive: Arc::clone(alive),
                delivered: AtomicBool::new(false),
                _permit: permit,
            })),
        }
    }

    pub(super) fn live(&self) -> bool {
        self.slot
            .as_ref()
            .is_none_or(|slot| slot.alive.load(Ordering::Acquire))
    }

    pub(super) fn same_session(first: Option<&Self>, second: Option<&Self>) -> bool {
        match (
            first.and_then(|id| id.slot.as_ref()),
            second.and_then(|id| id.slot.as_ref()),
        ) {
            (Some(a), Some(b)) => Arc::ptr_eq(&a.alive, &b.alive),
            (None, None) => true,
            _ => false,
        }
    }

    fn claim(&self, requests: &mailbox::Sender) -> bool {
        self.slot.as_ref().is_some_and(|slot| {
            requests.owns(&slot.alive)
                && self.live()
                && !slot.delivered.swap(true, Ordering::AcqRel)
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FollowUp {
    None,
    Confirmed,
    Transform,
}

pub(super) struct Event {
    pub code: u32,
    pub body: Vec<u8>,
    pub generation: u64,
    pub follow_up: FollowUp,
    _bytes: Option<Permit>,
    slot: Option<RequestId>,
}

impl Event {
    pub(super) fn revoked_reply(&self) -> Option<Vec<u8>> {
        let id = self.slot.as_ref()?.number;
        Some(
            serde_json::json!({"id": id, "error": "permission_denied"})
                .to_string()
                .into_bytes(),
        )
    }
    pub(super) fn control(code: u32, body: Vec<u8>) -> Self {
        Self {
            code,
            body,
            generation: 0,
            follow_up: FollowUp::None,
            _bytes: None,
            slot: None,
        }
    }
}

pub(super) struct Outbox {
    tx: flume::Sender<Event>,
    requests: mailbox::Sender,
}

impl Outbox {
    pub(super) fn new(requests: mailbox::Sender) -> (Self, flume::Receiver<Event>) {
        // The extra slot is for a cleanup request even when regular reply reservations are full.
        let (tx, rx) = flume::bounded(EVENT_SLOTS + COMMAND_RESERVE + REPLY_SLOTS + 1);
        (Self { tx, requests }, rx)
    }

    pub(super) fn send(
        &self,
        code: u32,
        bytes: &[u8],
        generation: u64,
        follow_up: FollowUp,
    ) -> i32 {
        if bytes.len() > api::process::MAX_EVENT - 5 {
            return api::INVALID;
        }
        let slots = EVENT_SLOTS
            + if code == api::COMMAND {
                COMMAND_RESERVE
            } else {
                0
            };
        if self.tx.len() >= slots {
            return api::BUSY;
        }
        let Some(permit) = self.requests.event_bytes(bytes.len()) else {
            return api::BUSY;
        };
        self.push(Event {
            code,
            body: bytes.to_vec(),
            generation,
            follow_up,
            _bytes: Some(permit),
            slot: None,
        })
    }

    pub(super) fn reply(
        &self,
        id: RequestId,
        mut code: u32,
        bytes: &[u8],
        generation: u64,
        mut follow_up: FollowUp,
    ) -> i32 {
        if !id.claim(&self.requests) {
            return api::INVALID;
        }
        let mut permit = None;
        let error = if bytes.len() > api::process::MAX_EVENT - 5 {
            Some("response_too_large")
        } else if bytes.len() > SMALL_REPLY {
            permit = self.requests.event_bytes(bytes.len());
            permit.is_none().then_some("response_busy")
        } else {
            None
        };
        let body = if let Some(error) = error {
            code = api::RESPONSE;
            follow_up = FollowUp::None;
            serde_json::json!({"id": id.number, "error": error})
                .to_string()
                .into_bytes()
        } else {
            bytes.to_vec()
        };
        self.push(Event {
            code,
            body,
            generation,
            follow_up,
            _bytes: permit,
            slot: Some(id),
        })
    }

    fn push(&self, event: Event) -> i32 {
        match self.tx.try_send(event) {
            Ok(()) => api::OK,
            Err(flume::TrySendError::Full(_)) => api::BUSY,
            Err(flume::TrySendError::Disconnected(_)) => api::INVALID,
        }
    }
}

/// Host-owned work that must survive the ordinary idle timeout.
#[derive(Clone, Default)]
pub(super) struct Activity(Arc<AtomicUsize>);

impl Activity {
    pub(super) fn hold(&self) -> Lease {
        self.0.fetch_add(1, Ordering::Relaxed);
        Lease(Arc::clone(&self.0))
    }

    pub(super) fn busy(&self) -> bool {
        self.0.load(Ordering::Acquire) != 0
    }
}

pub(super) struct Lease(Arc<AtomicUsize>);

impl Drop for Lease {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_replies_have_reserved_slots_and_cannot_cross_sessions() {
        let inbox = mailbox::Inbox::new();
        let root = inbox.sender("test".into());
        let old = root.with_liveness(Arc::new(AtomicBool::new(true)));
        let current = root.with_liveness(Arc::new(AtomicBool::new(true)));
        let (outbox, events) = Outbox::new(current.clone());
        assert_eq!(old.submit(br#"{"id":1,"op":"capabilities"}"#), api::OK);
        let stale = inbox.pop().unwrap().request.reply.unwrap();
        for _ in 0..EVENT_SLOTS {
            assert_eq!(
                outbox.send(api::WORKSPACE_CHANGED, b"{}", 0, FollowUp::None),
                api::OK
            );
        }
        assert_eq!(
            outbox.send(api::WORKSPACE_CHANGED, b"{}", 0, FollowUp::None),
            api::BUSY
        );
        assert_eq!(
            outbox.reply(stale, api::RESPONSE, b"{}", 0, FollowUp::None),
            api::INVALID
        );
        for number in 1..=REPLY_SLOTS {
            let request = serde_json::json!({"id":number,"op":"capabilities"}).to_string();
            assert_eq!(current.submit(request.as_bytes()), api::OK);
            let accepted = inbox.pop().unwrap().request.reply.unwrap();
            assert_eq!(
                outbox.reply(accepted.clone(), api::RESPONSE, b"{}", 0, FollowUp::None),
                api::OK
            );
            assert_eq!(
                outbox.reply(accepted, api::RESPONSE, b"{}", 0, FollowUp::None),
                api::INVALID
            );
        }
        assert_eq!(
            current.submit(br#"{"id":123,"op":"capabilities"}"#),
            api::BUSY
        );
        assert_eq!(
            events
                .try_iter()
                .filter(|event| event.code == api::RESPONSE)
                .count(),
            REPLY_SLOTS
        );
        assert_eq!(
            current.submit(br#"{"id":123,"op":"capabilities"}"#),
            api::OK
        );
    }
}
