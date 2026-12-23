//! Windows side of menus in their own windows (`popup.rs`): the monitors' work areas and scales,
//! moving a popup window, and letting the mouse through one that is fading out or beside its
//! panel.

use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{
    DWMNCRP_DISABLED, DWMNCRP_USEWINDOWSTYLE, DWMWA_NCRENDERING_POLICY,
    DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClientRect, GetWindowRect, SW_HIDE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER,
    SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetWindowPos, ShowWindow,
};
use windows::core::BOOL;

use crate::popup::{Monitor, ScreenRect};

#[cfg_attr(
    any(test, feature = "test-support"),
    expect(dead_code, reason = "tests place menus on monitors of their own")
)]
const fn screen_rect(rect: RECT) -> ScreenRect {
    ScreenRect {
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
    }
}

/// Every monitor with its work area (the screen minus the taskbar and docked bars) and scale.
#[cfg_attr(
    any(test, feature = "test-support"),
    expect(dead_code, reason = "tests place menus on monitors of their own")
)]
pub(crate) fn monitors() -> Vec<Monitor> {
    unsafe extern "system" fn each(monitor: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        // SAFETY: `data` is the `Vec` passed to `EnumDisplayMonitors` below, alive for the call.
        let list = unsafe { &mut *(data.0 as *mut Vec<Monitor>) };
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: `info` is a MONITORINFO with its size set; `monitor` comes from the enumeration.
        if unsafe { GetMonitorInfoW(monitor, &raw mut info) }.as_bool() {
            let (mut dpi, mut dpi_y) = (96, 96);
            // Ignored: when the DPI can't be read, the monitor counts as unscaled (96).
            // SAFETY: plain out parameters.
            let _ = unsafe {
                GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &raw mut dpi, &raw mut dpi_y)
            };
            list.push(Monitor {
                bounds: screen_rect(info.rcMonitor),
                work: screen_rect(info.rcWork),
                scale: dpi as f32 / 96.,
            });
        }
        BOOL(1)
    }
    let mut list: Vec<Monitor> = Vec::new();
    // Ignored: `list` holds every monitor the enumeration got to, which is all there is to use.
    // SAFETY: the callback only runs during the call and only touches `list`.
    let _ =
        unsafe { EnumDisplayMonitors(None, None, Some(each), LPARAM((&raw mut list) as isize)) };
    list
}

/// The standalone tray window can retain a native frame even without a title bar.
/// Measure it on the target monitor, in the same physical pixels as SetWindowPos.
pub(crate) fn frame_overhead(hwnd: isize) -> (i32, i32) {
    let hwnd = HWND(hwnd as _);
    let mut outer = RECT::default();
    let mut client = RECT::default();
    // SAFETY: outer is writable and an invalid handle returns an error.
    if unsafe { GetWindowRect(hwnd, &raw mut outer) }.is_err() {
        return (0, 0);
    }
    // SAFETY: client is writable and an invalid handle returns an error.
    if unsafe { GetClientRect(hwnd, &raw mut client) }.is_err() {
        return (0, 0);
    }
    (
        (outer.right - outer.left - (client.right - client.left)).max(0),
        (outer.bottom - outer.top - (client.bottom - client.top)).max(0),
    )
}

/// Puts popup window `hwnd` at `frame` (physical screen pixels) and shows it, without activating
/// it. Run from a task, not while GPUI is drawing or dispatching: the window answers the move
/// right away.
pub fn move_popup(hwnd: isize, frame: ScreenRect) {
    place_popup(hwnd, frame, true);
}

/// Fits a hidden popup before presenting its first frame.
pub(crate) fn size_popup(hwnd: isize, frame: ScreenRect) {
    place_popup(hwnd, frame, false);
}

fn place_popup(hwnd: isize, frame: ScreenRect, show: bool) {
    let flags = SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER;
    // SAFETY: a stale handle only makes the call fail.
    let moved = unsafe {
        SetWindowPos(
            HWND(hwnd as _),
            None,
            frame.left,
            frame.top,
            frame.width(),
            frame.height(),
            if show { flags | SWP_SHOWWINDOW } else { flags },
        )
    };
    // Logged only: a popup closed meanwhile has a stale handle, and there is nothing to retry.
    if let Err(err) = moved {
        log::debug!("could not move a popup window: {err}");
    }
}

