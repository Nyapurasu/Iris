//! Types and path rules shared with the optional archive engine.
use rust_i18n::t;
use std::io;
use std::path::{Component, PathBuf};
use std::sync::atomic::AtomicBool;

/// Versioned Windows ABI for the official archive component.
#[cfg(windows)]
pub mod wire;
#[test]
fn preview_path_stays_on_one_line() {
    assert_eq!(one_line("a\r\nb\nc"), "a  b c");
    assert!(matches!(
        one_line("folder/name"),
        std::borrow::Cow::Borrowed(_)
    ));
}

/// Keep archive names on one preview row without changing the stored path.
pub fn one_line(name: &str) -> std::borrow::Cow<'_, str> {
    if name.chars().any(char::is_control) {
        name.chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect::<String>()
            .into()
    } else {
        name.into()
    }
}

/// Archive format, detected from the file name.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArchiveKind {
    /// `.zip` (stored or deflate).
    Zip,
    /// Uncompressed `.tar`.
    Tar,
    /// Gzip-compressed tar (`.tar.gz`, `.tgz`).
    TarGz,
    /// xz-compressed tar (`.tar.xz`, `.txz`), read by Windows' libarchive.
    TarXz,
    /// bzip2-compressed tar (`.tar.bz2`, `.tbz2`, `.tbz`), read by Windows' libarchive.
    TarBz2,
    /// Zstandard-compressed tar (`.tar.zst`, `.tzst`), read by Windows' libarchive.
    TarZst,
    /// `.7z`, decoded in-process (sevenz-rust2).
    SevenZip,
    /// `.rar` (RAR4 and RAR5, and the first volume of a `.partN.rar` set), read by Windows'
    /// libarchive.
    Rar,
    /// A ZIP archive divided into numbered byte ranges starting at `.zip.001`.
    SplitZip,
    /// A 7z archive divided into numbered byte ranges starting at `.7z.001`.
    SplitSevenZip,
}

impl ArchiveKind {
    /// Whether the archive must be read from a file on disk (Windows' libarchive opens files by
    /// path, and multi-volume sets need the sibling files), so [`list_path`] is needed instead of
    /// [`list`].
    pub const fn needs_path(self) -> bool {
        matches!(
            self,
            Self::TarXz
                | Self::TarBz2
                | Self::TarZst
                | Self::Rar
                | Self::SplitZip
                | Self::SplitSevenZip
        )
    }

    /// Short format name for messages.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Zip | Self::SplitZip => "zip",
            Self::Tar => "tar",
            Self::TarGz => "tar.gz",
            Self::TarXz => "tar.xz",
            Self::TarBz2 => "tar.bz2",
            Self::TarZst => "tar.zst",
            Self::SevenZip | Self::SplitSevenZip => "7z",
            Self::Rar => "RAR",
        }
    }
}

/// Supported extensions, longest first (`.tar.gz` must match before `.tar`).
const SUFFIXES: &[(&str, ArchiveKind)] = &[
    (".zip.001", ArchiveKind::SplitZip),
    (".7z.001", ArchiveKind::SplitSevenZip),
    (".tar.gz", ArchiveKind::TarGz),
    (".tar.xz", ArchiveKind::TarXz),
    (".tar.bz2", ArchiveKind::TarBz2),
    (".tar.zst", ArchiveKind::TarZst),
    (".tbz2", ArchiveKind::TarBz2),
    (".tzst", ArchiveKind::TarZst),
    (".tgz", ArchiveKind::TarGz),
    (".txz", ArchiveKind::TarXz),
    (".tbz", ArchiveKind::TarBz2),
    (".zip", ArchiveKind::Zip),
    (".tar", ArchiveKind::Tar),
    (".rar", ArchiveKind::Rar),
    (".7z", ArchiveKind::SevenZip),
];

/// Case-insensitive suffix match (`get` avoids slicing inside a multibyte char).
fn suffix_len(name: &str) -> Option<(usize, ArchiveKind)> {
    let (len, kind) = SUFFIXES.iter().find_map(|(suffix, kind)| {
        let start = name.len().checked_sub(suffix.len())?;
        name.get(start..)?
            .eq_ignore_ascii_case(suffix)
            .then_some((suffix.len(), *kind))
    })?;
    if kind == ArchiveKind::Rar
        && let Some(part) = rar_part(&name[..name.len() - len])
    {
        // libarchive can only read a set from its first volume, so later parts aren't offered;
        // the folder name drops ".part1" too.
        return (part.number == 1).then_some((len + part.suffix_len, kind));
    }
    Some((len, kind))
}

