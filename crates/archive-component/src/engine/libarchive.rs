//! Windows' own libarchive, `System32\archiveint.dll`, loaded at run time.
//!
//! Windows 11 23H2 added it for Explorer's RAR / 7z / tar.xz support, and it exports the normal
//! libarchive C API by name. Using it in-process instead of `tar.exe` matters for names:
//! `archive_entry_pathname_w` returns UTF-16, while tar.exe's front end goes through the ANSI code
//! page (a zh-TW system can't extract Simplified Chinese or Korean names with it).
//!
//! Only the reading side is used, and entries are written by the shared code in `archive.rs`, so
//! libarchive never touches the destination. Compression filters are enabled one by one instead
//! of `archive_read_support_filter_all`, which would also allow filters that run external
//! programs (lrzip, lzop, grzip) found on `PATH`.
//!
//! The archive's own files are opened here too ([`Input`]). libarchive opens them so that every
//! process started meanwhile inherits the handle: a menu host started while something was taken
//! out kept the archive in use for as long as it ran (#2889).

use super::volumes::Volumes;
use super::{
    ArchiveError, ArchiveItem, ArchiveKind, ArchiveListing, ExtractOptions, ExtractProgress,
    ExtractSummary, SystemReaderError, cancelled, display_name, rar_volumes, safe_relative_path,
    write_new_file,
};
use std::ffi::{CStr, c_char, c_int, c_void};
use std::fs;
use std::io::{self, Read, Seek, SeekFrom};

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::core::{PCSTR, w};

/// `struct archive` (opaque).
#[repr(C)]
pub(super) struct RawArchive {
    _opaque: [u8; 0],
}

/// `struct archive_entry` (opaque).
#[repr(C)]
pub(super) struct RawEntry {
    _opaque: [u8; 0],
}

const ARCHIVE_EOF: c_int = 1;
const ARCHIVE_OK: c_int = 0;
const ARCHIVE_WARN: c_int = -20;
/// After this, libarchive aborts the process if anything but `archive_error_string` or
/// `archive_read_free` is called on the handle (its state check calls abort()).
const ARCHIVE_FATAL: c_int = -30;
/// File type bits of `archive_entry_filetype` (an `unsigned short` mode on Windows).
const AE_IFMT: u16 = 0o170_000;
const AE_IFREG: u16 = 0o100_000;
const AE_IFDIR: u16 = 0o040_000;
/// libarchive's read buffer per volume.
const BLOCK_SIZE: usize = 64 * 1024;

