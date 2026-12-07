//! Windows display placement for launcher and plugin popups.
use std::mem::size_of;
pub(crate) fn display_identity(d: &dyn gpui::PlatformDisplay) -> Option<(String, String)> {
    use windows::Win32::{
        Graphics::Gdi::{
            DISPLAY_DEVICEW, EnumDisplayDevicesW, GetMonitorInfoW, HMONITOR, MONITORINFOEXW,
        },
        UI::WindowsAndMessaging::EDD_GET_DEVICE_INTERFACE_NAME,
    };
    let mut monitor = MONITORINFOEXW::default();
    monitor.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    let mut device = DISPLAY_DEVICEW {
        cb: size_of::<DISPLAY_DEVICEW>() as u32,
        ..Default::default()
    };
    let text = |buf: &[u16]| {
        String::from_utf16_lossy(&buf[..buf.iter().position(|v| *v == 0).unwrap_or(buf.len())])
    };
    // SAFETY: GPUI display IDs are HMONITORs and monitor is a correctly sized output.
    let found = unsafe {
        GetMonitorInfoW(
            HMONITOR(u64::from(d.id()) as _),
            &raw mut monitor.monitorInfo,
        )
    };
    if found.as_bool()
        // SAFETY: monitor contains the Win32 device name and device is a writable output.
        && unsafe {
            EnumDisplayDevicesW(
                windows::core::PCWSTR(monitor.szDevice.as_ptr()),
                0,
                &raw mut device,
                EDD_GET_DEVICE_INTERFACE_NAME,
            )
        }
        .as_bool()
        && device.DeviceID[0] != 0
    {
        return Some((text(&device.DeviceID), text(&device.DeviceString)));
    }
    d.uuid().ok().map(|u| (u.to_string(), String::new()))
}

pub(crate) fn display(
    primary: bool,
    pinned: Option<&str>,
    cx: &gpui::App,
) -> Option<gpui::DisplayId> {
    if let Some(key) = pinned {
        return cx
            .displays()
            .into_iter()
            .find(|d| display_identity(d.as_ref()).is_some_and(|(id, _)| id == key))
            .map(|d| d.id());
    }
    monitor(primary)
}

pub(crate) fn monitor(primary: bool) -> Option<gpui::DisplayId> {
    use windows::Win32::{
        Foundation::POINT,
        Graphics::Gdi::{MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint, MonitorFromWindow},
        UI::WindowsAndMessaging::{GetCursorPos, GetForegroundWindow},
    };
    let mut point = POINT::default();
    // SAFETY: point is a writable POINT. (0, 0) lies on the primary display.
    let foreground = if primary || unsafe { GetCursorPos(&raw mut point) }.is_ok() {
        None
    } else {
        // SAFETY: this query has no pointer parameters.
        Some(unsafe { GetForegroundWindow() }).filter(|hwnd| !hwnd.0.is_null())
    };
    let handle = if let Some(window) = foreground {
        // SAFETY: Windows accepts an HWND obtained from GetForegroundWindow.
        unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTOPRIMARY) }
    } else {
        // SAFETY: both arguments are passed by value.
        unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTOPRIMARY) }
    };
    (!handle.is_invalid()).then(|| gpui::DisplayId::new(handle.0 as u64))
}

pub(crate) fn frame(
    id: gpui::DisplayId,
    width: f32,
    height: f32,
    position: u8,
) -> Option<crate::popup::ScreenRect> {
    use windows::Win32::{
        Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MONITORINFO},
        UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
    };
    let monitor = HMONITOR(u64::from(id) as _);
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let (mut dpi, mut vertical) = (96, 96);
    // SAFETY: monitor is a Windows HMONITOR and info is a writable output.
    if !unsafe { GetMonitorInfoW(monitor, &raw mut info) }.as_bool() {
        return None;
    }
    // SAFETY: both DPI outputs are writable for the duration of the call.
    let _ =
        unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &raw mut dpi, &raw mut vertical) };
    let r = info.rcWork;
    let screen = info.rcMonitor;
    if r.left >= r.right || r.top >= r.bottom {
        return None;
    }
    let w = ((width * dpi as f32 / 96.).ceil() as i32).clamp(1, (r.right - r.left).max(1));
    let h = ((height * vertical as f32 / 96.).ceil() as i32).clamp(1, (r.bottom - r.top).max(1));
    let inset = (24. * dpi as f32 / 96.).round() as i32;
    let left = match position {
        2 => r.left + inset,
        3 => r.right - inset - w,
        _ => screen.left + (screen.right - screen.left - w) / 2,
    };
    let top = if (1..=3).contains(&position) {
        r.top + inset
    } else {
        let anchor_h = (360. * vertical as f32 / 96.).round() as i32;
        screen.top + (screen.bottom - screen.top - anchor_h) / 2 - (r.bottom - r.top) / 16
    };
    Some(crate::popup::ScreenRect::new(
        left.clamp(r.left, r.right - w),
        top.clamp(r.top, (r.bottom - h).max(r.top)),
        w,
        h,
    ))
}