/// The `.partN` in `name.partN.rar` (the stem passed here has `.rar` removed).
#[derive(Debug, PartialEq, Eq)]
pub struct RarPart {
    /// Length of `.partN`.
    pub suffix_len: usize,
    /// Number of digits (`part01` → 2), kept when naming the next volumes.
    pub width: usize,
    /// One-based volume number.
    pub number: u32,
}

/// Parse a numbered RAR volume stem.
pub fn rar_part(stem: &str) -> Option<RarPart> {
    let dot = stem.rfind('.')?;
    let tail = &stem[dot + 1..];
    if !tail.get(..4)?.eq_ignore_ascii_case("part") {
        return None;
    }
    let digits = tail.get(4..)?;
    if digits.is_empty() || digits.len() > 6 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(RarPart {
        suffix_len: stem.len() - dot,
        width: digits.len(),
        number: digits.parse().ok()?,
    })
}

/// Why an archive could not be extracted, compressed or listed.
///
/// Display is the localized, user-facing message (`archive.*` keys in `core.yml`). Cancellation is
/// not an error: it is reported through `cancelled` in the summaries.
#[derive(Debug, thiserror::Error)]
pub enum ArchiveError {
    /// A compatible archive component is required.
    #[error("{}", t!("archive.component_required"))]
    Unavailable,
    /// Error returned by the native component.
    #[error("{message}")]
    Component {
        /// Localized message from the engine.
        message: String,
        /// Whether this decoder is missing or cannot handle the method.
        unsupported: bool,
    },

