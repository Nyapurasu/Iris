//! "Open folders in Iris": what the system's file manager would have shown, handed to Iris
//! (Windows: `windows/takeover.rs` and the app's folder handler).

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use iris_core::takeover::Target;

/// A folder to show in Iris.
pub struct OpenRequest {
    /// The folder, the Recycle Bin or Home.
    pub target: Target,
    /// File names to select (items directly in the folder).
    pub select: Vec<String>,
    /// Thread of the Explorer window being replaced; it owns the foreground until it goes.
    pub explorer_thread: u32,
    /// From the early path (#285): File Explorer's launcher was ended, no window to replace. The
    /// tab it opens is marked, and a File Explorer window on the same target that comes anyway
    /// (the launcher had handed it over already) shows in that tab while it still shows it.
    pub early: bool,
    /// On the network from the early path, or on a drive only File Explorer sees: nobody looked
    /// whether the folder is there. Iris checks
    /// it off the UI thread first, answers `false` when it is not a folder it can list (File
    /// Explorer then gets it back), and opens nothing once `reply` is no longer awaited (no answer
    /// in time: File Explorer has it already).
    pub unchecked: bool,
    /// Answered `true` once Iris has a window for it; Explorer's window is closed only then.
    pub reply: flume::Sender<bool>,
    /// Set before restoring Explorer on timeout so a queued UI request cannot open it twice.
    /// Early launches have no window to restore and leave this clear.
    pub explorer_kept: Arc<AtomicBool>,
}
