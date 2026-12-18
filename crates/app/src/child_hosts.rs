//! The hidden helper processes `iris.exe` also runs as: the menu, video thumbnail and
//! video player hosts.

use std::time::Duration;

use crate::{platform, shell_host, thumb_host, video_host};

/// `iris.exe --thumb-host`: the video thumbnail process (see `thumb_host.rs`). No window, no
/// residency or settings.
pub(crate) fn run_thumb_host() -> bool {
    if std::env::args_os()
        .nth(1)
        .is_none_or(|a| a != thumb_host::HOST_ARG)
    {
        return false;
    }
    thumb_host::run();
    true
}

/// `iris.exe --video-host`: plays Quick Look's videos (see `video_host.rs`). No window, no
/// residency or settings.
pub(crate) fn run_video_host() -> bool {
    if std::env::args_os()
        .nth(1)
        .is_none_or(|a| a != video_host::HOST_ARG)
    {
        return false;
    }
    video_host::run();
    true
}

/// `iris.exe --shell-host`: the menu process. No window, no residency or settings; only serves menu
/// requests from Iris.
pub(crate) fn run_shell_host() -> bool {
    if std::env::args_os()
        .nth(1)
        .is_none_or(|a| a != shell_host::HOST_ARG)
    {
        return false;
    }
    rust_i18n::set_locale(&platform::sys::ui_locale());
    shell_host::run();
    true
}

/// Start the "More options" menu process early (it reads the menu once) so the first right-click
/// doesn't wait.
pub(crate) fn prewarm_shell_host() {
    let _ = std::thread::Builder::new()
        .name("shell-host-prewarm".into())
        .spawn(|| {
            std::thread::sleep(Duration::from_secs(1));
            shell_host::prewarm();
            let _ = crate::platform::sys::commands_kept();
            let _ = crate::platform::sys::blocked_extensions();
        });
}

/// Whether the kinds of items right-clicked last may be kept for the next start, when the menu
/// process warms up with them.
#[cfg(windows)]
pub(crate) fn keep_menu_kinds(keep: bool) {
    shell_host::keep_kinds(keep);
}
