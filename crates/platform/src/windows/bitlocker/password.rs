//! Password unlock through the local Windows BitLocker WMI provider.

use std::os::windows::ffi::OsStringExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI32, AtomicU8, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    DUPLICATE_HANDLE_OPTIONS, DuplicateHandle, E_ACCESSDENIED, E_FAIL, E_INVALIDARG,
    ERROR_CANCELLED, FVE_E_FAILED_AUTHENTICATION, HANDLE, INVALID_HANDLE_VALUE, WAIT_TIMEOUT,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, CoSetProxyBlanket, EOAC_NONE,
    RPC_C_AUTHN_LEVEL_PKT_PRIVACY, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, PAGE_READWRITE,
    UnmapViewOfFile,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, OpenProcess, PROCESS_DUP_HANDLE, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW,
    WaitForSingleObject,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::System::Wmi::{
    IWbemLocator, WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_GENERIC_FLAG_TYPE,
    WbemLocator,
};
use windows::core::{BSTR, Error, HRESULT, Owned, PCWSTR, PWSTR, w};

use crate::error::PlatformError;
use crate::windows::fileops::Com;

/// Startup argument for the private, per-drive elevated helper.
pub const HELPER_ARG: &str = "--bitlocker-unlock";
const SECRET_CAPACITY: usize = 4096;

const WAITING: u8 = 0;
const READY: u8 = 1;
const SUBMITTED: u8 = 2;
const CLOSED: u8 = 3;
const IDLE_LIMIT: Duration = Duration::from_secs(300);

#[repr(C)]
struct Exchange {
    state: AtomicU8,
    result: AtomicI32,
    len: AtomicUsize,
    secret: [AtomicU8; SECRET_CAPACITY],
}

/// Authorizes one drive before offering the password input. None means UAC was declined.
pub struct UnlockSession {
    letter: u8,
    helper: Option<ElevatedHelper>,
}

impl UnlockSession {
    /// Opens the helper and waits for administrator consent on the worker thread.
    pub fn authorize(path: &Path) -> Result<Option<Self>, PlatformError> {
        let root = super::drive_root(path).ok_or(PlatformError::Unsupported)?;
        let letter = root.to_string_lossy().as_bytes()[0].to_ascii_uppercase();
        let mut session = Self {
            letter,
            helper: None,
        };
        if crate::windows::elevation::is_elevated() {
            return Ok(Some(session));
        }
        let exe = std::env::current_exe()?;
        let mapping = SecretMapping::new()?;
        // SAFETY: this query has no preconditions.
        let parent = unsafe { GetCurrentProcessId() };
        let args = format!(
            "{HELPER_ARG} {} {parent} {}",
            char::from(letter),
            mapping.handle.0 as usize
        );
        let process = match super::super::launch_elevated(&exe, &args) {
            Ok(process) => process,
            Err(super::super::ElevateError::Launch(error))
                if error.code() == HRESULT::from_win32(ERROR_CANCELLED.0) =>
            {
                return Ok(None);
            }
            Err(super::super::ElevateError::Launch(error)) => return Err(error.into()),
            Err(error) => return Err(PlatformError::Host(error.to_string())),
        };
        let helper = ElevatedHelper { mapping, process };
        helper.wait_for(READY, Duration::from_secs(10))?;
        session.helper = Some(helper);
        Ok(Some(session))
    }

    /// Returns false when Windows rejects the passphrase and allows another try.
    pub fn submit(&mut self, password: &str) -> Result<bool, PlatformError> {
        if password.is_empty() || password.len() > SECRET_CAPACITY || password.contains('\0') {
            return Ok(false);
        }
        let Some(helper) = &self.helper else {
            return unlock_result(unlock_if_needed(self.letter, password)?);
        };
        let exchange = helper.mapping.view.exchange();
        if exchange.state.load(Ordering::Acquire) != READY {
            return Err(Error::from(E_FAIL).into());
        }
        for (cell, byte) in exchange.secret.iter().zip(password.bytes()) {
            cell.store(byte, Ordering::Relaxed);
        }
        exchange.len.store(password.len(), Ordering::Relaxed);
        exchange.state.store(SUBMITTED, Ordering::Release);
        helper.wait_for(READY, Duration::from_secs(120))?;
        unlock_result(HRESULT(exchange.result.load(Ordering::Relaxed)))
    }
}