/// Shows the prepared popup without moving, resizing, or taking focus.
pub(crate) fn show_popup(hwnd: isize) {
    // SAFETY: position and size are ignored and a stale window handle is rejected by Windows.
    let _ = unsafe {
        SetWindowPos(
            HWND(hwnd as _),
            None,
            0,
            0,
            0,
            0,
            SWP_NOMOVE
                | SWP_NOSIZE
                | SWP_NOACTIVATE
                | SWP_NOZORDER
                | SWP_NOOWNERZORDER
                | SWP_SHOWWINDOW,
        )
    };
}

pub(crate) fn hide_popup(hwnd: isize) {
    // SAFETY: Windows rejects a stale handle.
    let _ = unsafe { ShowWindow(HWND(hwnd as _), SW_HIDE) };
}

/// Iris already animates this popup. A second DWM transition can keep the old frame on screen.
pub(crate) fn disable_popup_system_transition(hwnd: isize) {
    let disabled = BOOL(1);
    // SAFETY: DWM copies the BOOL during this call.
    let _ = unsafe {
        DwmSetWindowAttribute(
            HWND(hwnd as _),
            DWMWA_TRANSITIONS_FORCEDISABLED,
            (&raw const disabled).cast(),
            size_of_val(&disabled) as u32,
        )
    };
}

/// Lets the mouse through popup window `hwnd` to Iris's window below it (a menu fading out).
pub(crate) fn pass_mouse_through(hwnd: isize) {
    gpui_windows::set_popup_mouse_passthrough(hwnd, true);
}

/// Makes only `area` of popup window `hwnd` (its client area's physical pixels, here the panel)
/// take the mouse: presses and moves on the rest of it (the room around the panel for its
/// shadow) go to the window below it, as if the popup weren't there.
pub(crate) fn set_hit_area(hwnd: isize, area: ScreenRect) {
    gpui_windows::set_popup_hit_area(hwnd, Some((area.left, area.top, area.right, area.bottom)));
}

/// Hide DWM's fixed shadow while the app animates the panel inside this window.
pub(crate) fn dropdown_frame(hwnd: isize, visible: bool) {
    let policy = if visible {
        DWMNCRP_USEWINDOWSTYLE
    } else {
        DWMNCRP_DISABLED
    };
    // SAFETY: DWM copies the attribute value before returning.
    let _ = unsafe {
        DwmSetWindowAttribute(
            HWND(hwnd as _),
            DWMWA_NCRENDERING_POLICY,
            (&raw const policy).cast(),
            size_of_val(&policy) as u32,
        )
    };
}

/// Applies Windows 11 rounded corners and Acrylic blur behind popup window `hwnd`.
pub(crate) fn configure_acrylic_popup(hwnd: isize, dark: bool) {
    gpui_windows::configure_acrylic_popup(hwnd, dark);
}

/// Clears Acrylic blur on popup window `hwnd` while a dismissed menu fades out.
pub(crate) fn clear_popup_backdrop(hwnd: isize) {
    gpui_windows::clear_popup_backdrop(hwnd);
}
/// Where the client area of window `hwnd` starts on the screen (physical pixels), as the system
/// has it now; `None` for a window that is gone. One call without a message to the window: cheap
/// enough for every pointer move over a menu.
#[cfg_attr(
    any(test, feature = "test-support"),
    expect(dead_code, reason = "tests place windows where GPUI says")
)]
pub(crate) fn client_origin(hwnd: isize) -> Option<(i32, i32)> {
    use windows::Win32::{Foundation::POINT, Graphics::Gdi::ClientToScreen};
    let mut at = POINT::default();
    // SAFETY: `at` is a valid in/out pointer; a stale handle only makes the call fail.
    unsafe { ClientToScreen(HWND(hwnd as _), &raw mut at) }
        .as_bool()
        .then_some((at.x, at.y))
}
