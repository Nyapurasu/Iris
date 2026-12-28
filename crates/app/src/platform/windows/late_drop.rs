// Copyright (C) 2026 Koimsurai
// SPDX-License-Identifier: AGPL-3.0-only
// Additional terms under section 7 of the license: see NOTICE.

//! Files a program only makes as they are dropped (#2596).
//!
//! An archive manager lists where its files will be in the temp folder while the drag is under
//! way. It extracts them when asked for them once more on the drop, and answers when it is done;
//! after the drop returned it deletes them. Asked on the UI thread, every window of Iris stood
//! still for as long as that took.
//!
//! So another thread asks, and holds the files as soon as they are there. The drop only returns
//! then, but the UI thread handles its messages meanwhile, so all windows go on working. A program
//! that won't answer another thread is asked on this one, as before.

use std::path::PathBuf;

use iris_platform::windows::virtual_drop::{ComThread, listed_files};
use windows::Win32::Foundation::{
    E_NOINTERFACE, RPC_E_CALL_REJECTED, RPC_E_SERVERCALL_REJECTED, RPC_E_SERVERCALL_RETRYLATER,
    RPC_E_WRONG_THREAD,
};
use windows::Win32::System::Com::IDataObject;
use windows::core::AgileReference;

/// Keep the STA available to the source while it materializes the promised files.
fn wait_handling_messages<T>(rx: &flume::Receiver<T>) -> Option<T> {
    use windows::Win32::UI::WindowsAndMessaging::{
        MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW,
        PostQuitMessage, QS_ALLINPUT, WM_QUIT,
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        if std::time::Instant::now() >= deadline {
            log::warn!("drop source timed out");
            return None;
        }
        match rx.try_recv() {
            Ok(result) => return Some(result),
            Err(flume::TryRecvError::Disconnected) => return None,
            Err(flume::TryRecvError::Empty) => {}
        }
        let mut msg = MSG::default();
        // SAFETY: the queue belongs to this UI thread. No external handles are passed.
        if unsafe { PeekMessageW(&raw mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            if msg.message == WM_QUIT {
                // SAFETY: preserve the quit for the outer loop of the same thread.
                unsafe { PostQuitMessage(i32::try_from(msg.wParam.0).unwrap_or_default()) };
                return None;
            }
            if msg.message == windows::Win32::UI::WindowsAndMessaging::WM_KEYDOWN
                && msg.wParam.0 == 0x1b
            {
                return None;
            }
            gpui_windows::handle_message(&msg);
        } else {
            // SAFETY: no handles, only input from this thread's queue.
            let _ =
                unsafe { MsgWaitForMultipleObjectsEx(None, 16, QS_ALLINPUT, MWMO_INPUTAVAILABLE) };
        }
    }
}

/// Says whether a drop where the cursor is can start before its files are there, while a drag from
/// another program is handled.
pub(crate) fn let_drop_wait(may: bool) {
    gpui_windows::set_drop_may_wait(may);
}

/// Asks for the files of the drop being handled in the background. `hold` gets them there before
/// the drop returns, and what it makes of them comes through the receiver, which hangs up when
/// there are none. `None`: the files are there already, or the drop wasn't said to wait
/// ([`let_drop_wait`]). UI thread, while the drop is handled.
pub(crate) fn files_after_drop<T: Send + 'static>(
    hold: impl FnOnce(Vec<PathBuf>) -> T + Send + 'static,
) -> Option<flume::Receiver<T>> {
    let data = super::take_dropped_data()?;
    let (tx, coming) = flume::bounded(1);
    // Keep the delivery outside a potentially stuck COM call. On timeout or
    // Escape drop its sender, waking the waiting operation and ignoring late data.
    let delivery = std::sync::Arc::new(parking_lot::Mutex::new(Some((tx, hold))));
    let pending = std::sync::Arc::clone(&delivery);
    let take = move |paths| {
        let ready = pending.lock().take();
        if let Some((tx, hold)) = ready {
            let _ = tx.send(hold(paths));
        }
    };
    let asked = ask_aside(&data, take);
    let wait = move || match wait_handling_messages(&asked) {
        Some(Some(take)) => match listed_files(&data) {
            Ok(paths) => take(paths),
            Err(error) => log::info!("the dropped files didn't come: {error}"),
        },
        Some(None) => {}
        None => {
            delivery.lock().take();
        }
    };
    if cfg!(test) {
        wait();
    } else {
        gpui_windows::before_drop_returns(wait);
    }
    Some(coming)
}

/// Asks `data` for its files on a thread of its own, which gives them to `take`. The receiver tells
/// when that is over; `take` comes back when the program doesn't answer other threads.
fn ask_aside<F>(data: &IDataObject, take: F) -> flume::Receiver<Option<F>>
where
    F: FnOnce(Vec<PathBuf>) + Send + 'static,
{
    let (tx, rx) = flume::bounded(1);
    match AgileReference::new(data) {
        Ok(data) => {
            crate::platform::spawn_thread("late-drop", move || {
                let _com = ComThread::init();
                let back = match data.resolve().and_then(|data| listed_files(&data)) {
                    Ok(paths) => {
                        take(paths);
                        None
                    }
                    Err(error) if refuses_other_threads(&error) => {
                        log::info!("the drop's program is asked on the UI thread: {error}");
                        Some(take)
                    }
                    Err(error) => {
                        log::info!("the dropped files didn't come: {error}");
                        None
                    }
                };
                let _ = tx.send(back);
            });
        }
        Err(error) => {
            log::info!("the drop's program is asked on the UI thread: {error}");
            let _ = tx.send(Some(take));
        }
    }
    rx
}

/// Whether the call didn't reach the program's data object at all, so nothing was made yet.
fn refuses_other_threads(error: &windows::core::Error) -> bool {
    [
        E_NOINTERFACE,
        RPC_E_CALL_REJECTED,
        RPC_E_SERVERCALL_REJECTED,
        RPC_E_SERVERCALL_RETRYLATER,
        RPC_E_WRONG_THREAD,
    ]
    .contains(&error.code())
}