    /// The destination archive already exists; compressing never overwrites.
    #[error("{}", t!("archive.exists", path = .path.display()))]
    Exists {
        /// The existing destination.
        path: PathBuf,
    },
    /// A folder or the archive file could not be created.
    #[error("{}", t!("archive.create_failed", path = .path.display(), error = .source))]
    Create {
        /// What was being created.
        path: PathBuf,
        /// Underlying error.
        #[source]
        source: io::Error,
    },
    /// The archive file could not be opened.
    #[error("{}", t!("archive.open_failed", error = .source))]
    Open {
        /// The archive.
        path: PathBuf,
        /// Underlying error.
        #[source]
        source: io::Error,
    },
    /// An extracted file could not be written.
    #[error("{}", t!("archive.write_failed", path = .path.display(), error = .source))]
    Write {
        /// The file being written.
        path: PathBuf,
        /// Underlying error.
        #[source]
        source: io::Error,
    },
    /// An entry's data could not be read from the archive.
    #[error("{}", t!("archive.read_failed", name = .path.display(), error = .source))]
    Read {
        /// Where the entry was being extracted to.
        path: PathBuf,
        /// Underlying error.
        #[source]
        source: io::Error,
    },
    /// The file is not a valid zip.
    #[error("{}", t!("archive.not_zip", error = .source))]
    NotZip {
        /// Underlying error.
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    /// The file is not a valid tar.
    #[error("{}", t!("archive.not_tar", error = .source))]
    NotTar {
        /// Underlying error.
        #[source]
        source: io::Error,
    },
    /// A zip entry is damaged.
    #[error("{}", t!("archive.corrupt", error = .source))]
    CorruptZip {
        /// Underlying error.
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    /// A tar entry is damaged.
    #[error("{}", t!("archive.corrupt", error = .source))]
    CorruptTar {
        /// Underlying error.
        #[source]
        source: io::Error,
    },
    /// The zip writer failed while compressing.
    #[error("{}", t!("archive.zip_failed", error = .source))]
    Zip {
        /// Underlying error.
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    /// A source file could not be read while compressing.
    #[error("{}", t!("archive.zip_failed", error = .source))]
    ReadSource {
        /// The file being added.
        path: PathBuf,
        /// Underlying error.
        #[source]
        source: io::Error,
    },
    /// The zip being created could not be written.
    #[error("{}", t!("archive.zip_failed", error = .source))]
    WriteZip {
        /// Underlying error.
        #[source]
        source: io::Error,
    },
    /// The file is not a valid 7z archive.
    #[error("{}", t!("archive.not_format", format = "7z", error = .source))]
    NotSevenZip {
        /// Underlying error.
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    /// A 7z entry is damaged (bad CRC, truncated stream...).
    #[error("{}", t!("archive.corrupt", error = .source))]
    CorruptSevenZip {
        /// Underlying error.
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    /// The archive (or an entry in it) is password-protected and no password was given.
    #[error("{}", t!("archive.encrypted"))]
    Encrypted,
    /// The password given doesn't open the archive (or the encrypted data is damaged: the two
    /// can't be told apart).
    #[error("{}", t!("archive.wrong_password"))]
    WrongPassword,
    /// The archive uses a compression method the reader doesn't implement.
    #[error("{}", t!("archive.unsupported_method", method = .method))]
    UnsupportedMethod {
        /// Method name as reported by the decoder.
        method: String,
    },
    /// Windows' libarchive doesn't recognize the file as the expected format.
    #[error("{}", t!("archive.not_format", format = .format, error = .source))]
    NotSystemFormat {
        /// Format label (`RAR`, `tar.xz`...).
        format: &'static str,
        /// What libarchive reported.
        #[source]
        source: SystemReaderError,
    },
    /// Windows' libarchive failed in the middle of the archive.
    #[error("{}", t!("archive.corrupt", error = .source))]
    CorruptSystem {
        /// What libarchive reported.
        #[source]
        source: SystemReaderError,
    },
    /// Neither archiveint.dll nor tar.exe is available, so this format can't be read at all.
    #[error("{}", t!("archive.system_missing", format = .format))]
    SystemReaderMissing {
        /// Format label (`RAR`, `tar.xz`...).
        format: &'static str,
    },
    /// Only the older tar.exe is available and it can't read this file: either the file is damaged
    /// or that tar.exe predates support for the format (Windows 10's has no RAR5, xz or zstd).
    #[error("{}", t!("archive.system_unsupported", format = .format, error = .source))]
    SystemUnsupported {
        /// Format label (`RAR`, `tar.xz`...).
        format: &'static str,
        /// What tar.exe reported.
        #[source]
        source: SystemReaderError,
    },
    /// tar.exe crashed. Its front end converts names to the ANSI code page and crashes on names
    /// that don't fit, so this is reported as a file name problem.
    #[error("{}", t!("archive.system_names"))]
    TarNames {
        /// Exit code and what tar.exe printed.
        #[source]
        source: SystemReaderError,
    },
    /// tar.exe failed for another reason.
    #[error("{}", t!("archive.tar_failed", error = .source))]
    TarFailed {
        /// Exit code and what tar.exe printed.
        #[source]
        source: SystemReaderError,
    },
    /// tar.exe could not be started.
    #[error("{}", t!("archive.run_failed", path = .path.display(), error = .source))]
    RunTar {
        /// tar.exe's path.
        path: PathBuf,
        /// Underlying error.
        #[source]
        source: io::Error,
    },
    /// [`list`] was given a stream for a kind that can only be read from a file
    /// ([`ArchiveKind::needs_path`]); use [`list_path`].
    #[error("{}", t!("archive.needs_file", format = .format))]
    NeedsFile {
        /// Format label.
        format: &'static str,
    },
}

/// An error reported by Windows' libarchive (archiveint.dll) or by tar.exe.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct SystemReaderError {
    /// libarchive's status code, or tar.exe's exit code.
    pub code: i32,
    /// The message as reported (libarchive's text is English, decoded from the ANSI code page).
    pub message: String,
}

/// Whether a file can be extracted, by name.
pub fn archive_kind(name: &str) -> Option<ArchiveKind> {
    suffix_len(name).map(|(_, kind)| kind)
}

/// Folder name for "Extract to <name>\": the archive name without its extension.
pub fn folder_name_for(archive_name: &str) -> String {
    let cut = suffix_len(archive_name).map_or(0, |(len, _)| len);
    let stem = archive_name[..archive_name.len() - cut].trim_end_matches(['.', ' ']);
    if stem.is_empty() {
        t!("archive.folder_fallback").into_owned()
    } else {
        stem.to_owned()
    }
}

/// Progress report passed to [`ExtractOptions::progress`] and [`CompressOptions::progress`].
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExtractProgress {
    /// Progress and total (uncompressed size for zip and 7z; compressed bytes read for tar and the
    /// formats read by Windows' libarchive).
    pub done: u64,
    /// Final value of `done` (same unit).
    pub total: u64,
    /// Files written so far.
    pub files: u64,
}

/// Result of [`extract`].
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExtractSummary {
    /// SHA-256 of a single member, accumulated while its bytes are written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member_digest: Option<[u8; 32]>,
    /// Files extracted.
    pub files: u64,
    /// Folder entries created (or already present).
    pub dirs: u64,
    /// Skipped because the destination already had that name (no overwrite).
    pub skipped_existing: u64,
    /// Skipped as unsafe path or unsupported type (links etc.).
    pub skipped_unsafe: u64,
    /// Stopped by `cancel`; files extracted before that are kept.
    pub cancelled: bool,
}

/// Callbacks and cancellation for [`extract`].
pub struct ExtractOptions<'a> {
    /// Set from another thread to stop as soon as possible.
    pub cancel: &'a AtomicBool,
    /// Called periodically from the extracting thread.
    pub progress: &'a (dyn Fn(ExtractProgress) + Sync),
    /// Decoder for non-UTF-8 names.
    pub decode_legacy: &'a (dyn Fn(&[u8]) -> String + Sync),
    /// For a password-protected zip or 7z (#346); `None` until the user gives one.
    pub password: Option<&'a str>,
    /// Most threads a zip with many files is extracted on, this one included; 1 extracts entry
    /// by entry on this thread. Other formats always use one. The caller passes more only where
    /// writing in parallel pays (solid-state drives).
    pub workers: usize,
    /// Decode file data to a sink for the integrity test.
    pub test_only: bool,
    /// Materialize just this display path, when opening a member.
    pub member: Option<&'a str>,
    /// Selected archive-relative roots, including complete directory trees.
    pub selection: Option<&'a std::collections::HashSet<String>>,
}

/// Result of compressing.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CompressSummary {
    /// Files added.
    pub files: u64,
    /// Folders added.
    pub dirs: u64,
    /// Skipped links and unreadable items.
    pub skipped: u64,
    /// Cancelled by the user (no partial archive is left).
    pub cancelled: bool,
}

/// Callbacks and cancellation for compressing.
pub struct CompressOptions<'a> {
    /// Set from another thread to stop; the partial archive is deleted.
    pub cancel: &'a AtomicBool,
    /// Progress in bytes compressed / total (same `ExtractProgress` type, shared by the toast).
    pub progress: &'a (dyn Fn(ExtractProgress) + Sync),
    /// Converts a modified time to local (year, month, day, hour, minute, second); zip stores local
    /// time.
    pub local_time: &'a (dyn Fn(std::time::SystemTime) -> Option<[u16; 6]> + Sync),
}

/// One item in an archive (for previews).
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ArchiveItem {
    /// Path in the archive (`/`-separated, no trailing `/` for folders).
    pub path: String,
    /// Uncompressed size in bytes (0 for folders).
    pub size: u64,
    /// Folder entry.
    pub is_dir: bool,
}

/// Archive contents listing.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct ArchiveListing {
    /// The archive contains encrypted entries.
    #[serde(default)]
    pub encrypted: bool,
    /// The archive uses several files and cannot be rewritten in place.
    #[serde(default)]
    pub split: bool,
    /// First `max` items in archive order ([`Self::into_tree_order`] sorts them for display).
    pub items: Vec<ArchiveItem>,
    /// Files counted (all of them only if `complete`).
    pub files: usize,
    /// Folders counted (all of them only if `complete`).
    pub dirs: usize,
    /// Total uncompressed size.
    pub size: u64,
    /// Whether the whole archive was read (tar needs a full read for totals; we stop when there are
    /// too many).
    pub complete: bool,
}