struct ElevatedHelper {
    mapping: SecretMapping,
    process: Owned<HANDLE>,
}

impl ElevatedHelper {
    fn wait_for(&self, state: u8, timeout: Duration) -> Result<(), PlatformError> {
        let start = Instant::now();
        loop {
            if self.mapping.view.exchange().state.load(Ordering::Acquire) == state {
                return Ok(());
            }
            // SAFETY: the process handle stays open throughout the wait.
            if unsafe { WaitForSingleObject(*self.process, 20) } != WAIT_TIMEOUT {
                return if self.mapping.view.exchange().state.load(Ordering::Acquire) == state {
                    Ok(())
                } else {
                    Err(Error::from(E_ACCESSDENIED).into())
                };
            }
            if start.elapsed() >= timeout {
                return Err(PlatformError::Host(
                    super::super::ElevateError::TimedOut.to_string(),
                ));
            }
        }
    }
}

fn unlock_if_needed(letter: u8, password: &str) -> windows::core::Result<HRESULT> {
    let root = format!("{}:\\", char::from(letter));
    if super::volume_info(&root.as_str().into()).is_ok() && !super::locked(Path::new(&root)) {
        return Ok(HRESULT(0));
    }
    unlock_volume(letter, password)
}

fn unlock_result(code: HRESULT) -> Result<bool, PlatformError> {
    if code == FVE_E_FAILED_AUTHENTICATION {
        Ok(false)
    } else {
        code.ok()?;
        Ok(true)
    }
}

struct MappedView(MEMORY_MAPPED_VIEW_ADDRESS);

impl MappedView {
    fn map(
        handle: HANDLE,
        access: windows::Win32::System::Memory::FILE_MAP,
    ) -> windows::core::Result<Self> {
        // SAFETY: the mapping handle is live. Windows validates the view size and access.
        let address = unsafe { MapViewOfFile(handle, access, 0, 0, size_of::<Exchange>()) };
        if address.Value.is_null() {
            return Err(Error::from_thread());
        }
        Ok(Self(address))
    }

    fn exchange(&self) -> &Exchange {
        // SAFETY: the page-aligned view contains the zero-initialized atomic fields of Exchange.
        // Both processes access them exclusively through atomic operations.
        unsafe { &*self.0.Value.cast::<Exchange>() }
    }
}

impl Drop for MappedView {
    fn drop(&mut self) {
        // SAFETY: this is the exact address returned by MapViewOfFile.
        let _ = unsafe { UnmapViewOfFile(self.0) };
    }
}

struct SecretMapping {
    view: MappedView,
    handle: Owned<HANDLE>,
}

impl SecretMapping {
    fn new() -> windows::core::Result<Self> {
        // SAFETY: a page-file backed mapping with no file, name or inheritable handle.
        let mapping = unsafe {
            CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                None,
                PAGE_READWRITE,
                0,
                size_of::<Exchange>() as u32,
                PCWSTR::null(),
            )
        }?;
        // SAFETY: we own the returned mapping handle.
        let handle = unsafe { Owned::new(mapping) };
        let view = MappedView::map(*handle, FILE_MAP_WRITE)?;
        Ok(Self { view, handle })
    }
}

impl Drop for SecretMapping {
    fn drop(&mut self) {
        let exchange = self.view.exchange();
        exchange.state.store(CLOSED, Ordering::Release);
        for cell in &exchange.secret {
            cell.store(0, Ordering::Relaxed);
        }
    }
}

