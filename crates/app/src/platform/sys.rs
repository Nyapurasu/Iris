//! System queries the rest of Iris makes, one implementation per operating system with the same
//! signatures (no trait object: tests don't replace these). Grouped as in the port plan.

#[cfg(windows)]
pub(crate) use iris_platform::windows::creation::{
    capture as capture_removals, single as single_removal, unchanged as creation_unchanged,
    write_new,
};
#[cfg(all(windows, test))]
pub(crate) use iris_platform::windows::long_path::create as create_for_test;
#[cfg(windows)]
pub(crate) use iris_platform::windows::long_path::rename as move_extracted;

// The current user's SID as text (`None` when it can't be read)
#[cfg(windows)]
pub(crate) use iris_indexd::sec::current_user_sid;

// The whole-computer search service (Windows: iris-indexd, `iris.exe --indexd`): whether it is
// installed and its version, its journal of the drives' changes and file tables, and whose
// profile folders it lists without contents
#[cfg(windows)]
pub(crate) use iris_indexd::client::{
    ServiceJournal as SearchServiceJournal, installed as search_service_installed,
    installed_version as search_service_version, profiles as search_service_profiles,
};

// Remote places: where remembered passwords go (Windows: Credential Manager), and phones and
// other portable devices (Windows: WPD)
#[cfg(windows)]
pub(crate) use iris_remote::{
    creds::CredentialManager as SystemSecrets, wpd::Wpd as SystemPortable,
};

// Text: bytes in a code page to and from Unicode (`None`: a character has no place in it), and
// an indirect string such as `@%SystemRoot%\system32\shell32.dll,-21769` resolved (empty when it
// can't be)
#[cfg(windows)]
pub(crate) use super::windows::text::{
    decode as decode_code_page, encode as encode_code_page,
    resolve_indirect as resolve_indirect_string,
};

// Locale
#[cfg(windows)]
pub(crate) use super::windows::{system_display_locale, text_locale, ui_locale, user_locale_name};

#[cfg(windows)]
pub(crate) use iris_platform::windows::memory::run_low_memory_watch;

// System UI preferences
#[cfg(windows)]
pub(crate) use super::windows::menu::keyboard_cues_always;
#[cfg(all(windows, not(test)))]
pub(crate) use super::windows::system_item_checkboxes;
#[cfg(windows)]
pub(crate) use super::windows::{
    double_click_time, mouse_hover_time, pointer_is_touch_or_pen, refresh_ui_settings,
    set_dark_frame, supports_mica, sync_ui_settings, system_accent,
};
#[cfg(all(windows, not(test)))]
pub(crate) use iris_platform::windows::wheel_lines_per_notch;
#[cfg(any(not(windows), test))]
pub(crate) fn system_item_checkboxes() -> bool {
    false
}

// Iris's own windows
// Requests other programs send to one of Iris's windows (Windows: `WM_COPYDATA`), answered with
// the handler's bytes, and Iris's windows front to back (their HWNDs)
#[cfg(windows)]
pub(crate) use super::windows::windows_front_to_back;
#[cfg(windows)]
pub(crate) use super::windows::{
    bring_to_front, current_desktop_filter, move_window, restore_window, stack_windows,
};
#[cfg(windows)]
pub(crate) use gpui_windows::set_copydata_handler as serve_window_requests;
// Whether the window in front on the desktop is one of Iris's (elsewhere than on Windows, GPUI's
// active window says it)
#[cfg(not(windows))]
pub(crate) use super::unported::sys::owns_foreground;
#[cfg(windows)]
pub(crate) use super::windows::process::owns_foreground;
// Iris's identity on the taskbar: the process takes it before its first window, and each window
// as it opens, so that a pin starts a plain Iris (#589)
#[cfg(windows)]
pub(crate) use super::windows::{label_app_window, take_taskbar_identity};

// Process and system
// Whether the system is shutting down, and whether the network connection is metered
#[cfg(windows)]
pub(crate) use super::windows::{
    background_work_ok, clock, lower_io_priority, open_in_explorer, run_elevated, windows_version,
};
#[cfg(windows)]
pub(crate) use super::windows::{connection_metered, shutting_down};

