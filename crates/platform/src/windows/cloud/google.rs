//! Google Drive for desktop exposes state through Explorer overlay handlers, including on
//! mirrored folders that do not participate in the Windows Cloud Files API.

use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use iris_core::entry::CloudStatus;
use windows::Win32::Foundation::S_OK;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
use windows::Win32::UI::Shell::IShellIconOverlayIdentifier;
use windows::core::{GUID, HSTRING, Interface, Owned, PCWSTR};

use crate::types::CloudItem;
use crate::windows::{read_reg_string, reg_subkeys};

// Check transient/problem states before availability in case more than one handler matches.
const HANDLERS: [(&str, GUID, CloudStatus); 4] = [
    (
        "GoogleDriveMirrorBlacklistedOverlayIconHandler",
        GUID::from_u128(0x51ef1569_67ee_4ad6_9646_e726c3ffc8a2),
        CloudStatus::NotSynced,
    ),
    (
        "GoogleDriveProgressOverlayIconHandler",
        GUID::from_u128(0xc973da94_cbdf_4e77_81d1_e5b794fbd146),
        CloudStatus::Syncing,
    ),
    (
        "GoogleDriveCloudOverlayIconHandler",
        GUID::from_u128(0xa8e52322_8734_481d_a7e2_27b309ef8d56),
        CloudStatus::OnlineOnly,
    ),
    (
        "GoogleDrivePinnedOverlayIconHandler",
        GUID::from_u128(0xcfe8b367_77a7_41d7_9c90_75d16d7dc6b6),
        CloudStatus::Pinned,
    ),
];

fn handlers() -> &'static [(GUID, CloudStatus)] {
    const KEY: &str =
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\ShellIconOverlayIdentifiers";
    static REGISTERED: OnceLock<Vec<(GUID, CloudStatus)>> = OnceLock::new();
    REGISTERED.get_or_init(|| {
        let names = reg_subkeys(HKEY_LOCAL_MACHINE, KEY);
        HANDLERS
            .iter()
            .filter_map(|(name, id, state)| {
                // Google prefixes its keys with spaces to set their priority in Explorer.
                let key = names
                    .iter()
                    .find(|key| key.trim_start().eq_ignore_ascii_case(name))?;
                let value = read_reg_string(HKEY_LOCAL_MACHINE, &format!(r"{KEY}\{key}"), "")?;
                let expected = format!("{{{id:?}}}");
                value
                    .eq_ignore_ascii_case(&expected)
                    .then_some((*id, *state))
            })
            .collect()
    })
}

pub(super) fn available() -> bool {
    if handlers().is_empty() {
        return false;
    }
    // Check on demand only. If the client is shut down, skip per-file shell calls entirely.
    static RUNNING: parking_lot::Mutex<Option<(Instant, bool)>> = parking_lot::Mutex::new(None);
    let mut cached = RUNNING.lock();
    if let Some((time, running)) = *cached
        && time.elapsed() < Duration::from_secs(5)
    {
        return running;
    }
    let running = client_running().unwrap_or(true);
    *cached = Some((Instant::now(), running));
    running
}

fn client_running() -> Option<bool> {
    // SAFETY: this flag asks for a read-only list of processes and ignores the process id.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }.ok()?;
    // SAFETY: the successful call returned a handle owned by this function.
    let snapshot = unsafe { Owned::new(snapshot) };
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: `entry` has its required size and `snapshot` is an open process snapshot.
    unsafe { Process32FirstW(*snapshot, &raw mut entry) }.ok()?;
    loop {
        let name = entry
            .szExeFile
            .split(|c| *c == 0)
            .next()
            .unwrap_or_default();
        if String::from_utf16_lossy(name).eq_ignore_ascii_case("GoogleDriveFS.exe") {
            return Some(true);
        }
        // SAFETY: `entry` and `snapshot` remain valid for the next entry.
        if unsafe { Process32NextW(*snapshot, &raw mut entry) }.is_err() {
            return Some(false);
        }
    }
}

pub(super) fn items(dir: &Path, items: &[CloudItem]) -> Vec<(Arc<str>, CloudStatus)> {
    let handlers: Vec<(IShellIconOverlayIdentifier, CloudStatus)> = handlers()
        .iter()
        .filter_map(|(id, state)| {
            // SAFETY: COM is initialized on this worker; only the registered Google CLSIDs are used.
            let handler = unsafe { CoCreateInstance(id, None, CLSCTX_INPROC_SERVER) }.ok()?;
            Some((handler, *state))
        })
        .collect();
    items
        .iter()
        .filter_map(|(name, _, attributes)| {
            let path = HSTRING::from(dir.join(&**name).as_os_str());
            let state = handlers.iter().find_map(|(handler, state)| {
                // SAFETY: the live interface is called on its COM thread with a NUL-terminated path.
                // The generated wrapper also accepts S_FALSE, which means "no overlay".
                let result = unsafe {
                    (handler.vtable().IsMemberOf)(
                        handler.as_raw(),
                        PCWSTR(path.as_ptr()),
                        *attributes,
                    )
                };
                (result == S_OK).then_some(*state)
            })?;
            Some((Arc::clone(name), state))
        })
        .collect()
}
