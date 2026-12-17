//! The notification area icon of the resident Iris (Windows: `platform/src/windows/tray.rs`): what
//! it can ask of Iris ([`TrayCommand`]) and the calls that show it and keep its menu current.

pub(crate) use iris_platform::tray::TrayCommand;

// Showing or hiding the icon, the menu's "Open folders in Iris" check mark and update entry, and
// taking the icon away before Iris quits
#[cfg(all(windows, feature = "plugins"))]
pub(crate) use super::windows::tray::set_plugins;
#[cfg(windows)]
pub(crate) use super::windows::tray::{remove, set_takeover, set_update, set_visible};

// A notification of the system's (a title and a line of text), shown from the icon
#[cfg(not(windows))]
pub(crate) use super::unported::tray::notify;
#[cfg(windows)]
pub(crate) use super::windows::tray::notify;

/// Sets up the command receiver (once); the icon is shown separately with [`set_visible`]. UI
/// thread.
#[cfg(windows)]
pub(crate) fn install() -> Option<flume::Receiver<TrayCommand>> {
    super::windows::tray::install(labels, !crate::update::installed_by_setup())
}

/// The menu's words in the current language; `update` is the version of an update found.
#[cfg(windows)]
fn labels(update: Option<&str>) -> super::windows::tray::Labels {
    use rust_i18n::t;
    super::windows::tray::Labels {
        open: t!("tray.open").into_owned(),
        takeover: t!("tray.takeover").into_owned(),
        quit: t!("tray.quit").into_owned(),
        update: update.map(|version| t!("tray.update", version = version).into_owned()),
    }
}

#[cfg(windows)]
pub(crate) use iris_platform::windows::tray::{fallback_menu, menu_items, send};