/// Handles the one-shot request before the application starts, returning the Windows result.
pub fn run_helper(args: &[String]) -> i32 {
    match run_helper_inner(args) {
        Ok(code) => code.0,
        Err(err) => err.code().0,
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "validates the parent and owns one handoff of a BitLocker password"
)]
fn run_helper_inner(args: &[String]) -> windows::core::Result<HRESULT> {
    let [letter, pid, handle] = args else {
        return Err(E_INVALIDARG.into());
    };
    let [letter] = letter.as_bytes() else {
        return Err(E_INVALIDARG.into());
    };
    let (Ok(pid), Ok(handle)) = (pid.parse(), handle.parse::<usize>()) else {
        return Err(E_INVALIDARG.into());
    };
    if !letter.is_ascii_alphabetic() || handle == 0 {
        return Err(E_INVALIDARG.into());
    }
    if !crate::windows::elevation::is_elevated() {
        return Err(E_ACCESSDENIED.into());
    }
    // SAFETY: requests only the rights needed to check the sender and duplicate the mapping.
    let parent = unsafe {
        OpenProcess(
            PROCESS_DUP_HANDLE | PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            false,
            pid,
        )
    }?;
    // SAFETY: owns the handle returned by OpenProcess.
    let parent = unsafe { Owned::new(parent) };
    let mut image = vec![0u16; 32768];
    let mut size = image.len() as u32;
    // SAFETY: the process handle is live and the image buffer can hold size UTF-16 units.
    unsafe {
        QueryFullProcessImageNameW(
            *parent,
            PROCESS_NAME_WIN32,
            PWSTR(image.as_mut_ptr()),
            &raw mut size,
        )
    }?;
    let image = PathBuf::from(std::ffi::OsString::from_wide(&image[..size as usize]));
    let current = std::env::current_exe().map_err(Error::from)?;
    if !image.as_os_str().eq_ignore_ascii_case(current.as_os_str()) {
        return Err(E_ACCESSDENIED.into());
    }
    let mut duplicated = HANDLE::default();
    // SAFETY: GetCurrentProcess returns a pseudo-handle valid in this process.
    let current_process = unsafe { GetCurrentProcess() };
    // SAFETY: DuplicateHandle validates the source handle in the checked process.
    unsafe {
        DuplicateHandle(
            *parent,
            HANDLE(handle as _),
            current_process,
            &raw mut duplicated,
            FILE_MAP_WRITE.0,
            false,
            DUPLICATE_HANDLE_OPTIONS(0),
        )
    }?;
    // SAFETY: the duplicated handle belongs to this process and closes on return.
    let mapping = unsafe { Owned::new(duplicated) };
    let view = MappedView::map(*mapping, FILE_MAP_WRITE)?;
    let exchange = view.exchange();
    if exchange
        .state
        .compare_exchange(WAITING, READY, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return Err(E_FAIL.into());
    }

    let mut idle = Instant::now();
    loop {
        match exchange.state.load(Ordering::Acquire) {
            CLOSED => return Ok(HRESULT(0)),
            SUBMITTED => {
                let len = exchange.len.load(Ordering::Relaxed).min(SECRET_CAPACITY);
                let mut bytes = [0u8; SECRET_CAPACITY];
                for (byte, cell) in bytes.iter_mut().zip(&exchange.secret).take(len) {
                    *byte = cell.swap(0, Ordering::Relaxed);
                }
                let result = if exchange.state.load(Ordering::Acquire) == CLOSED {
                    Ok(HRESULT(0))
                } else {
                    std::str::from_utf8(&bytes[..len])
                        .ok()
                        .filter(|password| !password.is_empty() && !password.contains('\0'))
                        .ok_or_else(|| Error::from(E_INVALIDARG))
                        .and_then(|password| {
                            unlock_if_needed(letter.to_ascii_uppercase(), password)
                        })
                };
                for byte in &mut bytes[..len] {
                    // SAFETY: this is a live byte in the helper's private buffer.
                    unsafe { std::ptr::write_volatile(byte, 0) };
                }
                let code = result.unwrap_or_else(|error| error.code());
                exchange.result.store(code.0, Ordering::Relaxed);
                if code != FVE_E_FAILED_AUTHENTICATION {
                    // The parent reads the final result after seeing READY, even if we exit.
                    let _ = exchange.state.compare_exchange(
                        SUBMITTED,
                        READY,
                        Ordering::Release,
                        Ordering::Relaxed,
                    );
                    return Ok(code);
                }
                let _ = exchange.state.compare_exchange(
                    SUBMITTED,
                    READY,
                    Ordering::Release,
                    Ordering::Relaxed,
                );
                idle = Instant::now();
            }
            _ if idle.elapsed() >= IDLE_LIMIT => return Err(E_FAIL.into()),
            _ => {
                // SAFETY: the sender handle stays open and has SYNCHRONIZE access.
                if unsafe { WaitForSingleObject(*parent, 50) } != WAIT_TIMEOUT {
                    return Ok(HRESULT(0));
                }
            }
        }
    }
}

