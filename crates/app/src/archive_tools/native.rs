use std::ffi::c_void;
use std::fs::File;
use std::io::SeekFrom;
use std::os::windows::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, atomic::AtomicBool};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use iris_core::archive::wire::{self, Host, Operation, Reply, path_to_wire};
use iris_core::archive::{ArchiveKind, ArchiveListing};
use iris_core::fs::ReadSeek;
use parking_lot::Mutex;
use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::core::{PCWSTR, s};

use super::{
    ArchiveError, Component, CompressOptions, CompressSummary, ExtractOptions, ExtractProgress,
    ExtractSummary,
};

struct Module {
    path: PathBuf,
    handle: isize,
    invoke: wire::Invoke,
    _lease: File,
}

impl Drop for Module {
    fn drop(&mut self) {
        // SAFETY: Module owns one reference from LoadLibraryExW.
        let _ = unsafe { FreeLibrary(HMODULE(self.handle as *mut c_void)) };
    }
}

static MODULE: Mutex<Option<Arc<Module>>> = Mutex::new(None);

pub(super) fn reset() {
    MODULE.lock().take();
}

fn error(message: impl ToString) -> ArchiveError {
    ArchiveError::Component {
        message: message.to_string(),
        unsupported: false,
    }
}

fn module() -> Result<Arc<Module>, ArchiveError> {
    let mut cache = MODULE.lock();
    let path = Component::ArchiveTools.payload().map_err(error)?;
    let Some(path) = path else {
        cache.take();
        return Err(ArchiveError::Unavailable);
    };
    if let Some(module) = cache.as_ref().filter(|module| module.path == path) {
        return Ok(Arc::clone(module));
    }
    let module = load_verified(false)?;
    *cache = Some(Arc::clone(&module));
    drop(cache);
    Ok(module)
}
fn load_verified(maintenance: bool) -> Result<Arc<Module>, ArchiveError> {
    let component = Component::ArchiveTools;
    let (path, lease) = (if maintenance {
        component.maintenance_payload()
    } else {
        component.ready()
    })
    .map_err(error)?
    .ok_or(ArchiveError::Unavailable)?;
    let absolute = std::path::absolute(&path).map_err(error)?;
    let wide: Vec<u16> = absolute.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: wide owns the terminated absolute path. The verified DLL is pinned by the lease,
    // and Windows resolves its imports from System32.
    let handle =
        unsafe { LoadLibraryExW(PCWSTR(wide.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }
            .map_err(error)?;
    // SAFETY: handle is live and the symbol name is a terminated static string.
    let Some(entry) = (unsafe { GetProcAddress(handle, s!("iris_archive_v1")) }) else {
        // SAFETY: No Module took ownership of this load reference.
        let _ = unsafe { FreeLibrary(handle) };
        return Err(error(rust_i18n::t!("extensions.incompatible")));
    };
    // SAFETY: The verified component exports the archive v1 function with the wire::Invoke ABI.
    let invoke =
        unsafe { std::mem::transmute::<unsafe extern "system" fn() -> isize, wire::Invoke>(entry) };
    let module = Arc::new(Module {
        path,
        handle: handle.0 as isize,
        invoke,
        _lease: lease,
    });
    Ok(module)
}

type Decode<'a> = dyn Fn(&[u8]) -> String + Sync + 'a;
type Progress<'a> = dyn Fn(ExtractProgress) + Sync + 'a;
type LocalTime<'a> = dyn Fn(SystemTime) -> Option<[u16; 6]> + Sync + 'a;

#[derive(Default)]
struct Callbacks<'a> {
    decode: Option<&'a Decode<'a>>,
    progress: Option<&'a Progress<'a>>,
    local_time: Option<&'a LocalTime<'a>>,
    stream: Mutex<Option<&'a mut dyn ReadSeek>>,
    output: Mutex<Vec<u8>>,
}

unsafe extern "C" fn output(context: *mut c_void, bytes: *const u8, len: usize) {
    // SAFETY: The synchronous caller keeps its shared callback state alive.
    let host = unsafe { &*context.cast::<Callbacks<'_>>() };
    // SAFETY: The ABI peer lends this readable buffer until the callback returns.
    let bytes = unsafe { std::slice::from_raw_parts(bytes, len) };
    host.output.lock().extend_from_slice(bytes);
}

unsafe extern "C" fn progress(context: *mut c_void, done: u64, total: u64, files: u64) {
    // SAFETY: The synchronous caller keeps its shared callback state alive.
    let host = unsafe { &*context.cast::<Callbacks<'_>>() };
    if let Some(progress) = host.progress {
        progress(ExtractProgress { done, total, files });
    }
}

unsafe extern "C" fn decode(
    context: *mut c_void,
    bytes: *const u8,
    len: usize,
    sink: wire::Sink,
    sink_context: *mut c_void,
) {
    // SAFETY: The synchronous caller keeps its shared callback state alive.
    let host = unsafe { &*context.cast::<Callbacks<'_>>() };
    // SAFETY: The ABI peer lends this readable buffer until the callback returns.
    let bytes = unsafe { std::slice::from_raw_parts(bytes, len) };
    let text = host.decode.map_or_else(
        || String::from_utf8_lossy(bytes).into_owned(),
        |decode| decode(bytes),
    );
    // SAFETY: The peer supplies its sink and context. The text remains live during the call.
    unsafe { sink(sink_context, text.as_ptr(), text.len()) };
}

unsafe extern "C" fn local_time(context: *mut c_void, seconds: i64, parts: *mut [u16; 6]) -> bool {
    // SAFETY: The synchronous caller keeps its shared callback state alive.
    let host = unsafe { &*context.cast::<Callbacks<'_>>() };
    let duration = Duration::from_secs(seconds.unsigned_abs());
    let time = if seconds < 0 {
        UNIX_EPOCH.checked_sub(duration)
    } else {
        UNIX_EPOCH.checked_add(duration)
    };
    if let Some(time) =
        time.and_then(|time| host.local_time.and_then(|local_time| local_time(time)))
    {
        // SAFETY: The peer supplies a writable array for the converted time.
        unsafe { parts.write(time) };
        true
    } else {
        false
    }
}

unsafe extern "C" fn read(context: *mut c_void, bytes: *mut u8, len: usize) -> isize {
    // SAFETY: The synchronous caller keeps its shared callback state alive.
    let host = unsafe { &*context.cast::<Callbacks<'_>>() };
    // SAFETY: The peer passes an exclusive writable buffer for this synchronous read.
    let buffer = unsafe { std::slice::from_raw_parts_mut(bytes, len) };
    host.stream
        .lock()
        .as_mut()
        .and_then(|stream| stream.read(buffer).ok())
        .and_then(|n| isize::try_from(n).ok())
        .unwrap_or(-1)
}

unsafe extern "C" fn seek(
    context: *mut c_void,
    origin: u8,
    offset: i64,
    position: *mut u64,
) -> bool {
    // SAFETY: The synchronous caller keeps its shared callback state alive.
    let host = unsafe { &*context.cast::<Callbacks<'_>>() };
    let offset = match origin {
        0 if offset >= 0 => SeekFrom::Start(offset as u64),
        1 => SeekFrom::Current(offset),
        2 => SeekFrom::End(offset),
        _ => return false,
    };
    let position_after_seek = host
        .stream
        .lock()
        .as_mut()
        .and_then(|stream| stream.seek(offset).ok());
    if let Some(value) = position_after_seek {
        // SAFETY: The peer supplies a writable position out parameter.
        unsafe { position.write(value) };
        true
    } else {
        false
    }
}

fn invoke(
    operation: Operation,
    callbacks: Callbacks<'_>,
    cancel: &AtomicBool,
) -> Result<Reply, ArchiveError> {
    let _use = super::use_cache()?;
    let _work = crate::uninstall::busy::Work::Transfer.hold();
    invoke_with(&module()?, operation, callbacks, cancel)
}

pub(crate) struct Editor(Arc<Module>);

impl Editor {
    pub(super) fn maintenance() -> Result<Self, ArchiveError> {
        load_verified(true).map(Self)
    }
    pub(super) fn acquire() -> Result<Self, ArchiveError> {
        module().map(Self)
    }
    pub(crate) fn call(
        &self,
        request: wire::EditRequest,
        cancel: &AtomicBool,
        decode: &Decode<'_>,
    ) -> Result<wire::EditReply, ArchiveError> {
        match invoke_with(
            &self.0,
            Operation::Editor(request),
            Callbacks {
                decode: Some(decode),
                ..Default::default()
            },
            cancel,
        )? {
            Reply::Editor(result) => Ok(result),
            _ => Err(invalid_reply()),
        }
    }
}
fn invoke_with(
    module: &Arc<Module>,
    operation: Operation,
    callbacks: Callbacks<'_>,
    cancel: &AtomicBool,
) -> Result<Reply, ArchiveError> {
    let request = serde_json::to_vec(&operation).map_err(error)?;
    let locale = rust_i18n::locale();
    let host = Host {
        context: std::ptr::from_ref(&callbacks).cast_mut().cast(),
        cancel,
        output,
        progress,
        decode,
        local_time,
        read,
        seek,
    };
    // SAFETY: The module owns no host memory. It joins workers before returning, so the callbacks,
    // request and cancellation flag all remain valid for the whole call.
    if !unsafe {
        (module.invoke)(
            &raw const host,
            request.as_ptr(),
            request.len(),
            locale.as_ptr(),
            locale.len(),
        )
    } {
        return Err(invalid_reply());
    }
    match serde_json::from_slice(&callbacks.output.into_inner()).map_err(error)? {
        Reply::Encrypted => Err(ArchiveError::Encrypted),
        Reply::WrongPassword => Err(ArchiveError::WrongPassword),
        Reply::Failed(message, unsupported) => Err(ArchiveError::Component {
            message,
            unsupported,
        }),
        reply => Ok(reply),
    }
}

fn invalid_reply() -> ArchiveError {
    error(rust_i18n::t!("archive.component_error"))
}

pub(crate) fn list_path(
    kind: ArchiveKind,
    path: &Path,
    max: usize,
    decode: &Decode<'_>,
) -> Result<ArchiveListing, ArchiveError> {
    list_path_with_password(kind, path, max, decode, None)
}

pub(crate) fn list_path_with_password(
    kind: ArchiveKind,
    path: &Path,
    max: usize,
    decode: &Decode<'_>,
    password: Option<&str>,
) -> Result<ArchiveListing, ArchiveError> {
    let reply = invoke(
        Operation::List(
            kind,
            Some(path_to_wire(path)),
            max,
            password.map(str::to_owned),
        ),
        Callbacks {
            decode: Some(decode),
            ..Callbacks::default()
        },
        &AtomicBool::new(false),
    )?;
    match reply {
        Reply::Listing(list) => Ok(list),
        _ => Err(invalid_reply()),
    }
}

pub(crate) fn list(
    kind: ArchiveKind,
    mut stream: impl ReadSeek,
    max: usize,
    decode: &Decode<'_>,
) -> Result<ArchiveListing, ArchiveError> {
    let reply = invoke(
        Operation::List(kind, None, max, None),
        Callbacks {
            decode: Some(decode),
            stream: Mutex::new(Some(&mut stream)),
            ..Callbacks::default()
        },
        &AtomicBool::new(false),
    )?;
    match reply {
        Reply::Listing(list) => Ok(list),
        _ => Err(invalid_reply()),
    }
}

pub(crate) fn extract(
    source: &Path,
    dest: &Path,
    kind: ArchiveKind,
    opts: &ExtractOptions<'_>,
) -> Result<ExtractSummary, ArchiveError> {
    let reply = invoke(
        if opts.test_only {
            Operation::Test(
                kind,
                path_to_wire(source),
                path_to_wire(dest),
                opts.password.map(str::to_owned),
            )
        } else if let Some(roots) = opts.selection {
            Operation::Select(
                kind,
                path_to_wire(source),
                path_to_wire(dest),
                opts.password.map(str::to_owned),
                roots.clone(),
            )
        } else {
            Operation::Extract {
                kind,
                source: path_to_wire(source),
                destination: path_to_wire(dest),
                password: opts.password.map(str::to_owned),
                workers: opts.workers,
                member: opts.member.map(str::to_owned),
            }
        },
        Callbacks {
            decode: Some(opts.decode_legacy),
            progress: Some(opts.progress),
            ..Callbacks::default()
        },
        opts.cancel,
    )?;
    match reply {
        Reply::Extracted(summary) => Ok(summary),
        _ => Err(invalid_reply()),
    }
}

pub(crate) fn move_members(
    path: &Path,
    kind: ArchiveKind,
    roots: &std::collections::HashSet<String>,
    dest: &str,
    cancel: &AtomicBool,
    decode: &(dyn Fn(&[u8]) -> String + Sync),
) -> Result<(), ArchiveError> {
    match invoke(
        Operation::Move(kind, path_to_wire(path), roots.clone(), dest.into()),
        Callbacks {
            decode: Some(decode),
            ..Default::default()
        },
        cancel,
    )? {
        Reply::Updated => Ok(()),
        _ => Err(invalid_reply()),
    }
}

pub(crate) fn delete_members(
    source: &Path,
    roots: std::collections::HashSet<String>,
    expected: (u64, std::time::SystemTime),
    cancel: &AtomicBool,
    decode: &(dyn Fn(&[u8]) -> String + Sync),
) -> Result<(), ArchiveError> {
    match invoke(
        Operation::Delete(path_to_wire(source), roots, expected.0, expected.1),
        Callbacks {
            decode: Some(decode),
            ..Default::default()
        },
        cancel,
    )? {
        Reply::Updated => Ok(()),
        _ => Err(invalid_reply()),
    }
}

pub(crate) fn add_files(
    sources: &[PathBuf],
    dest: &Path,
    folder: &str,
    decode: &(dyn Fn(&[u8]) -> String + Sync),
    opts: &CompressOptions<'_>,
) -> Result<CompressSummary, ArchiveError> {
    match invoke(
        Operation::Add(
            sources.iter().map(|p| path_to_wire(p)).collect(),
            path_to_wire(dest),
            folder.into(),
        ),
        Callbacks {
            decode: Some(decode),
            local_time: Some(opts.local_time),
            progress: Some(opts.progress),
            ..Default::default()
        },
        opts.cancel,
    )? {
        Reply::Compressed(summary) => Ok(summary),
        _ => Err(invalid_reply()),
    }
}

pub(crate) fn compress(
    sources: &[PathBuf],
    dest: &Path,
    opts: &CompressOptions<'_>,
) -> Result<CompressSummary, ArchiveError> {
    let reply = invoke(
        Operation::Compress(
            sources.iter().map(|path| path_to_wire(path)).collect(),
            path_to_wire(dest),
        ),
        Callbacks {
            progress: Some(opts.progress),
            local_time: Some(opts.local_time),
            ..Callbacks::default()
        },
        opts.cancel,
    )?;
    match reply {
        Reply::Compressed(summary) => Ok(summary),
        _ => Err(invalid_reply()),
    }
}