impl ArchiveListing {
    /// Counts `item` and keeps it if fewer than `max` are kept.
    pub fn push(&mut self, item: ArchiveItem, max: usize) {
        if item.is_dir {
            self.dirs += 1;
        } else {
            self.files += 1;
            self.size = self.size.saturating_add(item.size);
        }
        if self.items.len() < max {
            self.items.push(item);
        }
    }

    /// Whether streaming listers should stop (the totals are then incomplete).
    pub const fn is_full(&self, max: usize) -> bool {
        self.files + self.dirs >= max
    }

    /// Puts the kept items in tree order, like File Explorer's folder tree: each folder right
    /// before its contents, folders before files at every level, names in natural order. Archives
    /// store entries in whatever order they were added (often a folder's files before the folder
    /// itself, or no folder records at all), so folders that only appear in paths are added too.
    #[must_use]
    pub fn into_tree_order(mut self) -> Self {
        let mut known: std::collections::HashSet<String> = self
            .items
            .iter()
            .filter(|i| i.is_dir)
            .map(|i| i.path.clone())
            .collect();
        let mut implied = Vec::new();
        for item in &self.items {
            let mut end = 0;
            while let Some(slash) = item.path[end..].find('/') {
                end += slash;
                let parent = &item.path[..end];
                if !parent.is_empty() && known.insert(parent.to_owned()) {
                    implied.push(ArchiveItem {
                        path: parent.to_owned(),
                        size: 0,
                        is_dir: true,
                    });
                }
                end += 1;
            }
        }
        self.dirs += implied.len();
        self.items.extend(implied);
        let mut keyed: Vec<(Vec<String>, ArchiveItem)> = self
            .items
            .into_iter()
            .map(|item| {
                let parts = item.path.split('/').map(str::to_lowercase).collect();
                (parts, item)
            })
            .collect();
        keyed.sort_by(|(a, x), (b, y)| tree_cmp(a, x, b, y));
        self.items = keyed.into_iter().map(|(_, item)| item).collect();
        self
    }
}

