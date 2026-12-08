//! In-process archive component ABI. Requests and responses are UTF-8 JSON. Paths use UTF-16
//! code units to preserve every Windows file name. All pointers are borrowed for one call.

use std::ffi::{OsString, c_void};
use std::os::windows::ffi::{OsStrExt as _, OsStringExt as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use serde::{Deserialize, Serialize};

use super::{ArchiveKind, ArchiveListing, CompressSummary, ExtractSummary};

/// Archive DLL ABI version, also checked by the component manager.
pub const ABI: u32 = 2;

/// Shared layout for recovery when a component cannot be loaded.
pub const CACHE: crate::session_cache::SessionCache = crate::session_cache::SessionCache {
    staging: "member-",
    edits: "edit-",
    record: "baseline",
};

/// A request to the archive engine.
#[derive(Serialize, Deserialize)]
pub enum Operation {
    /// Lifecycle of a private editor copy.
    Editor(EditRequest),
    /// Scan archive metadata. With no path, read through the host's stream callbacks.
    List(ArchiveKind, Option<Vec<u16>>, usize, Option<String>),
    /// Extract all members or one selected member into a host-supplied directory.
    Extract {
        /// Archive format.
        kind: ArchiveKind,
        /// Source path.
        source: Vec<u16>,
        /// Destination path.
        destination: Vec<u16>,
        /// Password, if supplied by the host.
        password: Option<String>,
        /// Maximum number of ZIP workers.
        workers: usize,
        /// Optional archive display path to extract.
        member: Option<String>,
    },
    /// Extract selected files and directory trees. A separate verb prevents old engines from extracting everything.
    Select(
        ArchiveKind,
        Vec<u16>,
        Vec<u16>,
        Option<String>,
        std::collections::HashSet<String>,
    ),
    /// Verify decoded contents without storing the files.
    Test(ArchiveKind, Vec<u16>, Vec<u16>, Option<String>),
    /// Move selected member roots within an archive.
    Move(
        ArchiveKind,
        Vec<u16>,
        std::collections::HashSet<String>,
        String,
    ),
    /// Add sources under an archive directory.
    Add(Vec<Vec<u16>>, Vec<u16>, String),
    /// Replace a member if the archive still has the observed length and modification time.
    Replace(Vec<u16>, Vec<u16>, String, u64, std::time::SystemTime),
    /// Remove selected paths if the source has not changed.
    Delete(
        Vec<u16>,
        std::collections::HashSet<String>,
        u64,
        std::time::SystemTime,
    ),
    /// Create a ZIP from source paths.
    Compress(Vec<Vec<u16>>, Vec<u16>),
}

/// Length and last-write time observed together on one open handle.
pub type Stamp = (u64, std::time::SystemTime);

/// The host passes paths through this private, synchronous component interface.
#[derive(Serialize, Deserialize)]
pub enum EditRequest {
    /// Record the baseline before handing the member to Windows.
    Record(Vec<u16>, String, [u8; 32]),
    /// Check whether the current version can be removed or should be presented to the user.
    Probe {
        /// Private session directory.
        root: Vec<u16>,
        /// Absolute path of the editor copy.
        member: Vec<u16>,
        /// Digest recorded at extraction.
        original: [u8; 32],
        /// Prior sample used to establish stability.
        previous: Option<Stamp>,
        /// Stamp of the last version examined.
        known: Stamp,
        /// Recheck contents after a handle was released.
        released: bool,
        /// Try to finish a closed editor session.
        finish: bool,
    },
    /// Remove a version explicitly approved for deletion.
    Discard(Vec<u16>, Vec<u16>, [u8; 32]),
    /// Commit a confirmed version, keeping its verified handle throughout.
    Commit {
        /// Private session directory.
        root: Vec<u16>,
        /// Absolute path of the editor copy.
        member: Vec<u16>,
        /// Target archive path.
        archive: Vec<u16>,
        /// Member path inside the archive.
        name: String,
        /// Archive stamp observed before editing.
        stamp: Stamp,
        /// User-confirmed content digest.
        digest: [u8; 32],
    },
    /// Purge the cache and recover outstanding edits during removal.
    Purge(Vec<u16>, Option<Vec<u16>>, bool),
    /// Recover abandoned sessions after logoff.
    Sweep(Vec<u16>),
}

#[derive(Serialize, Deserialize)]
/// Outcome of one editor operation.
pub enum EditReply {
    /// File names indicating that a document is owned by an editor.
    Watch(Vec<String>),
    /// Recovery directory created by uninstall, if needed.
    Purged(Option<Vec<u16>>),
    /// A bookkeeping operation completed.
    Done,
    /// Sample without a decision, or a stable changed digest.
    Sample(Stamp, Option<[u8; 32]>),
    /// The current document has an Office owner.
    Owner,
    /// An external user holds an incompatible handle.
    Busy,
    /// The member path is missing.
    Missing,
    /// The confirmed version was removed.
    Removed,
}

/// Output returned once, synchronously, through the host's sink.
#[derive(Serialize, Deserialize)]
pub enum Reply {
    /// Result of an editor lifecycle operation.
    Editor(EditReply),
    /// A completed archive edit.
    Updated,
    /// A directory listing.
    Listing(ArchiveListing),
    /// Extraction counts and cancellation state.
    Extracted(ExtractSummary),
    /// Compression counts and cancellation state.
    Compressed(CompressSummary),
    /// The user needs to enter a password.
    Encrypted,
    /// The password supplied by the user failed.
    WrongPassword,
    /// An engine error with localized text and the unsupported-format flag.
    Failed(String, bool),
}

/// Synchronously copies a byte slice into the receiver's memory.
pub type Sink = unsafe extern "C" fn(*mut c_void, *const u8, usize);

/// Host-provided functions. The progress callback may run on multiple extractor threads.
#[repr(C)]
pub struct Host {
    /// Opaque host state, kept alive until all callbacks return.
    pub context: *mut c_void,
    /// A borrowed atomic flag set by the host on cancellation.
    pub cancel: *const AtomicBool,
    /// Receives the JSON reply.
    pub output: Sink,
    /// Reports work done, total work and completed files.
    pub progress: unsafe extern "C" fn(*mut c_void, u64, u64, u64),
    /// Decodes a legacy archive name, sending UTF-8 to the given sink.
    pub decode: unsafe extern "C" fn(*mut c_void, *const u8, usize, Sink, *mut c_void),
    /// Converts seconds since the Unix epoch to six local calendar parts in the output array.
    pub local_time: unsafe extern "C" fn(*mut c_void, i64, *mut [u16; 6]) -> bool,
    /// Reads from the optional archive stream, returning bytes read or -1.
    pub read: unsafe extern "C" fn(*mut c_void, *mut u8, usize) -> isize,
    /// Seeks the optional stream (0 absolute, 1 relative, 2 from end).
    pub seek: unsafe extern "C" fn(*mut c_void, u8, i64, *mut u64) -> bool,
}

/// Exported function. True means it supplied a reply.
pub type Invoke = unsafe extern "C" fn(*const Host, *const u8, usize, *const u8, usize) -> bool;

/// Encodes a file path for transport.
pub fn path_to_wire(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().collect()
}

/// Decodes a transported file path.
pub fn path_from_wire(path: &[u16]) -> PathBuf {
    OsString::from_wide(path).into()
}

/// Receiver for a trusted ABI peer's borrowed byte slice.
///
/// # Safety
/// `context` must hold an exclusive, valid `Vec<u8>` pointer. `data` must point to `length` bytes.
pub unsafe extern "C" fn collect(context: *mut c_void, data: *const u8, length: usize) {
    // SAFETY: The caller provides an exclusive pointer to the output vector.
    let out = unsafe { &mut *context.cast::<Vec<u8>>() };
    // SAFETY: The caller keeps the borrowed input valid for this call.
    let bytes = unsafe { std::slice::from_raw_parts(data, length) };
    out.extend_from_slice(bytes);
}