/// Declares the functions used, loaded by name from the DLL.
macro_rules! api {
    ($($field:ident: fn($($arg:ty),*) -> $ret:ty = $symbol:literal;)*) => {
        /// The libarchive functions Iris uses, resolved from archiveint.dll.
        pub(super) struct Api {
            $($field: unsafe extern "C" fn($($arg),*) -> $ret,)*
        }

        impl Api {
            fn load() -> Option<Self> {
                // SAFETY: plain DLL load restricted to System32 (no current-directory or PATH
                // search, so no planted copy). The module is never freed: the function pointers
                // below live for the rest of the process.
                let module = unsafe {
                    LoadLibraryExW(w!("archiveint.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
                }
                .ok()?;
                Some(Self {
                    $($field: {
                        // SAFETY: the name is a NUL-terminated literal and the module is loaded.
                        let proc = unsafe {
                            GetProcAddress(module, PCSTR(concat!($symbol, "\0").as_ptr()))
                        }?;
                        // SAFETY: the signature is the one in libarchive's public archive.h /
                        // archive_entry.h (3.x, a stable C ABI; x64 and ARM64 each have one C
                        // calling convention, so `extern "C"` matches the DLL on both).
                        unsafe {
                            std::mem::transmute::<
                                unsafe extern "system" fn() -> isize,
                                unsafe extern "C" fn($($arg),*) -> $ret,
                            >(proc)
                        }
                    },)*
                })
            }
        }
    };
}

api! {
    read_new: fn() -> *mut RawArchive = "archive_read_new";
    read_free: fn(*mut RawArchive) -> c_int = "archive_read_free";
    support_format_rar: fn(*mut RawArchive) -> c_int = "archive_read_support_format_rar";
    support_format_rar5: fn(*mut RawArchive) -> c_int = "archive_read_support_format_rar5";
    support_format_tar: fn(*mut RawArchive) -> c_int = "archive_read_support_format_tar";
    support_filter_xz: fn(*mut RawArchive) -> c_int = "archive_read_support_filter_xz";
    support_filter_bzip2: fn(*mut RawArchive) -> c_int = "archive_read_support_filter_bzip2";
    support_filter_zstd: fn(*mut RawArchive) -> c_int = "archive_read_support_filter_zstd";
    set_seek_callback: fn(*mut RawArchive, SeekCallback) -> c_int
        = "archive_read_set_seek_callback";
    open: fn(*mut RawArchive, *mut c_void, *const c_void, ReadCallback, *const c_void) -> c_int
        = "archive_read_open";
    next_header: fn(*mut RawArchive, *mut *mut RawEntry) -> c_int = "archive_read_next_header";
    read_data: fn(*mut RawArchive, *mut c_void, usize) -> isize = "archive_read_data";
    error_string: fn(*mut RawArchive) -> *const c_char = "archive_error_string";
    filter_bytes: fn(*mut RawArchive, c_int) -> i64 = "archive_filter_bytes";
    has_encrypted_entries: fn(*mut RawArchive) -> c_int
        = "archive_read_has_encrypted_entries";
    entry_pathname_w: fn(*mut RawEntry) -> *const u16 = "archive_entry_pathname_w";
    entry_pathname: fn(*mut RawEntry) -> *const c_char = "archive_entry_pathname";
    entry_size: fn(*mut RawEntry) -> i64 = "archive_entry_size";
    entry_filetype: fn(*mut RawEntry) -> u16 = "archive_entry_filetype";
    entry_hardlink: fn(*mut RawEntry) -> *const c_char = "archive_entry_hardlink";
    entry_hardlink_w: fn(*mut RawEntry) -> *const u16 = "archive_entry_hardlink_w";
    entry_is_encrypted: fn(*mut RawEntry) -> c_int = "archive_entry_is_encrypted";
}

/// `archive_read_callback`: points the last argument at the next bytes; how many there are, 0 at
/// the end, -1 on an error.
type ReadCallback = unsafe extern "C" fn(*mut RawArchive, *mut c_void, *mut *const c_void) -> isize;
/// `archive_seek_callback`: where it is afterwards, or an error code.
type SeekCallback = unsafe extern "C" fn(*mut RawArchive, *mut c_void, i64, c_int) -> i64;

/// The files libarchive reads, one after the other.
struct Input {
    file: Volumes,
    /// What libarchive was given last; it stays as it is until libarchive asks for more.
    block: Vec<u8>,
    /// Why reading failed, which libarchive isn't told.
    failed: Option<io::Error>,
}

impl Input {
    fn new(volumes: Vec<PathBuf>) -> Result<Self, ArchiveError> {
        Ok(Self {
            file: Volumes::open(volumes).map_err(|error| ArchiveError::CorruptSystem {
                source: SystemReaderError {
                    code: -1,
                    message: error.to_string(),
                },
            })?,
            block: vec![0; BLOCK_SIZE],
            failed: None,
        })
    }

    unsafe extern "C" fn read(
        _: *mut RawArchive,
        data: *mut c_void,
        block: *mut *const c_void,
    ) -> isize {
        // SAFETY: `data` is the `Input` the archive was opened with. It outlives the archive, and
        // is used by nothing else while libarchive runs.
        let input = unsafe { &mut *data.cast::<Self>() };
        let read = loop {
            match input.file.read(&mut input.block) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                read => break read,
            }
        };
        match read {
            Ok(n) => {
                // SAFETY: libarchive passes a valid place for the pointer.
                unsafe { block.write(input.block.as_ptr().cast()) };
                isize::try_from(n).unwrap_or(-1)
            }
            Err(e) => {
                input.failed = Some(e);
                -1
            }
        }
    }

    unsafe extern "C" fn seek(
        _: *mut RawArchive,
        data: *mut c_void,
        offset: i64,
        whence: c_int,
    ) -> i64 {
        // SAFETY: as in `read`.
        let input = unsafe { &mut *data.cast::<Self>() };
        let to = match whence {
            1 => SeekFrom::Current(offset),
            2 => SeekFrom::End(offset),
            _ => SeekFrom::Start(u64::try_from(offset).unwrap_or(0)),
        };
        match input.file.seek(to) {
            Ok(at) => i64::try_from(at).unwrap_or_else(|_| i64::from(ARCHIVE_FATAL)),
            Err(e) => {
                input.failed = Some(e);
                i64::from(ARCHIVE_FATAL)
            }
        }
    }
}

/// The DLL's API, loaded once; `None` before Windows 11 23H2 (or if an export is missing).
pub(super) fn api() -> Option<&'static Api> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    API.get_or_init(Api::load).as_ref()
}

/// What an entry is, as far as extraction cares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EntryType {
    File,
    Dir,
    /// Symlinks, hard links, devices: skipped.
    Other,
}