// Drives
#[cfg(windows)]
pub(crate) use super::windows::eject::{index_disk_times, index_volume, seeks as drive_seeks};
#[cfg(windows)]
pub(crate) use super::windows::{dos_device, fixed_drive_roots, network_drive_roots};
// Whether a path is on the network (a UNC path or a mapped drive), without network access
#[cfg(windows)]
pub(crate) use super::windows::is_network_path;

// Network: where a mapped drive points, whether a server answers
#[cfg(windows)]
pub(crate) use super::windows::net::{WinNetProbe as SystemNetProbe, is_windows_share};

// File operations: the settings for the fast paths, and drops that stand for virtual files
#[cfg(windows)]
pub(crate) use super::windows::fast_copy::set_enabled as set_fast_copy;
#[cfg(windows)]
pub(crate) use super::windows::fast_recycle::set_enabled as set_fast_recycle;
#[cfg(windows)]
pub(crate) use super::windows::is_virtual_drop;
#[cfg(windows)]
pub(crate) use iris_platform::windows::shell_new::reserve_target as reserve_shell_new;
// Drops for the shell's drop target (a source naming no files, #553): which they are, and handing
// the one being handled on
#[cfg(windows)]
pub(crate) use super::windows::{drop_for_shell, is_shell_drop};
// A program's placeholder folders let go on a folder: copied through the shell's copy engine before
// the drop returns, for the program's copy hook to see where (#699)
#[cfg(not(windows))]
pub(crate) use super::port::sys::copy_placeholders;
#[cfg(windows)]
pub(crate) use super::windows::placeholders::copy_placeholders;
// The menu host's side of a drop for the shell: dropping the marshaled data object on the folder
#[cfg(windows)]
pub(crate) use super::windows::shell_drop::drop_on_folder as drop_marshaled_on_folder;
// The menu host's side of ejecting an optical drive: the shell's `eject` verb on the drive
#[cfg(windows)]
pub(crate) use super::windows::eject::eject_with_shell_verb;
// The virtual files of the drop being handled (`None`: nothing to read), and setting a thread up
// to read and write them, or the clipboard's
#[cfg(windows)]
pub(crate) use super::windows::take_virtual_drop;
#[cfg(windows)]
pub(crate) use super::windows::{cancel_source_calls, clipboard_thread, drop_thread};
// Drags from other programs: what a drop where the cursor is would do, shown on the cursor (while
// a drag move is handled), and whether the drag's source allows an effect (true with no such drag)
#[cfg(windows)]
pub(crate) use super::windows::{drop_allows, show_drop_effect};
// Drags from other programs: whether a drop where the cursor is can start before the files are
// there (while a drag move is handled), and asking for them in the background as it is dropped
// (`None`: they are there, or this drop can't wait)

#[cfg(windows)]
pub(crate) use super::windows::late_drop::{files_after_drop, let_drop_wait};
// Drags from other programs: whether the one under way is made with the right button, whose drop
// asks what to do (false with no such drag)
#[cfg(windows)]
pub(crate) use super::windows::dropped_with_right_button;
#[cfg(all(windows, test))]
pub(crate) use super::windows::set_right_button_drop;
// Tests: what the drag from another program allows (copy, move, link)
#[cfg(all(windows, test))]
pub(crate) use super::windows::set_drop_allowed;
// Tests: the copies of a program's placeholder folders through the shell, recorded instead of made
#[cfg(all(windows, test))]
pub(crate) use super::windows::placeholders::{record_placeholder_copies, take_placeholder_copies};
// Tests: what the cursor of a drag from another program last showed
#[cfg(all(windows, test))]
pub(crate) use super::windows::take_shown_drop_effect;
// Runs `f` on a thread of its own set up as the system's file operations need (Windows: a
// single-threaded apartment for the copy engine, #461), and waits for it
#[cfg(windows)]
pub(crate) use super::windows::fileops::run_on_sta as run_on_file_op_thread;