pub(crate) fn initial_bounds(
    id: Option<gpui::DisplayId>,
    width: gpui::Pixels,
    height: gpui::Pixels,
    position: u8,
    cx: &gpui::App,
) -> gpui::Bounds<gpui::Pixels> {
    if let Some(id) = id
        && let Some(rect) = frame(id, width.into(), height.into(), position)
    {
        let mut dpi = 96u32;
        let mut vertical = 96u32;
        // SAFETY: id is a valid HMONITOR and dpi outputs are writable.
        unsafe {
            let _ = windows::Win32::UI::HiDpi::GetDpiForMonitor(
                windows::Win32::Graphics::Gdi::HMONITOR(u64::from(id) as _),
                windows::Win32::UI::HiDpi::MDT_EFFECTIVE_DPI,
                &raw mut dpi,
                &raw mut vertical,
            );
        }
        let scale = (dpi as f32 / 96.).max(0.5);
        return gpui::Bounds::new(
            gpui::point(
                gpui::px(rect.left as f32 / scale),
                gpui::px(rect.top as f32 / scale),
            ),
            gpui::size(width, height),
        );
    }
    gpui::Bounds::centered(id, gpui::size(width, height), cx)
}

pub(crate) fn window_rect(hwnd: crate::shell::WindowRef) -> Option<crate::popup::ScreenRect> {
    use windows::Win32::{
        Foundation::{HWND, RECT},
        UI::WindowsAndMessaging::GetWindowRect,
    };
    let mut r = RECT::default();
    // SAFETY: r is a writable RECT. An expired window handle returns an error.
    unsafe { GetWindowRect(HWND(hwnd.raw() as _), &raw mut r) }.ok()?;
    Some(crate::popup::ScreenRect::new(
        r.left,
        r.top,
        r.right - r.left,
        r.bottom - r.top,
    ))
}

pub(crate) fn center_window(hwnd: crate::shell::WindowRef, frame: crate::popup::ScreenRect) {
    move_window(hwnd, frame);
    // On a DPI transition Windows synchronously supplies its own suggested rectangle.
    // Once that transition finishes, restore the requested physical size and center.
    if window_rect(hwnd).is_some_and(|actual| actual != frame) {
        move_window(hwnd, frame);
    }
}

fn move_window(hwnd: crate::shell::WindowRef, frame: crate::popup::ScreenRect) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos};
    // SAFETY: the HWND is borrowed from the launcher window. Windows rejects an expired handle.
    let _ = unsafe {
        SetWindowPos(
            HWND(hwnd.raw() as _),
            None,
            frame.left,
            frame.top,
            frame.width(),
            frame.height(),
            SWP_NOACTIVATE | SWP_NOZORDER,
        )
    };
}

/// Local clock fields consumed by the popup without Windows types in UI code.
#[cfg(feature = "plugins")]
pub(crate) struct LocalTime {
    pub year: u16,
    pub month: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
    pub second: u16,
    pub millisecond: u16,
}

#[cfg(feature = "plugins")]
pub(crate) fn local_now() -> LocalTime {
    // SAFETY: Windows returns a plain SYSTEMTIME by value.
    let now = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    LocalTime {
        year: now.wYear,
        month: now.wMonth,
        day: now.wDay,
        hour: now.wHour,
        minute: now.wMinute,
        second: now.wSecond,
        millisecond: now.wMilliseconds,
    }
}

pub(crate) fn show_error(message: &str) {
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    let message = windows::core::HSTRING::from(message);
    // SAFETY: the owned UTF-16 message and title remain live throughout the call.
    let _ = unsafe {
        MessageBoxW(
            None,
            &message,
            windows::core::w!("Iris"),
            MB_OK | MB_ICONERROR,
        )
    };
}
