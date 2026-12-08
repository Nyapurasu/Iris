//! Official archive component. Iris owns all UI and controls when to load this DLL.

#![cfg_attr(
    test,
    expect(
        clippy::unwrap_used,
        clippy::panic,
        reason = "a failing test should stop right there"
    )
)]

mod edit_session;
mod edits;
pub mod engine;
pub use edits::editor_operation;

use std::ffi::c_void;
use std::io::{self, Read, Seek, SeekFrom};
use std::time::UNIX_EPOCH;

use iris_core::archive::wire::{self, Host, Operation, Reply};
use iris_core::archive::{ArchiveError, CompressOptions, ExtractOptions, ExtractProgress};

/// Invokes one archive operation. This interface is private to Iris.
///
/// # Safety
/// The host and byte slices must satisfy the archive v1 ABI for the full synchronous call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn iris_archive_v1(
    host: *const Host,
    request: *const u8,
    length: usize,
    locale: *const u8,
    locale_length: usize,
) -> bool {
    // SAFETY: The ABI caller supplies a live Host or null.
    let Some(host) = (unsafe { host.as_ref() }) else {
        return false;
    };
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // SAFETY: The caller keeps the serialized request buffer live for the call.
        let request = unsafe { std::slice::from_raw_parts(request, length) };
        // SAFETY: The caller keeps the locale buffer live for the call.
        let locale = unsafe { std::slice::from_raw_parts(locale, locale_length) };
        if let Ok(locale) = std::str::from_utf8(locale) {
            rust_i18n::set_locale(locale);
        }
        let Ok(operation) = serde_json::from_slice(request) else {
            return false;
        };
        let reply = run(host, operation).unwrap_or_else(error_reply);
        let Ok(json) = serde_json::to_vec(&reply) else {
            return false;
        };
        // SAFETY: The host supplies a live callback and the JSON buffer outlives it.
        unsafe { (host.output)(host.context, json.as_ptr(), json.len()) };
        true
    }))
    .unwrap_or(false)
}

