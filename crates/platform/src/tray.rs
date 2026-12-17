//! The notification area icon of the resident Iris (Windows: `windows/tray.rs`): what it can
//! ask of Iris.

/// What the icon or its menu asks for; queued for the UI thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayCommand {
    /// Open the themed menu at the physical screen coordinates.
    #[cfg(windows)]
    Menu(i32, i32),
    /// Open a new window
    Open,
    /// Switch "Open folders in Iris" (the setting) on or off
    ToggleTakeover,
    /// Quit Iris
    Quit,
    /// Show the update that was found (its notes and Download)
    Update,
    /// A command registered by a plugin.
    #[cfg(feature = "plugin-tray")]
    Plugin(usize),
}
