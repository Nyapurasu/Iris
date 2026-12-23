//! Running in the background with no window (tray only, or autostart at sign-in): Iris gives back
//! what it doesn't need until a window opens again.
//!
//! - Frees its own caches: decoded thumbnails and icons, and the in-memory compressed thumbnails.
//!   The disk cache stays, so the next window gets its thumbnails back without decoding again.
//! - Lowers the process's memory priority, so Windows trims its pages first under pressure, and
//!   turns on EcoQoS (power throttling), so what still runs (index updates) uses efficiency
//!   cores at low clocks. The threads other programs wait on (the clipboard's owner, the Win+E
//!   hook) opt out.
//! - Makes the clipboard formats it promised and no program asked for yet, so the clipboard no
//!   longer depends on it (#1888).
//!
//! It doesn't force the working set out (`EmptyWorkingSet`): that only pages it out, and the next
//! window would page it back in. The GPU device stays too: making it again costs 0.2–0.6 s, and
//! with no window the vsync thread already sleeps (third_party/README.md).

use gpui::App;
use parking_lot::Mutex;

use crate::workspace::Workspace;

// The pipe can request foreground priority while the UI thread closes its last window.
static RESIDENT: Mutex<bool> = Mutex::new(false);

/// Enters background mode when the last window closes, and leaves it when one opens.
pub(crate) fn watch(cx: &mut App) {
    #[cfg(windows)]
    {
        let (tx, rx) = flume::bounded(1);
        if std::thread::Builder::new()
            .name("memory-pressure".into())
            .spawn(move || {
                crate::platform::sys::run_low_memory_watch(|| {
                    let _ = tx.try_send(());
                });
            })
            .is_ok()
        {
            cx.spawn(async move |cx| {
                while rx.recv_async().await.is_ok() {
                    cx.update(|cx| {
                        crate::media::MediaStore::trim_unpinned(cx);
                        iris_core::droppable::drop_all();
                        crate::explorer::preview::clear_pdf_page_cache();
                    });
                }
            })
            .detach();
        }
    }
    cx.on_window_closed(|cx, _| {
        if cx.windows().is_empty() {
            enter(cx);
        }
    })
    .detach();
    cx.observe_new(|_: &mut Workspace, _, _| leave()).detach();
}

/// No window is open: free caches and lower the process's priority.
pub(crate) fn enter(cx: &mut App) {
    {
        let mut resident = RESIDENT.lock();
        if *resident {
            return;
        }
        crate::platform::sys::before_background();
        crate::platform::sys::set_background_priority(true);
        *resident = true;
    }
    crate::media::MediaStore::release_all(cx);
    iris_core::droppable::drop_all();
    crate::explorer::preview::clear_pdf_page_cache();
    log::info!("no window open: freed caches");
}

/// A window opens: back to normal priority. Caches refill as the window asks for them.
pub(crate) fn leave() {
    let mut resident = RESIDENT.lock();
    if *resident {
        crate::platform::sys::set_background_priority(false);
        *resident = false;
        log::info!("window open: normal priority");
    }
}

/// Whether Iris is in background mode (tests).
#[cfg(test)]
pub(crate) fn is_resident() -> bool {
    *RESIDENT.lock()
}