/// One entry's header, copied out before the next `next_header` invalidates it.
struct Header {
    /// UTF-8 when libarchive had a Unicode name, otherwise its ANSI bytes.
    name: Vec<u8>,
    size: u64,
    kind: EntryType,
    encrypted: bool,
}

/// An open `struct archive`, freed on drop.
struct Reader<'a> {
    api: &'static Api,
    raw: *mut RawArchive,
    /// What `raw` reads, from `Box::into_raw`; freed after it.
    input: *mut Input,
    /// Compressed bytes consumed so far, for progress (updated as data is read).
    position: Arc<AtomicU64>,
    /// A header has been read (errors before that mean "not this format").
    started: bool,
    /// A call returned ARCHIVE_FATAL: only error_string and free are allowed from now on.
    fatal: bool,
    decode_legacy: &'a dyn Fn(&[u8]) -> String,
}

impl Drop for Reader<'_> {
    fn drop(&mut self) {
        // Its status is ignored: the handle is gone either way, and nothing is left to do.
        // SAFETY: `raw` came from archive_read_new and is freed exactly once, here.
        unsafe { (self.api.read_free)(self.raw) };
        // SAFETY: `input` came from Box::into_raw, and `raw`, the only other user, is gone.
        drop(unsafe { Box::from_raw(self.input) });
    }
}

impl<'a> Reader<'a> {
    fn open(
        api: &'static Api,
        kind: ArchiveKind,
        volumes: &[PathBuf],
        decode_legacy: &'a dyn Fn(&[u8]) -> String,
    ) -> Result<Self, ArchiveError> {
        let input = Box::new(Input::new(volumes.to_vec())?);
        // SAFETY: no preconditions; null is handled below.
        let raw = unsafe { (api.read_new)() };
        if raw.is_null() {
            return Err(ArchiveError::CorruptSystem {
                source: SystemReaderError {
                    code: -30,
                    message: "archive_read_new failed".into(),
                },
            });
        }
        let mut reader = Self {
            api,
            raw,
            input: Box::into_raw(input),
            position: Arc::default(),
            started: false,
            fatal: false,
            decode_legacy,
        };
        let enable: &[unsafe extern "C" fn(*mut RawArchive) -> c_int] = match kind {
            ArchiveKind::Rar => &[api.support_format_rar, api.support_format_rar5],
            ArchiveKind::TarXz => &[api.support_format_tar, api.support_filter_xz],
            ArchiveKind::TarBz2 => &[api.support_format_tar, api.support_filter_bzip2],
            ArchiveKind::TarZst => &[api.support_format_tar, api.support_filter_zstd],
            ArchiveKind::Zip
            | ArchiveKind::Tar
            | ArchiveKind::TarGz
            | ArchiveKind::SevenZip
            | ArchiveKind::SplitZip
            | ArchiveKind::SplitSevenZip => &[],
        };
        for support in enable {
            // SAFETY: `raw` is a fresh, unopened read handle.
            let status = unsafe { support(raw) };
            // ARCHIVE_WARN means "built without the library, will run an external program
            // instead"; refuse rather than run whatever `xz` is on PATH.
            if status != ARCHIVE_OK {
                return Err(ArchiveError::SystemUnsupported {
                    format: kind.label(),
                    source: reader.error(status),
                });
            }
        }
        // Lets it pass over content instead of reading it.
        // SAFETY: `raw` is an unopened read handle.
        unsafe { (api.set_seek_callback)(raw, Input::seek) };
        // SAFETY: as above. `input` lives until after `raw` is freed; there is nothing to do as it
        // is opened or closed, so those callbacks are null.
        let status = unsafe {
            (api.open)(
                raw,
                reader.input.cast(),
                std::ptr::null(),
                Input::read,
                std::ptr::null(),
            )
        };
        if status != ARCHIVE_OK && status != ARCHIVE_WARN {
            reader.fatal |= status == ARCHIVE_FATAL;
            return Err(reader.classify(kind, status, true));
        }
        Ok(reader)
    }

    /// The current error as reported by libarchive.
    fn error(&self, code: c_int) -> SystemReaderError {
        // SAFETY: `input` is valid, and libarchive, its only other user, isn't running.
        if let Some(failed) = unsafe { &(*self.input).failed } {
            return SystemReaderError {
                code,
                message: failed.to_string(),
            };
        }
        // SAFETY: `raw` is valid; the string (if any) is NUL-terminated and owned by the handle.
        let text = unsafe { (self.api.error_string)(self.raw) };
        let message = if text.is_null() {
            format!("libarchive error {code}")
        } else {
            // SAFETY: non-null and NUL-terminated (see above); copied before the next call.
            let bytes = unsafe { CStr::from_ptr(text) }.to_bytes();
            match std::str::from_utf8(bytes) {
                Ok(s) => s.to_owned(),
                Err(_) => (self.decode_legacy)(bytes),
            }
        };
        SystemReaderError { code, message }
    }