// Whether a program has a file open (opening it without sharing fails)
#[cfg(windows)]
pub(crate) use super::windows::file_in_use;
// Tests: sets all of a file's times, the creation time included
#[cfg(all(windows, test))]
pub(crate) use super::windows::set_file_times;

// The HTTP transport for WebDAV (`None`: there is none here; why is logged)
#[cfg(windows)]
pub(crate) use super::windows::webdav_transport;

// Cloud files: whether the system's cloud file API is there
#[cfg(windows)]
pub(crate) use super::windows::cloud::available as cloud_files_available;

// The room left on the drive holding a folder (extracting stops before it fills a drive)

// Tests: a temp folder whose path is longer than `MAX_PATH`, and the profile folder's label.
#[cfg(all(windows, test))]
pub(crate) use super::windows::{long_tempdir, profile_label};

// Iris's process: what the system needs as it starts and before it ends
#[cfg(windows)]
pub(crate) use super::windows::{before_background, before_quit};
// The platform's one-shot helper commands of iris.exe (`None`: not one of them)
#[cfg(windows)]
pub(crate) use super::windows::fast_recycle::warm_up as warm_up_recycle_bin;
#[cfg(windows)]
pub(crate) use super::windows::run_helper;

// Iris's process: how it was started. A copy started with rights or restrictions the desktop's
// programs don't have (Windows: as administrator alone, or with the RedirectionGuard an installer
// passed on) starts again through the desktop shell; `RELAUNCHED_ARG` marks that copy.
#[cfg(windows)]
pub(crate) use super::windows::elevation::{
    Plan as ElevationPlan, desktop_user_light_theme, plan as elevation_plan, start_unelevated,
};
#[cfg(windows)]
pub(crate) use super::windows::redirection_guard::{
    FROM_SETUP_ARG, RELAUNCHED_ARG, remembered_policy as remembered_redirection_policy,
    restart_outside_setup, restart_unguarded,
};

// Iris's processes: priority and memory while waiting in the background, and starting helpers
#[cfg(windows)]
pub(crate) use super::windows::process::{
    allow_foreground, as_background_helper, attach_parent_console, cap_working_set, end_with_arke,
    has_visible_window, lift_working_set_cap, memory_use, on_crash, process_running,
    set_background_priority, set_memory_priority_low, set_thread_background_priority,
    start_background_helper, trim_working_set, wait_for_process, without_any_console,
    without_console,
};
#[cfg(all(windows, test))]
pub(crate) use super::windows::process::{in_helper_job, process_alive};

// Thumbnails made in this process (`thumb_host.rs` runs these in its helper process): a video's,
// as the system's file manager shows it, and a PDF page. Test builds fake what the host makes.
#[cfg(all(windows, not(test)))]
pub(crate) use super::windows::icons::{
    folder_thumbnail as make_folder_thumbnail, shell_thumbnail as make_shell_thumbnail,
};
#[cfg(all(windows, not(test)))]
pub(crate) use super::windows::pdf::render_page as render_pdf_page;
// A video's or audio file's details (frame size, length, bitrate) from the system's property
// handlers, which `thumb_host.rs` also keeps out of Iris's process.
#[cfg(all(windows, not(test)))]
pub(crate) use iris_platform::windows::media_info::media_details as read_media_details;

// Video in Quick Look (#37): closing a closed video's texture handles, and the player
// `video_host.rs` runs in its helper process with the 1 ms timer it plays by (test builds play
// with a fake player)
#[cfg(all(windows, not(test)))]
pub(crate) use iris_platform::windows::video::Player as VideoPlayer;
#[cfg(windows)]
pub(crate) use iris_platform::windows::video::{
    OpenRequest as VideoOpenRequest, Opened as VideoOpened, PlayerEvent as VideoEvent,
    close_shared_handle, precise_timer as precise_video_timer,
};

// Iris's own pipe: the resident process listens on it, later launches send it what to open
#[cfg(windows)]
pub(crate) use super::windows::pipe::{
    Listener, ask, listen, process_exe, quit_resident_of, resident_exists, send, serve,
};

// OS strings as the system's 16-bit units, exactly (protocols, the command line), and the
// command line as the system passed it
#[cfg(windows)]
pub(crate) use super::windows::{os_str_to_wide, os_string_from_wide, raw_command_line};