fn error_reply(error: ArchiveError) -> Reply {
    match error {
        ArchiveError::Encrypted => Reply::Encrypted,
        ArchiveError::WrongPassword => Reply::WrongPassword,
        other => {
            let unsupported = matches!(
                other,
                ArchiveError::UnsupportedMethod { .. }
                    | ArchiveError::SystemUnsupported { .. }
                    | ArchiveError::SystemReaderMissing { .. }
            );
            Reply::Failed(other.to_string(), unsupported)
        }
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "dispatches the archive wire operations in one exhaustive match"
)]
fn run(host: &Host, operation: Operation) -> Result<Reply, ArchiveError> {
    let decode_cb = host.decode;
    let progress_cb = host.progress;
    // Callback data is shared only for this operation. The host's decode/progress closures are Sync.
    let context = host.context as usize;
    let decode = |input: &[u8]| {
        let mut output = Vec::<u8>::new();
        // SAFETY: The host supplies a live callback. Both buffers stay valid until it returns.
        unsafe {
            decode_cb(
                context as *mut c_void,
                input.as_ptr(),
                input.len(),
                wire::collect,
                (&raw mut output).cast(),
            );
        }
        String::from_utf8_lossy(&output).into_owned()
    };
    // SAFETY: The host supplies a thread-safe callback and keeps its context alive.
    let progress = |p: ExtractProgress| unsafe {
        progress_cb(context as *mut c_void, p.done, p.total, p.files);
    };
    // SAFETY: The caller provides a shared cancellation flag live for the operation.
    let cancel = unsafe { &*host.cancel };
    match operation {
        Operation::Editor(request) => editor_operation(request, cancel, &decode).map(Reply::Editor),
        Operation::List(kind, Some(path), max, password) => engine::list_path_with_password(
            kind,
            &wire::path_from_wire(&path),
            max,
            &decode,
            password.as_deref(),
        )
        .map(Reply::Listing),
        Operation::List(kind, None, max, _) => {
            engine::list(kind, Stream(host), max, &decode).map(Reply::Listing)
        }
        Operation::Extract {
            kind,
            source,
            destination,
            password,
            workers,
            member,
        } => engine::extract(
            &wire::path_from_wire(&source),
            &wire::path_from_wire(&destination),
            kind,
            &ExtractOptions {
                test_only: false,
                selection: None,
                cancel,
                progress: &progress,
                decode_legacy: &decode,
                password: password.as_deref(),
                workers: if member.is_some() { 1 } else { workers },
                member: member.as_deref(),
            },
        )
        .map(Reply::Extracted),
        Operation::Move(kind, source, roots, dest) => engine::move_members(
            &wire::path_from_wire(&source),
            kind,
            &roots,
            &dest,
            cancel,
            &decode,
        )
        .map(|()| Reply::Updated),
        Operation::Delete(path, roots, len, modified) => engine::delete_members(
            &wire::path_from_wire(&path),
            &roots,
            (len, modified),
            cancel,
            &decode,
        )
        .map(|()| Reply::Updated),
        Operation::Replace(archive_path, edit, member, size, modified) => engine::replace_member(
            &wire::path_from_wire(&archive_path),
            &wire::path_from_wire(&edit),
            &member,
            (size, modified),
            cancel,
            &decode,
        )
        .map(|()| Reply::Updated),
        Operation::Test(kind, source, scratch, password) => engine::extract(
            &wire::path_from_wire(&source),
            &wire::path_from_wire(&scratch),
            kind,
            &ExtractOptions {
                test_only: true,
                selection: None,
                member: None,
                workers: 1,
                decode_legacy: &decode,
                progress: &progress,
                cancel,
                password: password.as_deref(),
            },
        )
        .map(Reply::Extracted),
        Operation::Select(kind, source, destination, password, roots) => engine::extract(
            &wire::path_from_wire(&source),
            &wire::path_from_wire(&destination),
            kind,
            &ExtractOptions {
                test_only: false,
                member: None,
                selection: Some(&roots),
                cancel,
                progress: &progress,
                decode_legacy: &decode,
                password: password.as_deref(),
                workers: 1,
            },
        )
        .map(Reply::Extracted),
        Operation::Add(paths, dest, folder) => {
            let time_cb = host.local_time;
            engine::add_files(
                &paths
                    .iter()
                    .map(|p| wire::path_from_wire(p))
                    .collect::<Vec<_>>(),
                &wire::path_from_wire(&dest),
                &folder,
                &decode,
                &CompressOptions {
                    cancel,
                    progress: &progress,
                    local_time: &|time| {
                        let mut parts = [0; 6];
                        let secs =
                            i64::try_from(time.duration_since(UNIX_EPOCH).ok()?.as_secs()).ok()?;
                        // SAFETY: The live host callback writes into the local output array.
                        unsafe { (time_cb)(context as *mut c_void, secs, &raw mut parts) }
                            .then_some(parts)
                    },
                },
            )
            .map(Reply::Compressed)
        }
        Operation::Compress(paths, dest) => {
            let time_cb = host.local_time;
            let local_time = |time: std::time::SystemTime| {
                let seconds = match time.duration_since(UNIX_EPOCH) {
                    Ok(after) => i64::try_from(after.as_secs()).ok()?,
                    Err(before) => -i64::try_from(before.duration().as_secs()).ok()?,
                };
                let mut parts = [0; 6];
                // SAFETY: The live host callback writes into the local output array.
                unsafe { time_cb(context as *mut c_void, seconds, &raw mut parts) }.then_some(parts)
            };
            engine::compress(
                &paths
                    .iter()
                    .map(|p| wire::path_from_wire(p))
                    .collect::<Vec<_>>(),
                &wire::path_from_wire(&dest),
                &CompressOptions {
                    cancel,
                    progress: &progress,
                    local_time: &local_time,
                },
            )
            .map(Reply::Compressed)
        }
    }
}

// The archive readers require a 'static reader type. The stream itself never escapes run().
struct Stream(*const Host);

impl Read for Stream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        // SAFETY: Stream is used only during the synchronous call that owns Host.
        let host = unsafe { &*self.0 };
        // SAFETY: The host owns the callback and the caller lends its exclusive buffer.
        let read = unsafe { (host.read)(host.context, buffer.as_mut_ptr(), buffer.len()) };
        usize::try_from(read)
            .ok()
            .filter(|n| *n <= buffer.len())
            .ok_or_else(|| io::Error::other("Could not read archive stream"))
    }
}