fn unlock_volume(letter: u8, password: &str) -> windows::core::Result<HRESULT> {
    let _com = Com::init().map_err(|error| Error::new(E_FAIL, error.to_string()))?;
    let class = BSTR::from("Win32_EncryptableVolume");
    let method = BSTR::from("UnlockWithPassphrase");
    // SAFETY: COM is initialized on this thread and WbemLocator is a fixed WMI class ID.
    let locator: IWbemLocator =
        unsafe { CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER) }?;
    let empty = BSTR::new();
    // SAFETY: All strings live through the call and address the local BitLocker namespace.
    let service = unsafe {
        locator.ConnectServer(
            &BSTR::from(r"ROOT\CIMV2\Security\MicrosoftVolumeEncryption"),
            &empty,
            &empty,
            &empty,
            0,
            &empty,
            None,
        )
    }?;
    // SAFETY: The proxy is live on this COM thread. No explicit credentials are supplied.
    unsafe {
        CoSetProxyBlanket(
            &service,
            10,
            0,
            PCWSTR::null(),
            RPC_C_AUTHN_LEVEL_PKT_PRIVACY,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
        )
    }?;
    let query = BSTR::from(format!(
        "SELECT * FROM Win32_EncryptableVolume WHERE DriveLetter = '{}:'",
        char::from(letter)
    ));
    // SAFETY: The service is live and the query uses the validated drive letter.
    let volumes = unsafe {
        service.ExecQuery(
            &BSTR::from("WQL"),
            &query,
            WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
            None,
        )
    }?;
    let mut volumes_out = [None];
    let mut count = 0;
    // SAFETY: The enumerator is live and the out parameters have the requested capacity.
    unsafe { volumes.Next(10_000, &mut volumes_out, &raw mut count) }.ok()?;
    let volume = volumes_out[0].take().ok_or(E_FAIL)?;
    let mut path = VARIANT::default();
    // SAFETY: The instance is live and the path variant is initialized and writable.
    unsafe { volume.Get(w!("__PATH"), 0, &raw mut path, None, None) }?;
    let path = BSTR::try_from(&path)?;
    let mut definition = None;
    // SAFETY: The class string and writable interface out parameter outlive the call.
    unsafe {
        service.GetObject(
            &class,
            WBEM_GENERIC_FLAG_TYPE(0),
            None,
            Some(&raw mut definition),
            None,
        )
    }?;
    let definition = definition.ok_or(E_FAIL)?;
    let mut params = None;
    let mut output_type = None;
    // SAFETY: The class definition is live and both interface out parameters are initialized.
    unsafe {
        definition.GetMethod(
            w!("UnlockWithPassphrase"),
            0,
            &raw mut params,
            &raw mut output_type,
        )
    }?;
    let params = params.ok_or(E_FAIL)?;
    // SAFETY: The parameter definition stays live during instance construction.
    let params = unsafe { params.SpawnInstance(0) }?;
    let secret = VARIANT::from(BSTR::from(password));
    // SAFETY: The writable parameter instance and passphrase variant are live.
    unsafe { params.Put(w!("Passphrase"), 0, &raw const secret, 0) }?;
    let mut output = None;
    // SAFETY: The path, method, parameters, and writable output slot all outlive the call.
    unsafe {
        service.ExecMethod(
            &path,
            &method,
            WBEM_GENERIC_FLAG_TYPE(0),
            None,
            &params,
            Some(&raw mut output),
            None,
        )
    }?;
    let mut result = VARIANT::default();
    let output = output.ok_or(E_FAIL)?;
    // SAFETY: The output instance is live and the result variant is initialized.
    unsafe { output.Get(w!("ReturnValue"), 0, &raw mut result, None, None) }?;
    Ok(HRESULT(i32::try_from(&result).or_else(|_| {
        u32::try_from(&result).map(u32::cast_signed)
    })?))
}