// Drives and devices coming and going
#[cfg(windows)]
pub(crate) use super::windows::devnotify::start as watch_drives;

// The taskbar's list of pinned and recent folders
#[cfg(windows)]
pub(crate) use super::windows::update_jump_list;

// What the system calls a file type, and the icon it registered for it
#[cfg(windows)]
pub(crate) use super::windows::dragimage::{registered_default_icon, registered_type_name};

// OS services shared by file tools, previews, the launcher and helper processes.
#[cfg(windows)]
pub(crate) use super::windows::{
    copy_zone, drag_archive, menu_parts::blocked_extensions, packaged::commands_kept, popup_input,
    read_shortcut, read_zone, uninstall_cleanup::archive_cache, write_zone,
};
#[cfg(all(windows, debug_assertions))]
pub(crate) use iris_platform::windows::process::ensure_debug_console;
#[cfg(windows)]
pub(crate) use iris_platform::windows::{
    bitlocker, foreground_file_process, process::local_log_time,
    shell_new::prefetch as prefetch_new_items, virtual_drop::ask_for_files,
};

#[cfg(windows)]
pub(crate) fn ansi_code_page() -> u32 {
    // SAFETY: GetACP has no preconditions.
    unsafe { windows::Win32::Globalization::GetACP() }
}

#[cfg(windows)]
pub(crate) fn handle_is_running(handle: &std::os::windows::io::OwnedHandle) -> Option<bool> {
    use std::os::windows::io::AsRawHandle as _;
    use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows::Win32::System::Threading::WaitForSingleObject;
    // SAFETY: the process handle remains owned by the edit session during the query.
    match unsafe { WaitForSingleObject(HANDLE(handle.as_raw_handle()), 0) } {
        WAIT_TIMEOUT => Some(true),
        WAIT_OBJECT_0 => Some(false),
        _ => None,
    }
}

#[cfg(windows)]
pub(crate) use windows::Win32::Foundation::SYSTEMTIME as LocalTime;
#[cfg(windows)]
pub(crate) fn local_now() -> LocalTime {
    // SAFETY: GetLocalTime has no preconditions.
    unsafe { windows::Win32::System::SystemInformation::GetLocalTime() }
}
#[cfg(windows)]
pub(crate) fn local_time(time: std::time::SystemTime) -> Option<LocalTime> {
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    let ticks = iris_core::time::filetime_from_system_time(time)?;
    let ft = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    // SAFETY: pure conversion on valid stack structs.
    unsafe { FileTimeToSystemTime(&raw const ft, &raw mut utc) }.ok()?;
    // SAFETY: pure timezone conversion using OS timezone data.
    unsafe { SystemTimeToTzSpecificLocalTime(None, &raw const utc, &raw mut local) }.ok()?;
    Some(local)
}

#[cfg(windows)]
pub(crate) use iris_platform::windows::{
    ElevateError, dragimage::full_bin_icon, recycle::has_items as bin_has_items,
    takeover::shift_down,
};

pub(crate) fn system_text_scale() -> u32 {
    #[cfg(windows)]
    {
        use windows::Win32::System::Registry::HKEY_CURRENT_USER;
        super::windows::read_reg_dword(
            HKEY_CURRENT_USER,
            r"Software\Microsoft\Accessibility",
            "TextScaleFactor",
        )
        .unwrap_or(100)
        .clamp(100, 225)
    }
    #[cfg(not(windows))]
    {
        100
    }
}

#[cfg(windows)]
pub(crate) use super::windows::{sharing_sheet, tag_identity};

/// Says whether a drop where the cursor is can start before its files are there: they always are
/// here.
#[cfg(not(windows))]
pub(crate) fn let_drop_wait(_may: bool) {}

/// The files of the drop being handled, asked for in the background: they are there already.
#[cfg(not(windows))]
pub(crate) fn files_after_drop<T>(
    _hold: impl FnOnce(Vec<std::path::PathBuf>) -> T + Send + 'static,
) -> Option<flume::Receiver<T>> {
    None
}
