//! Executes Windows targets selected by either launcher.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::shell::Shell;

fn windows_path() -> PathBuf {
    std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from)
}

fn run(program: &Path, args: &[&str]) -> Result<(), String> {
    spawn(Command::new(program).args(args))
}

fn spawn(command: &mut Command) -> Result<(), String> {
    command
        .spawn()
        .map(|_| ())
        .map_err(|error| error.to_string())
}

fn power_command(system: &Path, args: &[&str]) -> Result<(), String> {
    let mut command = Command::new(system.join("shutdown.exe"));
    spawn(iris_platform::windows::process::without_console(
        command.args(args),
    ))
}

pub(crate) fn open_app(id: &str, shell: &dyn Shell) -> Result<(), String> {
    let path = Path::new(id);
    if path.is_absolute() {
        shell.open(path, None).map_err(|error| error.to_string())
    } else {
        run(
            &windows_path().join("explorer.exe"),
            &[&format!(r"shell:AppsFolder\{id}")],
        )
    }
}

pub(crate) fn system_action(key: &str, shell: &dyn Shell) -> Result<(), String> {
    let windows = windows_path();
    let sys = windows.join("System32");
    match key {
        "recycle" => run(&windows.join("explorer.exe"), &["shell:RecycleBinFolder"]),
        "lock" => {
            // SAFETY: requests the interactive user's explicitly confirmed action.
            unsafe { windows::Win32::System::Shutdown::LockWorkStation() }
                .map_err(|e| e.to_string())
        }
        "sleep" => sleep_computer().map_err(|e| e.to_string()),
        "hibernate" => power_command(&sys, &["/h"]),
        "signout" => power_command(&sys, &["/l"]),
        "shutdown" => power_command(&sys, &["/s", "/t", "0"]),
        "restart" => power_command(&sys, &["/r", "/t", "0"]),
        "taskmgr" => run(&sys.join("Taskmgr.exe"), &[]),
        "control" => run(&sys.join("control.exe"), &[]),
        "cmd" => run(&sys.join("cmd.exe"), &[]),
        "powershell" => run(&sys.join("WindowsPowerShell\\v1.0\\powershell.exe"), &[]),
        "devmgmt" => shell
            .open(&sys.join("devmgmt.msc"), None)
            .map_err(|e| e.to_string()),
        "services" => shell
            .open(&sys.join("services.msc"), None)
            .map_err(|e| e.to_string()),
        "regedit" => shell
            .open(&windows.join("regedit.exe"), None)
            .map_err(|e| e.to_string()),
        _ => {
            let uri = match key {
                "settings" => "ms-settings:",
                "appsfeatures" => "ms-settings:appsfeatures",
                "network" => "ms-settings:network",
                "sound" => "ms-settings:sound",
                "display" => "ms-settings:display",
                "bluetooth" => "ms-settings:bluetooth",
                "update" => "ms-settings:windowsupdate",
                "personalization" => "ms-settings:personalization",
                "privacy" => "ms-settings:privacy",
                "storage" => "ms-settings:storagesense",
                "time" => "ms-settings:dateandtime",
                "power" => "ms-settings:powersleep",
                _ => return Err(format!("Unknown system command {key}")),
            };
            run(&windows.join("explorer.exe"), &[uri])
        }
    }
}

/// Ask Windows to elevate the selected Shell item, keeping shortcut arguments intact.
pub(crate) fn run_as_admin(id: &str) -> Result<(), String> {
    use windows::Win32::{
        Foundation::ERROR_CANCELLED,
        System::Com::CoTaskMemFree,
        UI::Shell::{
            SEE_MASK_INVOKEIDLIST, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, SHParseDisplayName,
            ShellExecuteExW,
        },
    };
    let _com = iris_platform::windows::fileops::Com::init().map_err(|e| e.to_string())?;
    let name = if Path::new(id).is_absolute() {
        windows::core::HSTRING::from(id)
    } else {
        windows::core::HSTRING::from(format!(r"shell:AppsFolder\{id}"))
    };
    let mut item = std::ptr::null_mut();
    // SAFETY: the UTF-16 name and output pointer are valid through the call.
    unsafe { SHParseDisplayName(&name, None, &raw mut item, 0, None) }
        .map_err(|e| e.to_string())?;
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        lpIDList: item.cast(),
        lpVerb: windows::core::w!("runas"),
        fMask: SEE_MASK_INVOKEIDLIST | SEE_MASK_NOASYNC,
        nShow: 1,
        ..Default::default()
    };
    // SAFETY: info and the Shell item outlive this synchronous call.
    let result = unsafe { ShellExecuteExW(&raw mut info) };
    // SAFETY: the caller owns the PIDL allocated by SHParseDisplayName.
    unsafe { CoTaskMemFree(Some(item.cast())) };
    match result {
        Err(e) if e.code() == ERROR_CANCELLED.to_hresult() => Ok(()),
        result => result.map_err(|e| e.to_string()),
    }
}

/// SetSuspendState is not a rundll32 entry point. Enable shutdown privilege
/// on this dedicated worker's token, without changing other application threads.
fn sleep_computer() -> windows::core::Result<()> {
    use windows::Win32::{
        Foundation::{CloseHandle, GetLastError, HANDLE, LUID},
        Security::{
            AdjustTokenPrivileges, ImpersonateSelf, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW,
            RevertToSelf, SE_PRIVILEGE_ENABLED, SE_SHUTDOWN_NAME, SecurityImpersonation,
            TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES,
        },
        System::{
            Power::SetSuspendState,
            Threading::{GetCurrentThread, OpenThreadToken},
        },
    };
    let mut luid = LUID::default();
    // SAFETY: the privilege name is a Windows constant and luid is writable.
    unsafe { LookupPrivilegeValueW(None, SE_SHUTDOWN_NAME, &raw mut luid) }?;
    // SAFETY: the worker owns this impersonation scope and reverts below.
    unsafe { ImpersonateSelf(SecurityImpersonation) }?;
    let result = (|| {
        let mut token = HANDLE::default();
        // SAFETY: this returns the current worker's pseudo-handle.
        let thread = unsafe { GetCurrentThread() };
        // SAFETY: token is a writable output pointer.
        unsafe { OpenThreadToken(thread, TOKEN_ADJUST_PRIVILEGES, true, &raw mut token) }?;
        let state = TOKEN_PRIVILEGES {
            PrivilegeCount: 1,
            Privileges: [LUID_AND_ATTRIBUTES {
                Luid: luid,
                Attributes: SE_PRIVILEGE_ENABLED,
            }],
        };
        // SAFETY: the token is live and state contains its advertised single privilege.
        let adjusted = unsafe {
                AdjustTokenPrivileges(token, false, Some(&raw const state), 0, None, None)
            }
            // SAFETY: read the thread's status immediately after AdjustTokenPrivileges.
            .and_then(|()| unsafe { GetLastError() }.ok());
        // SAFETY: this closes the handle owned by this scope exactly once.
        let _ = unsafe { CloseHandle(token) };
        adjusted?;
        // SAFETY: called on the dedicated worker only after the user confirms Sleep.
        if unsafe { SetSuspendState(false, false, false) } {
            Ok(())
        } else {
            Err(windows::core::Error::from_thread())
        }
    })();
    // SAFETY: this restores the worker's original identity before returning.
    unsafe { RevertToSelf() }?;
    result
}
