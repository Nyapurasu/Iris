//! Respond to Windows memory pressure without polling.
use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Memory::{
    CreateMemoryResourceNotification, HighMemoryResourceNotification, LowMemoryResourceNotification,
};
use windows::Win32::System::Threading::{INFINITE, WaitForSingleObject};
use windows::core::Owned;
/// Waits on the system's low-memory object and calls `on_low` each time memory runs short, on the
/// calling thread, which it never returns from.
///
/// The low object stays signalled for as long as memory is short, so waiting on it again at once
/// would call `on_low` over and over while nothing could have been given back in between. After
/// each call it waits for the system's high-memory object instead (memory is plentiful again)
/// and only then arms the low one again. Both waits are for the system's signal: nothing is polled.
pub fn run_low_memory_watch(on_low: impl Fn()) {
    // SAFETY: each successful call returns a fresh handle, owned immediately.
    let Ok(low) = (unsafe { CreateMemoryResourceNotification(LowMemoryResourceNotification) })
    else {
        return;
    };
    // SAFETY: the new handle has no other owner.
    let low = unsafe { Owned::new(low) };
    // SAFETY: Windows returns a separate notification handle.
    let Ok(high) = (unsafe { CreateMemoryResourceNotification(HighMemoryResourceNotification) })
    else {
        return;
    };
    // SAFETY: the new handle has no other owner.
    let high = unsafe { Owned::new(high) };
    loop {
        if !wait(*low) {
            return;
        }
        on_low();
        if !wait(*high) {
            return;
        }
    }
}

/// Whether `handle` was signalled (false when the wait failed, which ends the watch).
fn wait(handle: HANDLE) -> bool {
    // SAFETY: `handle` is a notification object the caller keeps open.
    let result = unsafe { WaitForSingleObject(handle, INFINITE) };
    if result == WAIT_OBJECT_0 {
        return true;
    }
    log::debug!("waiting for a memory notification failed: {result:?}");
    false
}