    /// Turns a failed open / header read into the most specific error.
    fn classify(&self, kind: ArchiveKind, code: c_int, opening: bool) -> ArchiveError {
        let source = self.error(code);
        // SAFETY: `raw` is valid and not in the fatal state (checked first).
        let encrypted = !self.fatal && unsafe { (self.api.has_encrypted_entries)(self.raw) } > 0;
        let detail = source.message.to_ascii_lowercase();
        if detail.contains("checksum") || detail.contains("crc error") {
            ArchiveError::CorruptSystem { source }
        } else if encrypted || detail.contains("encrypt") {
            ArchiveError::Encrypted
        } else if opening {
            ArchiveError::NotSystemFormat {
                format: kind.label(),
                source,
            }
        } else {
            ArchiveError::CorruptSystem { source }
        }
    }

    fn next(&mut self, kind: ArchiveKind) -> Result<Option<Header>, ArchiveError> {
        if self.fatal {
            return Err(ArchiveError::CorruptSystem {
                source: self.error(ARCHIVE_FATAL),
            });
        }
        let mut entry = std::ptr::null_mut();
        // SAFETY: `raw` is open and not fatal; `entry` receives a pointer owned by the handle.
        let status = unsafe { (self.api.next_header)(self.raw, &raw mut entry) };
        self.fatal |= status == ARCHIVE_FATAL;
        self.update_position();
        match status {
            ARCHIVE_EOF => return Ok(None),
            // A warning (e.g. a name that doesn't fit the ANSI code page) still gives a usable
            // entry; the wide name below is unaffected.
            ARCHIVE_OK | ARCHIVE_WARN if !entry.is_null() => {}
            // Failing on the first header means the format wasn't recognized after all.
            status => return Err(self.classify(kind, status, !self.started)),
        }
        // SAFETY: `entry` is valid until the next next_header call, and every string it returns
        // is NUL-terminated and copied out before then.
        Ok(Some(unsafe { self.header(entry) }))
    }

    /// Copies an entry's fields.
    ///
    /// # Safety
    /// `entry` must be the entry returned by the last successful `next_header` on this handle.
    unsafe fn header(&self, entry: *mut RawEntry) -> Header {
        let api = self.api;
        // SAFETY: `entry` is the current entry (the function contract); the wide and narrow
        // strings libarchive returns for it are NUL-terminated and owned by the entry.
        let wide = unsafe { (api.entry_pathname_w)(entry) };
        let name = if wide.is_null() {
            // No Unicode form: libarchive's bytes are in the ANSI code page, which
            // safe_relative_path decodes with the legacy decoder.
            // SAFETY: as above.
            let narrow = unsafe { (api.entry_pathname)(entry) };
            if narrow.is_null() {
                Vec::new()
            } else {
                // SAFETY: as above; non-null.
                unsafe { CStr::from_ptr(narrow) }.to_bytes().to_vec()
            }
        } else {
            let mut len = 0;
            // SAFETY: as above; every unit up to the terminating NUL is inside the name.
            while unsafe { wide.wrapping_add(len).read() } != 0 {
                len += 1;
            }
            // SAFETY: the `len` units before the NUL were just read.
            String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(wide, len) }).into_bytes()
        };
        // SAFETY: as above.
        let hardlink_w = unsafe { (api.entry_hardlink_w)(entry) };
        // Asked only when there is no wide link name, as before.
        let hardlink = !hardlink_w.is_null() || {
            // SAFETY: as above.
            let narrow = unsafe { (api.entry_hardlink)(entry) };
            !narrow.is_null()
        };
        // SAFETY: as above.
        let filetype = unsafe { (api.entry_filetype)(entry) };
        let kind = match filetype & AE_IFMT {
            _ if hardlink => EntryType::Other,
            AE_IFREG => EntryType::File,
            AE_IFDIR => EntryType::Dir,
            _ => EntryType::Other,
        };
        // SAFETY: as above.
        let size = unsafe { (api.entry_size)(entry) };
        // SAFETY: as above.
        let encrypted = unsafe { (api.entry_is_encrypted)(entry) } != 0;
        Header {
            name,
            size: u64::try_from(size).unwrap_or(0),
            kind,
            encrypted,
        }
    }

    fn update_position(&self) {
        if self.fatal {
            return;
        }
        // SAFETY: `raw` is valid and not fatal; -1 is the raw (compressed) end of the filters.
        let bytes = unsafe { (self.api.filter_bytes)(self.raw, -1) };
        self.position
            .store(u64::try_from(bytes).unwrap_or(0), Ordering::Relaxed);
    }
}