/// Tree order of two archive items, given their lowercased path components.
fn tree_cmp(a: &[String], x: &ArchiveItem, b: &[String], y: &ArchiveItem) -> std::cmp::Ordering {
    let x_raw: Vec<&str> = x.path.split('/').collect();
    let y_raw: Vec<&str> = y.path.split('/').collect();
    for (k, (pa, pb)) in a.iter().zip(b).enumerate() {
        // A component is a folder when more follow it, or when it ends a folder's own path.
        let a_dir = k + 1 < a.len() || x.is_dir;
        let b_dir = k + 1 < b.len() || y.is_dir;
        let order = b_dir
            .cmp(&a_dir)
            .then_with(|| crate::sort::natural_cmp(pa, pb))
            .then_with(|| x_raw[k].cmp(y_raw[k]));
        if order.is_ne() {
            return order;
        }
    }
    // One path contains the other: the folder comes before what's in it.
    a.len().cmp(&b.len())
}

/// Turns a name inside an archive into a safe relative path; `None` if unsafe.
pub fn safe_relative_path(raw: &[u8], decode_legacy: &dyn Fn(&[u8]) -> String) -> Option<PathBuf> {
    let name = match std::str::from_utf8(raw) {
        Ok(s) => s.to_owned(),
        Err(_) => decode_legacy(raw),
    };
    if name.contains('\0') {
        return None;
    }
    let unified = name.replace('\\', "/");
    if unified.starts_with('/') {
        return None;
    }
    let mut out = PathBuf::new();
    for part in unified.split('/') {
        match part {
            "" | "." => {}
            ".." => return None,
            // A drive letter or alternate data stream (`C:`, `a:stream`) would escape the
            // destination on Windows.
            p if p.len() >= 2 && p.as_bytes()[1] == b':' && out.as_os_str().is_empty() => {
                return None;
            }
            p => out.push(sanitize_component(p)),
        }
    }
    if out.as_os_str().is_empty() {
        return None;
    }
    // Final check: plain relative components only.
    out.components()
        .all(|c| matches!(c, Component::Normal(_)))
        .then_some(out)
}

fn sanitize_component(part: &str) -> String {
    let mut s: String = part
        .chars()
        .map(|c| {
            if matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    while s.ends_with(['.', ' ']) {
        s.pop();
    }
    if s.is_empty() {
        s.push('_');
    }
    if crate::path::validate_file_name(&s).is_err() {
        // Only reserved names (CON, NUL, COM1...) are left.
        s.insert(0, '_');
    }
    s
}

/// How much of the start of a file [`kind_by_head`] wants: the `ustar` mark of a tar is at 257.
pub const HEAD_LEN: usize = 512;

/// The format the first bytes of a file say it is, if they say one: the magic of gzip, xz, bzip2,
/// zstd, zip, 7z and RAR, or the `ustar` mark of a tar. A tar from before that mark (or a format
/// with no magic) says nothing, and the name decides ([`archive_kind`]).
pub fn kind_by_head(head: &[u8]) -> Option<ArchiveKind> {
    let starts = |magic: &[u8]| head.starts_with(magic);
    if starts(&[0x1f, 0x8b, 0x08]) {
        Some(ArchiveKind::TarGz)
    } else if starts(&[0xfd, b'7', b'z', b'X', b'Z', 0]) {
        Some(ArchiveKind::TarXz)
    } else if starts(b"BZh")
        && head
            .get(3)
            .is_some_and(|level| (b'1'..=b'9').contains(level))
    {
        Some(ArchiveKind::TarBz2)
    } else if starts(&[0x28, 0xb5, 0x2f, 0xfd]) {
        Some(ArchiveKind::TarZst)
    } else if starts(b"PK\x03\x04") || starts(b"PK\x05\x06") || starts(b"PK\x07\x08") {
        Some(ArchiveKind::Zip)
    } else if starts(&[b'7', b'z', 0xbc, 0xaf, 0x27, 0x1c]) {
        Some(ArchiveKind::SevenZip)
    } else if starts(b"Rar!\x1a\x07") {
        Some(ArchiveKind::Rar)
    } else if head.get(257..262) == Some(b"ustar".as_slice()) {
        Some(ArchiveKind::Tar)
    } else {
        None
    }
}
