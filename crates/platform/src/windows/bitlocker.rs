//! Detects locked BitLocker drives and opens the Windows password or recovery UI.

mod password;
pub use password::{HELPER_ARG, UnlockSession, run_helper};

use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::OnceLock;

use windows::Win32::Foundation::{FVE_E_LOCKED_VOLUME, HWND, PROPERTYKEY, WAIT_OBJECT_0};
use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW};
use windows::Win32::System::Diagnostics::Debug::{
    SEM_FAILCRITICALERRORS, SetThreadErrorMode, THREAD_ERROR_MODE,
};
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::Win32::UI::Shell::PropertiesSystem::PSGetPropertyKeyFromName;
use windows::Win32::UI::Shell::{
    IShellItem2, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS,
    SHCreateItemFromParsingName, SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, Owned, PCWSTR, w};

use crate::error::PlatformError;
use crate::types::WindowRef;
use crate::windows::fileops::Com;

fn drive_root(path: &Path) -> Option<PathBuf> {
    let mut components = path.components();
    let Component::Prefix(prefix) = components.next()? else {
        return None;
    };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
        return None;
    };
    (components.next() == Some(Component::RootDir))
        .then(|| PathBuf::from(format!("{}:\\", char::from(letter))))
}

fn volume_info(root: &HSTRING) -> windows::core::Result<()> {
    // SAFETY: root is a NUL-terminated drive root. No output buffers are requested.
    unsafe { GetVolumeInformationW(root, None, None, None, None, None) }
}

/// Whether a local path is on a drive locked by BitLocker. A normal ACL failure does not imply
/// BitLocker. Windows selects its own `unlock-bde` verb when this drive property equals 6.
pub fn locked(path: &Path) -> bool {
    let Some(path) = drive_root(path) else {
        return false;
    };
    let root = HSTRING::from(path.as_os_str());
    // SAFETY: root is a NUL-terminated drive root.
    let drive_type = unsafe { GetDriveTypeW(&root) };
    // SAFETY: GetLogicalDrives reads the current drive mask and takes no arguments.
    let drives = unsafe { GetLogicalDrives() };
    let letter = path.to_string_lossy().as_bytes()[0].to_ascii_uppercase();
    let listed_removable = drive_type <= 1 && drives & (1 << (letter - b'A')) != 0;
    if !(super::icons::is_local_drive_type(drive_type) || listed_removable) {
        return false;
    }
    // Empty removable slots can reach this probe too. Keep the Windows media prompt quiet.
    let mut previous = THREAD_ERROR_MODE(0);
    // SAFETY: modifies only this background thread and writes to a live out parameter.
    let changed = unsafe { SetThreadErrorMode(SEM_FAILCRITICALERRORS, Some(&raw mut previous)) };
    let locked = locked_volume(&root);
    if changed.is_ok() {
        // SAFETY: restores this thread's prior error mode.
        let _ = unsafe { SetThreadErrorMode(previous, None) };
    }
    locked
}

fn locked_volume(root: &HSTRING) -> bool {
    static KEY: OnceLock<Option<PROPERTYKEY>> = OnceLock::new();
    if volume_info(root).is_err_and(|err| err.code() == FVE_E_LOCKED_VOLUME) {
        return true;
    }
    if !super::dll::system_dll("propsys.dll") {
        return false;
    }
    let Ok(_com) = Com::init() else { return false };
    let Some(key) = KEY.get_or_init(|| {
        let mut key = PROPERTYKEY::default();
        // SAFETY: key is a writable property key and its name is a literal.
        unsafe { PSGetPropertyKeyFromName(w!("System.Volume.BitLockerProtection"), &raw mut key) }
            .ok()?;
        Some(key)
    }) else {
        return false;
    };
    // SAFETY: COM is initialized and root is a NUL-terminated drive root.
    let item: windows::core::Result<IShellItem2> =
        unsafe { SHCreateItemFromParsingName(PCWSTR(root.as_ptr()), None) };
    item.is_ok_and(|item| {
        // SAFETY: the item is live on its COM thread and the key is static.
        unsafe { item.GetUInt32(key) }.is_ok_and(|status| status == 6)
    })
}

/// Lets Windows ask for the drive's password. Waits on the worker for the native prompt to
/// close; returns true only when Windows can read the volume again.
pub fn unlock(path: &Path, owner: Option<WindowRef>) -> Result<bool, PlatformError> {
    let drive = drive_root(path).ok_or(PlatformError::Unsupported)?;
    let root = HSTRING::from(drive.as_os_str());
    if volume_info(&root).is_ok() && !locked(&drive) {
        return Ok(true);
    }
    super::takeover::hand_drive_to_explorer(&drive);
    let com = Com::init()?;
    let mut request = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_NOCLOSEPROCESS | SEE_MASK_FLAG_NO_UI,
        hwnd: HWND(owner.map_or(std::ptr::null_mut(), |window| window.raw() as _)),
        lpVerb: w!("unlock-bde"),
        lpFile: PCWSTR(root.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: COM is initialized and the request and its strings outlive the call.
    if unsafe { ShellExecuteExW(&raw mut request) }.is_err() {
        return super::takeover::reveal_in_explorer(&drive, false).map(|()| false);
    }
    drop(com);
    if !request.hProcess.is_invalid() {
        // SAFETY: SEE_MASK_NOCLOSEPROCESS transfers ownership of this handle to the caller.
        let process = unsafe { Owned::new(request.hProcess) };
        // SAFETY: the handle is valid for the duration of this wait on a background thread.
        if unsafe { WaitForSingleObject(*process, 5 * 60 * 1000) } != WAIT_OBJECT_0 {
            return Ok(false);
        }
    }
    Ok(volume_info(&root).is_ok() && !locked(&drive))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unlock_targets_only_absolute_drive_paths() {
        assert_eq!(
            drive_root(Path::new(r"D:\secret\file")),
            Some(PathBuf::from(r"D:\"))
        );
        assert_eq!(
            drive_root(Path::new(r"\\?\D:\secret")),
            Some(PathBuf::from(r"D:\"))
        );
        assert_eq!(drive_root(Path::new(r"D:secret")), None);
        assert_eq!(drive_root(Path::new(r"\\host\folder")), None);
    }
}