impl Read for Reader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.fatal {
            return Err(io::Error::other(self.error(ARCHIVE_FATAL)));
        }
        // SAFETY: `buf` is valid for `buf.len()` writable bytes; libarchive writes at most that.
        let n = unsafe { (self.api.read_data)(self.raw, buf.as_mut_ptr().cast(), buf.len()) };
        let Ok(n) = usize::try_from(n) else {
            let code = c_int::try_from(n).unwrap_or(ARCHIVE_FATAL);
            self.fatal |= code == ARCHIVE_FATAL;
            return Err(io::Error::other(self.error(code)));
        };
        self.update_position();
        Ok(n)
    }
}

fn volumes_for(kind: ArchiveKind, path: &Path) -> Vec<PathBuf> {
    if kind == ArchiveKind::Rar {
        rar_volumes(path)
    } else {
        vec![path.to_path_buf()]
    }
}

/// Lists entries, stopping at item `max` (a solid RAR has to decode to skip, so the rest is not
/// read just for totals).
pub(super) fn list(
    api: &'static Api,
    kind: ArchiveKind,
    path: &Path,
    max: usize,
    decode_legacy: &dyn Fn(&[u8]) -> String,
) -> Result<ArchiveListing, ArchiveError> {
    let mut reader = Reader::open(api, kind, &volumes_for(kind, path), decode_legacy)?;
    let mut listing = ArchiveListing {
        complete: true,
        ..ArchiveListing::default()
    };
    while let Some(header) = reader.next(kind)? {
        if header.kind == EntryType::Other {
            continue;
        }
        if listing.is_full(max) {
            listing.complete = false;
            break;
        }
        let is_dir = header.kind == EntryType::Dir;
        let item = ArchiveItem {
            path: display_name(&header.name, decode_legacy),
            size: if is_dir { 0 } else { header.size },
            is_dir,
        };
        listing.push(item, max);
    }
    Ok(listing)
}

/// Extracts with the shared rules; progress is compressed bytes read out of all volumes.
pub(super) fn extract(
    api: &'static Api,
    kind: ArchiveKind,
    archive: &Path,
    dest: &Path,
    opts: &ExtractOptions<'_>,
) -> Result<ExtractSummary, ArchiveError> {
    let volumes = volumes_for(kind, archive);
    let total = volumes
        .iter()
        .filter_map(|p| fs::metadata(p).ok())
        .map(|m| m.len())
        .sum();
    let mut reader = Reader::open(api, kind, &volumes, opts.decode_legacy)?;
    let mut summary = ExtractSummary::default();
    let mut progress = ExtractProgress {
        total,
        ..ExtractProgress::default()
    };
    (opts.progress)(progress);
    while let Some(header) = reader.next(kind)? {
        progress.done = reader.position.load(Ordering::Relaxed).min(total);
        (opts.progress)(progress);
        if cancelled(opts) {
            summary.cancelled = true;
            return Ok(summary);
        }
        if !super::matches_member(&header.name, opts) {
            continue;
        }
        let Some(rel) = safe_relative_path(&header.name, opts.decode_legacy)
            .filter(|rel| opts.test_only || super::clear_archive_path(dest, rel))
        else {
            summary.skipped_unsafe += 1;
            continue;
        };
        let target = dest.join(&rel);
        match header.kind {
            EntryType::Dir => {
                if !opts.test_only {
                    fs::create_dir_all(&target).map_err(|source| ArchiveError::Create {
                        path: target.clone(),
                        source,
                    })?;
                }
                summary.dirs += 1;
            }
            EntryType::File => {
                if header.encrypted {
                    return Err(ArchiveError::Encrypted);
                }
                let position = Arc::clone(&reader.position);
                let mut on_bytes = |_: u64| {
                    progress.done = position.load(Ordering::Relaxed).min(total);
                    (opts.progress)(progress);
                };
                write_new_file(&target, &mut reader, None, &mut on_bytes, opts)?
                    .count(&mut summary);
                progress.files = summary.files;
                if opts.member.is_some() && summary.files > 0 {
                    break;
                }
            }
            EntryType::Other => summary.skipped_unsafe += 1,
        }
    }
    summary.cancelled = cancelled(opts);
    if !summary.cancelled {
        // The position stops short of the end (trailing headers are never read).
        progress.done = total;
        (opts.progress)(progress);
    }
    Ok(summary)
}