impl Seek for Stream {
    fn seek(&mut self, offset: SeekFrom) -> io::Result<u64> {
        let (origin, offset) = match offset {
            SeekFrom::Start(n) => (0, i64::try_from(n).map_err(io::Error::other)?),
            SeekFrom::Current(n) => (1, n),
            SeekFrom::End(n) => (2, n),
        };
        // SAFETY: Stream is used only during the synchronous call that owns Host.
        let host = unsafe { &*self.0 };
        let mut position = 0;
        // SAFETY: The host owns the callback and position is a live out parameter.
        unsafe { (host.seek)(host.context, origin, offset, &raw mut position) }
            .then_some(position)
            .ok_or_else(|| io::Error::other("Could not seek archive stream"))
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test fixtures and the ABI must work")]
mod tests {
    use super::*;
    use iris_core::archive::ArchiveKind;
    use std::sync::atomic::AtomicBool;

    unsafe extern "C" fn no_progress(_: *mut c_void, _: u64, _: u64, _: u64) {}
    unsafe extern "C" fn no_decode(
        _: *mut c_void,
        _: *const u8,
        _: usize,
        _: wire::Sink,
        _: *mut c_void,
    ) {
    }
    unsafe extern "C" fn no_time(_: *mut c_void, _: i64, _: *mut [u16; 6]) -> bool {
        false
    }
    unsafe extern "C" fn no_read(_: *mut c_void, _: *mut u8, _: usize) -> isize {
        -1
    }
    unsafe extern "C" fn no_seek(_: *mut c_void, _: u8, _: i64, _: *mut u64) -> bool {
        false
    }

    fn request(operation: Operation) -> Reply {
        let mut reply = Vec::<u8>::new();
        let cancel = AtomicBool::new(false);
        let host = Host {
            context: std::ptr::from_mut(&mut reply).cast(),
            cancel: &raw const cancel,
            output: wire::collect,
            progress: no_progress,
            decode: no_decode,
            local_time: no_time,
            read: no_read,
            seek: no_seek,
        };
        let request = serde_json::to_vec(&operation).unwrap();
        // SAFETY: Host, input, locale, and output stay live until the ABI call returns.
        assert!(unsafe {
            iris_archive_v1(
                &raw const host,
                request.as_ptr(),
                request.len(),
                b"en".as_ptr(),
                2,
            )
        });
        serde_json::from_slice(&reply).unwrap()
    }

    #[test]
    fn creates_lists_opens_and_deletes_members_through_the_component_abi() {
        let root = tempfile::tempdir().unwrap();
        let first = root.path().join("first.txt");
        let second = root.path().join("第二.txt");
        std::fs::write(&first, b"first").unwrap();
        std::fs::write(&second, b"second").unwrap();
        let archive = root.path().join("archive.zip");
        let source = wire::path_to_wire(&archive);
        let reply = request(Operation::Compress(
            vec![wire::path_to_wire(&first), wire::path_to_wire(&second)],
            source.clone(),
        ));
        assert!(matches!(reply, Reply::Compressed(summary) if summary.files == 2));
        let reply = request(Operation::List(
            ArchiveKind::Zip,
            Some(source.clone()),
            20,
            None,
        ));
        assert!(matches!(reply, Reply::Listing(listing) if listing.items.len() == 2));
        let output = root.path().join("opened");
        let reply = request(Operation::Extract {
            kind: ArchiveKind::Zip,
            source: source.clone(),
            destination: wire::path_to_wire(&output),
            password: None,
            workers: 1,
            member: Some("第二.txt".into()),
        });
        assert!(
            matches!(reply, Reply::Extracted(summary) if summary.files == 1 && summary.member_digest == Some(<sha2::Sha256 as sha2::Digest>::digest(b"second").into()))
        );
        assert_eq!(std::fs::read(output.join("第二.txt")).unwrap(), b"second");
        assert!(!output.join("first.txt").exists());

        let meta = std::fs::metadata(&archive).unwrap();
        let selected = std::collections::HashSet::from(["第二.txt".to_owned()]);
        let reply = request(Operation::Delete(
            source.clone(),
            selected,
            meta.len(),
            meta.modified().unwrap(),
        ));
        assert!(matches!(reply, Reply::Updated));
        let reply = request(Operation::List(ArchiveKind::Zip, Some(source), 20, None));
        assert!(
            matches!(reply, Reply::Listing(listing) if listing.items.len() == 1 && listing.items[0].path == "first.txt")
        );
    }
}
