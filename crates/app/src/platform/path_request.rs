//! Cancellation for the dedicated workers that check and complete addresses.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::atomic::{AtomicBool, Ordering};

use parking_lot::Mutex;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::IO::CancelSynchronousIo;
use windows::Win32::System::Threading::{GetCurrentThreadId, OpenThread, THREAD_TERMINATE};

#[derive(Default)]
pub(crate) struct PathRequest {
    canceled: AtomicBool,
    worker: Mutex<Option<OwnedHandle>>,
}

impl PathRequest {
    /// Call from the dedicated worker before any potentially blocking I/O.
    pub(crate) fn start(&self) -> bool {
        if self.canceled() {
            return false;
        }
        // SAFETY: reading the ID of the calling thread has no preconditions.
        let id = unsafe { GetCurrentThreadId() };
        // SAFETY: the current ID identifies this thread, and OpenThread transfers ownership.
        let handle = unsafe { OpenThread(THREAD_TERMINATE, false, id) }
            .ok()
            .map(|handle| unsafe { OwnedHandle::from_raw_handle(handle.0) });
        *self.worker.lock() = handle;
        !self.canceled()
    }

    pub(crate) fn canceled(&self) -> bool {
        self.canceled.load(Ordering::Acquire)
    }

    pub(crate) fn cancel(&self) {
        self.canceled.store(true, Ordering::Release);
        if let Some(worker) = self.worker.try_lock().and_then(|mut worker| worker.take()) {
            // SAFETY: the owned handle identifies our dedicated worker. The call requests
            // cancellation without waiting for the driver to complete it.
            let _ = unsafe { CancelSynchronousIo(HANDLE(worker.as_raw_handle())) };
        }
    }
}
