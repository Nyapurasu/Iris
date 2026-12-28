//! Archives: zip, tar and tar.gz in Rust; 7z in Rust (`sevenz`); RAR and tar.xz/.bz2/.zst through
//! Windows' own libarchive (`system`). Background threads only (heavy file I/O).
//!
//! No RAR decoder is linked: the UnRAR license isn't AGPL-compatible, and libarchive's own RAR
//! reader is only used as the copy Windows ships (archiveint.dll, or tar.exe on older systems).
//! Every format's entries go through the same `safe_relative_path` and `write_new_file` below, so
//! the rules are the same for all of them.
//!
//! Safety rules:
//! - Every entry path is rechecked: absolute paths, `..` and drive letters are rejected (zip slip).
//!   Characters Windows forbids become `_`; reserved names (CON, NUL...) get a `_` prefix.
//! - **Existing files are never overwritten**: name clashes are skipped and counted.
//! - Symlinks, hard links and device files are skipped.
//! - Cancellable at any time; already extracted files are kept (as in Explorer) and the caller
//!   reports them.
//!
//! File names: valid UTF-8 is used as is, otherwise the caller's legacy decoder is used (the system
//! ANSI code page on Windows), so names in old non-UTF-8 zips stay readable.

use iris_core::archive::{
    ArchiveError, ArchiveItem, ArchiveKind, ArchiveListing, CompressOptions, CompressSummary,
    ExtractOptions, ExtractProgress, ExtractSummary, SystemReaderError, archive_kind, rar_part,
    safe_relative_path,
};
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(windows)]
mod bsdtar;
#[cfg(windows)]
mod libarchive;
mod sevenz;
mod system;
mod volumes;
mod zip_parallel;
mod zip_password;
mod zstd;

const MAX_VOLUMES: u32 = 9999;

/// Every volume of the RAR set starting at `first` (`x.part1.rar`, `x.part2.rar`... or the older
/// `x.rar`, `x.r00`, `x.r01`...), in order and stopping at the first missing one. Just `first` for a
/// single-volume archive.
fn rar_volumes(first: &Path) -> Vec<PathBuf> {
    let mut out = vec![first.to_path_buf()];
    let Some(name) = first.file_name().and_then(|n| n.to_str()) else {
        return out;
    };
    let Some(stem) = name.len().checked_sub(4).and_then(|cut| name.get(..cut)) else {
        return out;
    };
    let ext = &name[stem.len()..];
    let next_names: Box<dyn Iterator<Item = String>> = match rar_part(stem) {
        Some(part) => {
            let base = &stem[..stem.len() - part.suffix_len];
            // Keep the original spelling of ".part" (5 ASCII bytes).
            let word = &stem[base.len()..base.len() + 5];
            Box::new(
                (part.number + 1..=MAX_VOLUMES)
                    .map(move |n| format!("{base}{word}{n:0width$}{ext}", width = part.width)),
            )
        }
        None => Box::new((0..100).map(move |n| format!("{stem}.r{n:02}"))),
    };
    for next in next_names {
        let path = first.with_file_name(next);
        if !path.is_file() {
            break;
        }
        out.push(path);
    }
    out
}

/// Extracts into `dest`, creating it if needed.
pub fn extract(
    archive: &Path,
    dest: &Path,
    kind: ArchiveKind,
    opts: &ExtractOptions<'_>,
) -> Result<ExtractSummary, ArchiveError> {
    iris_core::fs::debug_assert_not_ui_thread("extract", archive);
    fs::create_dir_all(dest).map_err(|source| ArchiveError::Create {
        path: dest.to_path_buf(),
        source,
    })?;
    let mut file = File::open(archive).map_err(|source| ArchiveError::Open {
        path: archive.to_path_buf(),
        source,
    })?;
    let kind = kind_of_file(&mut file, archive, kind)?;
    match kind {
        ArchiveKind::Zip => {
            if let Some(parts) = open_volumes(archive, volumes::Volumes::zip(archive, &mut file))? {
                extract_zip(parts, None, dest, opts)
            } else {
                extract_zip(file, Some(archive), dest, opts)
            }
        }
        ArchiveKind::SplitZip | ArchiveKind::SplitSevenZip => {
            let parts = open_volumes(archive, volumes::Volumes::numbered(archive))?;
            if kind == ArchiveKind::SplitZip {
                extract_zip(parts, None, dest, opts)
            } else {
                sevenz::extract(parts, dest, opts)
            }
        }
        ArchiveKind::Tar => {
            let total = file.metadata().map_or(0, |m| m.len());
            extract_tar(CountingReader::new(file), total, dest, opts)
        }
        ArchiveKind::TarGz => {
            let total = file.metadata().map_or(0, |m| m.len());
            let counting = CountingReader::new(file);
            let read = counting.read_counter();
            let gz = flate2::read::GzDecoder::new(counting);
            extract_tar_with_counter(gz, &|| read.load(Ordering::Relaxed), total, dest, opts)
        }
        ArchiveKind::SevenZip => sevenz::extract(file, dest, opts),
        ArchiveKind::TarXz | ArchiveKind::TarBz2 | ArchiveKind::TarZst | ArchiveKind::Rar => {
            // Opened above only to report a missing or locked file the same way for every kind.
            drop(file);
            system::extract(kind, archive, dest, opts)
        }
    }
}

fn open_volumes<T>(path: &Path, result: io::Result<T>) -> Result<T, ArchiveError> {
    result.map_err(|source| ArchiveError::Open {
        path: path.to_path_buf(),
        source,
    })
}

// ───────────────────────── Compress ─────────────────────────

/// One item to put in the archive.
enum Entry {
    Dir {
        name: String,
        modified: Option<std::time::SystemTime>,
    },
    File {
        path: PathBuf,
        name: String,
        size: u64,
        modified: Option<std::time::SystemTime>,
    },
}

/// Compresses `sources` (files and folders in one folder) into `dest` (.zip).
///
/// - Writes to `dest.partial` and renames on success; deleted on cancel or failure, so no
///   broken archive is left behind.
/// - Fails if `dest` exists (no overwrite); the caller picks a unique name first.
/// - Links and junctions are skipped and counted, never followed (no whole drives or cycles).
pub fn compress(
    sources: &[PathBuf],
    dest: &Path,
    opts: &CompressOptions<'_>,
) -> Result<CompressSummary, ArchiveError> {
    iris_core::fs::debug_assert_not_ui_thread("compress", dest);
    let mut summary = CompressSummary::default();
    let mut entries = Vec::new();
    for source in sources {
        let Some(name) = source.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            continue;
        };
        collect(source, &name, &mut entries, &mut summary, opts.cancel);
    }
    if opts.cancel.load(Ordering::Relaxed) {
        summary.cancelled = true;
        return Ok(summary);
    }
    let total: u64 = entries
        .iter()
        .map(|e| match e {
            Entry::File { size, .. } => *size,
            Entry::Dir { .. } => 0,
        })
        .sum();
    if dest.exists() {
        return Err(ArchiveError::Exists {
            path: dest.to_path_buf(),
        });
    }
    let dir = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    // Same-volume staging. A failed task owns only its own temporary file.
    let staged = tempfile::Builder::new()
        .prefix(".iris-")
        .suffix(".zip.partial")
        .tempfile_in(dir)
        .map_err(|source| ArchiveError::Create {
            path: dest.to_owned(),
            source,
        })?;
    let (file, partial) = staged.into_parts();
    let result = write_zip(
        zip::ZipWriter::new(BufWriter::new(file)),
        &entries,
        total,
        &mut summary,
        opts,
    );
    result?;
    if !summary.cancelled {
        partial.persist_noclobber(dest).map_err(|e| {
            if e.error.kind() == std::io::ErrorKind::AlreadyExists {
                ArchiveError::Exists {
                    path: dest.to_owned(),
                }
            } else {
                ArchiveError::Create {
                    path: dest.to_owned(),
                    source: e.error,
                }
            }
        })?;
    }
    Ok(summary)
}

/// Updates ZIP or 7z in a private same-directory file, reusing the original compressed data. No member is silently replaced.
#[expect(
    clippy::too_many_lines,
    reason = "validates collisions and writes a single staged archive transaction"
)]
pub fn add_files(
    sources: &[PathBuf],
    dest: &Path,
    folder: &str,
    decode: &(dyn Fn(&[u8]) -> String + Sync),
    opts: &CompressOptions<'_>,
) -> Result<CompressSummary, ArchiveError> {
    use std::collections::HashSet;
    let failure = |source| ArchiveError::Write {
        path: dest.to_owned(),
        source,
    };
    let invalid = |s| failure(io::Error::new(io::ErrorKind::InvalidInput, s));
    let dest = dest.canonicalize().map_err(failure)?;
    let dir = dest
        .parent()
        .ok_or_else(|| invalid("Missing archive directory"))?;
    if !folder.is_empty() && safe_relative_path(folder.as_bytes(), decode).is_none() {
        return Err(invalid("Invalid archive directory"));
    }
    let mut original = File::open(&dest).map_err(failure)?;
    original.try_lock().map_err(|e| failure(e.into()))?;
    let mut entries = Vec::new();
    let mut summary = CompressSummary::default();
    for source in sources {
        let actual = source.canonicalize().map_err(failure)?;
        if dest.starts_with(&actual) {
            return Err(invalid("Cannot add an archive to itself"));
        }
        let name = source
            .file_name()
            .and_then(|v| v.to_str())
            .ok_or_else(|| invalid("Invalid source name"))?;
        let name = if folder.is_empty() {
            name.to_owned()
        } else {
            format!("{folder}/{name}")
        };
        collect(source, &name, &mut entries, &mut summary, opts.cancel);
    }
    if summary.skipped != 0 {
        return Err(invalid("Some source items could not be read"));
    }
    let mut temp = tempfile::NamedTempFile::new_in(dir).map_err(failure)?;
    let seven = archive_kind(&dest.file_name().unwrap_or_default().to_string_lossy())
        == Some(ArchiveKind::SevenZip);
    let mut occupied = HashSet::new();
    let mut files = HashSet::new();
    let mut remember = |name: String, dir: bool| {
        let name = name
            .split('/')
            .filter(|s| !s.is_empty() && *s != ".")
            .collect::<Vec<_>>()
            .join("/")
            .to_lowercase();
        occupied.extend(
            name.match_indices('/')
                .map(|(end, _)| name[..end].to_owned()),
        );
        if !dir {
            files.insert(name.clone());
        }
        occupied.insert(name);
    };
    let seven_header = if seven {
        let header = sevenz_rust2::Archive::read(&mut original, &sevenz_rust2::Password::empty())
            .map_err(|source: sevenz_rust2::Error| ArchiveError::NotSevenZip {
            source: Box::new(source),
        })?;
        for (ix, e) in header.files.iter().enumerate() {
            if header.is_file_encrypted(ix) {
                return Err(invalid(
                    "Adding unencrypted files to an encrypted archive is disabled",
                ));
            }
            remember(e.name.replace('\\', "/"), e.is_directory);
        }
        Some(header)
    } else {
        let mut buffer = vec![0; 256 * 1024];
        while !opts.cancel.load(Ordering::Relaxed) {
            let n = original.read(&mut buffer).map_err(failure)?;
            if n == 0 {
                break;
            }
            temp.write_all(&buffer[..n]).map_err(failure)?;
        }
        if opts.cancel.load(Ordering::Relaxed) {
            summary.cancelled = true;
            return Ok(summary);
        }
        let zip =
            zip::ZipArchive::new(temp.as_file_mut()).map_err(|source: zip::result::ZipError| {
                ArchiveError::NotZip {
                    source: Box::new(source),
                }
            })?;
        for i in 0..zip.len() {
            let member = zip
                .by_index_data(i)
                .map_err(|source: zip::result::ZipError| ArchiveError::Zip {
                    source: Box::new(source),
                })?;
            if member.encrypted() {
                return Err(invalid(
                    "Adding unencrypted files to an encrypted archive is disabled",
                ));
            }
            remember(
                zip_name(member.name_raw(), &member, decode),
                member.is_dir(),
            );
        }
        None
    };
    let mut total = 0;
    for entry in &entries {
        let name = match entry {
            Entry::File { name, size, .. } => {
                total += size;
                name
            }
            Entry::Dir { name, .. } => name,
        };
        let key = name.trim_end_matches('/').to_lowercase();
        if !occupied.insert(key.clone())
            || key
                .match_indices('/')
                .any(|(end, _)| files.contains(&key[..end]))
        {
            return Err(ArchiveError::Exists {
                path: PathBuf::from(name),
            });
        }
        if matches!(entry, Entry::File { .. }) {
            files.insert(key);
        }
    }
    if let Some(header) = seven_header {
        let seven_error = |source: sevenz_rust2::Error| ArchiveError::CorruptSevenZip {
            source: Box::new(source),
        };
        let mut writer =
            sevenz_rust2::ArchiveWriter::new(temp.as_file_mut()).map_err(seven_error)?;
        for i in 0..header.blocks.len() {
            if opts.cancel.load(Ordering::Relaxed) {
                summary.cancelled = true;
                return Ok(summary);
            }
            writer
                .push_raw_block(&header, i, &mut original, |e| e.name.clone())
                .map_err(seven_error)?;
        }
        for empty in header.files.into_iter().filter(|e| !e.has_stream) {
            writer
                .push_archive_entry(empty, None::<File>)
                .map_err(seven_error)?;
        }
        for entry in entries {
            if opts.cancel.load(Ordering::Relaxed) {
                summary.cancelled = true;
                return Ok(summary);
            }
            match entry {
                Entry::Dir { name, .. } => {
                    writer
                        .push_archive_entry(
                            sevenz_rust2::ArchiveEntry {
                                name: name.trim_end_matches('/').to_owned(),
                                is_directory: true,
                                ..Default::default()
                            },
                            None::<File>,
                        )
                        .map_err(seven_error)?;
                    summary.dirs += 1;
                }
                Entry::File { path, name, .. } => {
                    let file = File::open(&path).map_err(failure)?;
                    writer
                        .push_archive_entry(
                            sevenz_rust2::ArchiveEntry::from_path(&path, name),
                            Some(file),
                        )
                        .map_err(seven_error)?;
                    summary.files += 1;
                }
            }
        }
        writer.finish().map_err(failure)?;
    } else {
        let writer = zip::ZipWriter::new_append(temp.as_file_mut()).map_err(
            |source: zip::result::ZipError| ArchiveError::Zip {
                source: Box::new(source),
            },
        )?;
        write_zip(writer, &entries, total, &mut summary, opts)?;
    }
    if opts.cancel.load(Ordering::Relaxed) {
        summary.cancelled = true;
    }
    if summary.cancelled {
        return Ok(summary);
    }
    if summary.skipped != 0 {
        return Err(invalid("Some source items could not be read"));
    }
    commit_update(temp, &dest)?;
    Ok(summary)
}

fn commit_update(temp: tempfile::NamedTempFile, dest: &Path) -> Result<(), ArchiveError> {
    let failure = |source| ArchiveError::Write {
        path: dest.to_owned(),
        source,
    };
    temp.as_file().sync_all().map_err(failure)?;
    #[cfg(windows)]
    {
        use windows::{
            Win32::Storage::FileSystem::{REPLACE_FILE_FLAGS, ReplaceFileW},
            core::HSTRING,
        };
        let original_name = HSTRING::from(dest.as_os_str());
        let replacement = temp.into_temp_path();
        let updated_name = HSTRING::from(replacement.as_os_str());
        // SAFETY: The two strings own nul-terminated paths. All optional pointers are absent.
        unsafe {
            ReplaceFileW(
                &original_name,
                &updated_name,
                None,
                REPLACE_FILE_FLAGS(0),
                None,
                None,
            )
        }
        .map_err(|e| failure(e.into()))?;
    }
    #[cfg(not(windows))]
    temp.persist(dest).map_err(|e| failure(e.error))?;
    Ok(())
}

mod organize;
pub use organize::{delete_members, move_members, replace_member};

/// Lists items under `path` to compress (names `/`-separated, relative to the source's folder).
fn collect(
    path: &Path,
    name: &str,
    out: &mut Vec<Entry>,
    summary: &mut CompressSummary,
    cancel: &AtomicBool,
) {
    if cancel.load(Ordering::Relaxed) {
        return;
    }
    // symlink_metadata: don't follow links (junctions and symlinks both count as links).
    let Ok(meta) = fs::symlink_metadata(path) else {
        summary.skipped += 1;
        return;
    };
    if meta.file_type().is_symlink() || is_reparse_point(&meta) {
        summary.skipped += 1;
        return;
    }
    if meta.is_dir() {
        out.push(Entry::Dir {
            name: format!("{name}/"),
            modified: meta.modified().ok(),
        });
        let Ok(read) = fs::read_dir(path) else {
            summary.skipped += 1;
            return;
        };
        let mut children: Vec<_> = read.filter_map(Result::ok).collect();
        children.sort_by_key(fs::DirEntry::file_name);
        for child in children {
            let child_name = format!("{name}/{}", child.file_name().to_string_lossy());
            collect(&child.path(), &child_name, out, summary, cancel);
        }
    } else {
        out.push(Entry::File {
            path: path.to_path_buf(),
            name: name.to_owned(),
            size: meta.len(),
            modified: meta.modified().ok(),
        });
    }
}

#[cfg(windows)]
fn is_reparse_point(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn is_reparse_point(_: &fs::Metadata) -> bool {
    false
}

/// Stores the local modified time (zip format); falls back to the default if conversion fails.
fn with_time(
    options: zip::write::SimpleFileOptions,
    modified: Option<std::time::SystemTime>,
    opts: &CompressOptions<'_>,
) -> zip::write::SimpleFileOptions {
    if let Some([y, mo, d, h, mi, se]) = modified.and_then(|m| (opts.local_time)(m))
        && let (Ok(mo), Ok(d), Ok(h), Ok(mi), Ok(se)) = (
            u8::try_from(mo),
            u8::try_from(d),
            u8::try_from(h),
            u8::try_from(mi),
            u8::try_from(se),
        )
        && let Ok(time) = zip::DateTime::from_date_and_time(y, mo, d, h, mi, se)
    {
        options.last_modified_time(time)
    } else {
        options
    }
}

/// Extensions of formats that are already compressed (images, video, audio, archives, Office and
/// similar zip containers). Deflating them costs time and saves next to nothing, so they are
/// stored. Lowercase, without the dot. PDF is left out on purpose: some are mostly text.
const PRECOMPRESSED: &[&str] = &[
    "jpg", "jpeg", "png", "gif", "webp", "heic", "heif", "avif", "mp4", "m4v", "mkv", "mov", "avi",
    "webm", "wmv", "mp3", "aac", "m4a", "ogg", "opus", "flac", "wma", "zip", "7z", "rar", "gz",
    "tgz", "bz2", "xz", "zst", "lz4", "docx", "xlsx", "pptx", "odt", "ods", "odp", "epub", "jar",
    "apk", "msix", "whl", "nupkg",
];

/// Bytes of a file tried with deflate to see if it is worth compressing.
const SAMPLE_LEN: usize = 64 * 1024;

/// The deflated sample must be at least this much smaller (here 5%) for a file to be deflated.
const MIN_SAVING_PERCENT: usize = 5;

/// The entry's name ends in an extension of an already compressed format.
fn is_precompressed(name: &str) -> bool {
    let Some((_, ext)) = name.rsplit_once('.') else {
        return false;
    };
    PRECOMPRESSED.iter().any(|e| ext.eq_ignore_ascii_case(e))
}

/// Whether deflate saves enough on `sample` (the start of a file) to be worth it.
fn compresses_well(sample: &[u8]) -> bool {
    use flate2::Compression;
    use flate2::write::DeflateEncoder;
    let mut enc = DeflateEncoder::new(Vec::with_capacity(sample.len() / 2), Compression::fast());
    if enc.write_all(sample).is_err() {
        return true;
    }
    let Ok(out) = enc.finish() else {
        return true;
    };
    out.len() * 100 <= sample.len() * (100 - MIN_SAVING_PERCENT)
}

/// Reads the first [`SAMPLE_LEN`] bytes of `src` into `buf` and judges them with
/// [`compresses_well`], then rewinds. Anything that goes wrong answers `true`, which is what
/// happened to every file before.
fn samples_well(src: &mut File, buf: &mut [u8]) -> bool {
    use std::io::{Seek, SeekFrom};
    let len = SAMPLE_LEN.min(buf.len());
    let mut got = 0;
    while got < len {
        match src.read(&mut buf[got..len]) {
            Ok(0) | Err(_) => break,
            Ok(n) => got += n,
        }
    }
    if src.seek(SeekFrom::Start(0)).is_err() {
        return true;
    }
    got == 0 || compresses_well(&buf[..got])
}

fn write_zip<W: Write + io::Seek>(
    mut zip: zip::ZipWriter<W>,
    entries: &[Entry],
    total: u64,
    summary: &mut CompressSummary,
    opts: &CompressOptions<'_>,
) -> Result<(), ArchiveError> {
    use zip::write::SimpleFileOptions;
    let zip_err = |source: zip::result::ZipError| ArchiveError::Zip {
        source: Box::new(source),
    };
    let write_err = |source| ArchiveError::WriteZip { source };
    let base = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let mut done = 0u64;
    let mut buf = vec![0u8; 256 * 1024];
    for entry in entries {
        if opts.cancel.load(Ordering::Relaxed) {
            summary.cancelled = true;
            return Ok(());
        }
        match entry {
            Entry::Dir { name, modified } => {
                zip.add_directory(name.as_str(), with_time(base, *modified, opts))
                    .map_err(zip_err)?;
                summary.dirs += 1;
            }
            Entry::File {
                path,
                name,
                size,
                modified,
            } => {
                let Ok(mut src) = File::open(path) else {
                    summary.skipped += 1;
                    continue;
                };
                let method = if is_precompressed(name)
                    || (*size >= SAMPLE_LEN as u64 && !samples_well(&mut src, &mut buf))
                {
                    zip::CompressionMethod::Stored
                } else {
                    zip::CompressionMethod::Deflated
                };
                let options = with_time(
                    base.compression_method(method)
                        .large_file(*size >= u64::from(u32::MAX)),
                    *modified,
                    opts,
                );
                zip.start_file(name.as_str(), options).map_err(zip_err)?;
                loop {
                    if opts.cancel.load(Ordering::Relaxed) {
                        summary.cancelled = true;
                        return Ok(());
                    }
                    let n = src
                        .read(&mut buf)
                        .map_err(|source| ArchiveError::ReadSource {
                            path: path.clone(),
                            source,
                        })?;
                    if n == 0 {
                        break;
                    }
                    zip.write_all(&buf[..n]).map_err(write_err)?;
                    done += n as u64;
                    (opts.progress)(ExtractProgress {
                        done,
                        total,
                        files: summary.files,
                    });
                }
                summary.files += 1;
            }
        }
    }
    let mut out = zip.finish().map_err(zip_err)?;
    out.flush().map_err(write_err)?;
    Ok(())
}

// Bit 11 also gets set by the ZIP reader when it accepts a validated Unicode Path extra field.
fn zip_name(
    raw: &[u8],
    meta: &impl zip::read::HasZipMetadata,
    decode: &dyn Fn(&[u8]) -> String,
) -> String {
    let name = if raw.is_ascii() || meta.get_metadata().flags.as_u16() & (1 << 11) != 0 {
        String::from_utf8_lossy(raw).into_owned()
    } else {
        decode(raw)
    };
    name.replace('\\', "/").trim_end_matches('/').to_owned()
}

/// A raw entry name for display: UTF-8 or the legacy code page, `/`-separated, no trailing `/`.
fn display_name(raw: &[u8], decode_legacy: &dyn Fn(&[u8]) -> String) -> String {
    let name = match std::str::from_utf8(raw) {
        Ok(s) => s.to_owned(),
        Err(_) => decode_legacy(raw),
    };
    name.replace('\\', "/").trim_end_matches('/').to_owned()
}

fn matches_member(raw: &[u8], opts: &ExtractOptions<'_>) -> bool {
    if opts.member.is_none() && opts.selection.is_none() {
        return true;
    }
    let name = display_name(raw, opts.decode_legacy);
    if let Some(roots) = opts.selection {
        let normalized = name
            .split('/')
            .filter(|p| !p.is_empty() && *p != ".")
            .collect::<Vec<_>>()
            .join("/");
        return roots.contains(&normalized)
            || normalized
                .match_indices('/')
                .any(|(end, _)| roots.contains(&normalized[..end]));
    }
    opts.member == Some(name.as_str())
}

/// Lists an archive file of any kind without extracting it; see [`list`].
pub fn list_path(
    kind: ArchiveKind,
    path: &Path,
    max: usize,
    decode_legacy: &dyn Fn(&[u8]) -> String,
) -> Result<ArchiveListing, ArchiveError> {
    list_path_with_password(kind, path, max, decode_legacy, None)
}

/// Lists the archive with a password when its metadata is encrypted.
pub fn list_path_with_password(
    kind: ArchiveKind,
    path: &Path,
    max: usize,
    decode_legacy: &dyn Fn(&[u8]) -> String,
    password: Option<&str>,
) -> Result<ArchiveListing, ArchiveError> {
    iris_core::fs::debug_assert_not_ui_thread("list_path", path);
    if matches!(kind, ArchiveKind::SplitZip | ArchiveKind::SplitSevenZip) {
        let parts = BufReader::new(open_volumes(path, volumes::Volumes::numbered(path))?);
        let mut listing = if kind == ArchiveKind::SplitZip {
            list(ArchiveKind::Zip, parts, max, decode_legacy)?
        } else {
            sevenz::list(parts, max, decode_legacy, password)?
        };
        listing.split = true;
        return Ok(listing);
    }
    let mut file = File::open(path).map_err(|source| ArchiveError::Open {
        path: path.to_path_buf(),
        source,
    })?;
    let kind = kind_of_file(&mut file, path, kind)?;
    if kind.needs_path() {
        drop(file);
        return system::list(kind, path, max, decode_legacy);
    }
    if kind == ArchiveKind::SevenZip {
        return sevenz::list(BufReader::new(file), max, decode_legacy, password);
    }
    if kind == ArchiveKind::Zip
        && let Some(parts) = open_volumes(path, volumes::Volumes::zip(path, &mut file))?
    {
        let mut listing = list(kind, BufReader::new(parts), max, decode_legacy)?;
        listing.split = true;
        return Ok(listing);
    }
    list(kind, BufReader::new(file), max, decode_legacy)
}

/// Lists archive contents without extracting. zip and 7z read only their directory; tar
/// stops at item `max`. Kinds that [need a path](ArchiveKind::needs_path) fail with
/// [`ArchiveError::NeedsFile`]; use [`list_path`] for those.
pub fn list(
    kind: ArchiveKind,
    reader: impl Read + io::Seek + 'static,
    max: usize,
    decode_legacy: &dyn Fn(&[u8]) -> String,
) -> Result<ArchiveListing, ArchiveError> {
    let mut listing = ArchiveListing::default();
    let push = |listing: &mut ArchiveListing, item: ArchiveItem| listing.push(item, max);
    match kind {
        ArchiveKind::Zip => {
            let zip = zip::ZipArchive::new(reader).map_err(|source: zip::result::ZipError| {
                ArchiveError::NotZip {
                    source: Box::new(source),
                }
            })?;
            for i in 0..zip.len() {
                let entry = zip
                    .by_index_data(i)
                    .map_err(|source: zip::result::ZipError| ArchiveError::CorruptZip {
                        source: Box::new(source),
                    })?;
                listing.encrypted |= entry.encrypted();
                let item = ArchiveItem {
                    path: zip_name(entry.name_raw(), &entry, decode_legacy),
                    size: entry.size(),
                    is_dir: entry.is_dir(),
                };
                push(&mut listing, item);
            }
            listing.complete = true;
        }
        ArchiveKind::Tar => return list_tar(reader, max, decode_legacy),
        ArchiveKind::TarGz => {
            return list_tar(flate2::read::GzDecoder::new(reader), max, decode_legacy);
        }
        ArchiveKind::SevenZip => return sevenz::list(reader, max, decode_legacy, None),
        ArchiveKind::TarXz
        | ArchiveKind::TarBz2
        | ArchiveKind::TarZst
        | ArchiveKind::Rar
        | ArchiveKind::SplitZip
        | ArchiveKind::SplitSevenZip => {
            return Err(ArchiveError::NeedsFile {
                format: kind.label(),
            });
        }
    }
    Ok(listing)
}

/// Lists a tar stream, stopping at item `max`.
fn list_tar(
    reader: impl Read,
    max: usize,
    decode_legacy: &dyn Fn(&[u8]) -> String,
) -> Result<ArchiveListing, ArchiveError> {
    let mut archive = tar::Archive::new(reader);
    let entries = archive
        .entries()
        .map_err(|source| ArchiveError::NotTar { source })?;
    let mut listing = ArchiveListing {
        complete: true,
        ..ArchiveListing::default()
    };
    for entry in entries {
        let entry = entry.map_err(|source| ArchiveError::CorruptTar { source })?;
        // Hide links and special files that cannot be extracted, just as
        // the system reader does. They do not consume the preview budget.
        let is_dir = match entry.header().entry_type() {
            tar::EntryType::Directory => true,
            tar::EntryType::Regular | tar::EntryType::Continuous => false,
            _ => continue,
        };
        if listing.is_full(max) {
            listing.complete = false;
            break;
        }
        let item = ArchiveItem {
            path: display_name(&entry.path_bytes(), decode_legacy),
            size: entry.header().size().unwrap_or(0),
            is_dir,
        };
        listing.push(item, max);
    }
    Ok(listing)
}

fn cancelled(opts: &ExtractOptions<'_>) -> bool {
    opts.cancel.load(Ordering::Relaxed)
}

/// What became of one file of an archive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Written {
    Done(Option<[u8; 32]>),
    /// Something by that name was there already; it is left alone.
    Exists,
    /// The job was cancelled partway; the part written is gone again.
    Cancelled,
}

impl Written {
    /// Counts it in `summary` (a cancelled file counts as neither).
    pub(super) const fn count(self, summary: &mut ExtractSummary) {
        match self {
            Self::Done(digest) => {
                summary.files += 1;
                summary.member_digest = digest;
            }
            Self::Exists => summary.skipped_existing += 1,
            Self::Cancelled => {}
        }
    }
}

/// Checks existing entries below the chosen destination without following links.
fn clear_archive_path(dest: &Path, relative: &Path) -> bool {
    let mut at = dest.to_path_buf();
    for part in relative {
        at.push(part);
        match fs::symlink_metadata(&at) {
            Ok(meta) if meta.file_type().is_symlink() || is_reparse_point(&meta) => return false,
            Ok(_) => {}
            Err(error) => return error.kind() == io::ErrorKind::NotFound,
        }
    }
    true
}

#[cfg(windows)]
fn free_space(dir: &Path) -> Option<u64> {
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    use windows::core::PCWSTR;

    let dir = iris_core::wide(dir.as_os_str());
    let mut free = 0;
    // SAFETY: dir is NUL-terminated and the output pointer is valid.
    unsafe { GetDiskFreeSpaceExW(PCWSTR(dir.as_ptr()), Some(&raw mut free), None, None) }.ok()?;
    Some(free)
}

#[cfg(not(windows))]
fn free_space(_dir: &Path) -> Option<u64> {
    None
}

#[cfg(test)]
type FreeSpaceProbe = fn(&Path) -> Option<u64>;

#[cfg(test)]
thread_local! {
    static TEST_FREE_SPACE: std::cell::Cell<Option<FreeSpaceProbe>> = const {
        std::cell::Cell::new(None)
    };
}

/// Room an extraction leaves on its drive: it stops rather than fill the drive, which would leave
/// Windows and every other program without room.
const SPACE_RESERVE: u64 = 256 * 1024 * 1024;
/// How often the room left is asked about while writing: each thread after this many bytes,
/// whichever entries they went to. Asking for every one of many small files would slow them down.
const SPACE_CHECK_EVERY: u64 = 64 * 1024 * 1024;

thread_local! {
    /// Bytes this thread wrote since it last asked about the room left.
    static SINCE_SPACE_CHECK: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Whether the drive holding `dir` has room for `more` bytes and [`SPACE_RESERVE`] besides;
/// `true` when that isn't known.
fn has_room(dir: &Path, more: u64) -> bool {
    #[cfg(test)]
    let available = TEST_FREE_SPACE
        .get()
        .map_or_else(|| free_space(dir), |test| test(dir));
    #[cfg(not(test))]
    let available = free_space(dir);
    available.is_none_or(|free| free >= more.saturating_add(SPACE_RESERVE))
}

/// The system's "disk full" error, in the system's words.
fn disk_full() -> io::Error {
    /// `ERROR_DISK_FULL` on Windows, `ENOSPC` elsewhere.
    const DISK_FULL: i32 = if cfg!(windows) { 112 } else { 28 };
    io::Error::from_raw_os_error(DISK_FULL)
}

/// Writes a file, skipping it if the destination exists. `expected`: the entry's size, when the
/// archive states it reliably; fewer bytes means it broke off, more that it isn't what it says.
/// Stops when the drive would be left without room ([`has_room`]).
fn write_new_file(
    path: &Path,
    mut reader: impl Read,
    expected: Option<u64>,
    on_bytes: &mut dyn FnMut(u64),
    opts: &ExtractOptions<'_>,
) -> Result<Written, ArchiveError> {
    if opts.test_only {
        return copy_entry(io::sink(), path, &mut reader, expected, on_bytes, opts);
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|source| ArchiveError::Create {
            path: parent.to_path_buf(),
            source,
        })?;
        // A big entry is asked about before it starts; smaller ones as they are written.
        if expected.is_some_and(|size| size >= SPACE_CHECK_EVERY)
            && !has_room(parent, expected.unwrap_or(0))
        {
            return Err(ArchiveError::Write {
                path: path.to_path_buf(),
                source: disk_full(),
            });
        }
    }
    // create_new: atomic create-if-absent, never overwrites the user's file.
    let file = match File::options().write(true).create_new(true).open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Ok(Written::Exists),
        Err(source) => {
            return Err(ArchiveError::Write {
                path: path.to_path_buf(),
                source,
            });
        }
    };
    match copy_entry(file, path, &mut reader, expected, on_bytes, opts) {
        Ok(done @ Written::Done(_)) => Ok(done),
        // Cancelled partway, or the archive broke off (an old tar.exe stops at a RAR entry it
        // can't decode): the half-written file would look like the real one, so it goes (#229).
        // `create_new` above made it, so it was never the user's.
        Ok(Written::Cancelled | Written::Exists) => {
            let _ = fs::remove_file(path);
            Ok(Written::Cancelled)
        }
        Err(e) => {
            let _ = fs::remove_file(path);
            Err(e)
        }
    }
}

/// Copies one entry into the new `file`. `Ok(false)`: cancelled before the end.
fn copy_entry(
    file: impl Write,
    path: &Path,
    reader: &mut impl Read,
    expected: Option<u64>,
    on_bytes: &mut dyn FnMut(u64),
    opts: &ExtractOptions<'_>,
) -> Result<Written, ArchiveError> {
    use sha2::Digest as _;
    let mut digest = (opts.member.is_some() && !opts.test_only).then(sha2::Sha256::new);
    let mut out = BufWriter::new(file);
    let mut buf = vec![0u8; 256 * 1024];
    let mut written = 0u64;
    let dir = path.parent().unwrap_or(path);
    loop {
        if cancelled(opts) {
            return Ok(Written::Cancelled);
        }
        let n = reader.read(&mut buf).map_err(|source| ArchiveError::Read {
            path: path.to_path_buf(),
            source,
        })?;
        if n == 0 {
            break;
        }
        if expected.is_some_and(|size| written + n as u64 > size) {
            return Err(ArchiveError::Read {
                path: path.to_path_buf(),
                source: io::Error::new(
                    io::ErrorKind::InvalidData,
                    "the item is bigger than the archive says",
                ),
            });
        }
        let since = SINCE_SPACE_CHECK.get() + n as u64;
        if since >= SPACE_CHECK_EVERY {
            SINCE_SPACE_CHECK.set(0);
            if !has_room(dir, 0) {
                return Err(ArchiveError::Write {
                    path: path.to_path_buf(),
                    source: disk_full(),
                });
            }
        } else {
            SINCE_SPACE_CHECK.set(since);
        }
        out.write_all(&buf[..n])
            .map_err(|source| ArchiveError::Write {
                path: path.to_path_buf(),
                source,
            })?;
        if let Some(hash) = &mut digest {
            hash.update(&buf[..n]);
        }
        written += n as u64;
        on_bytes(n as u64);
    }
    // A tar stream that ends early just reads as the end of the entry.
    if expected.is_some_and(|size| written < size) {
        return Err(ArchiveError::Read {
            path: path.to_path_buf(),
            source: io::ErrorKind::UnexpectedEof.into(),
        });
    }
    out.flush().map_err(|source| ArchiveError::Write {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(Written::Done(digest.map(|hash| hash.finalize().into())))
}

/// What the first pass learns about a zip entry, from the central directory alone.
#[derive(Default)]
struct ZipEntryInfo {
    excluded: bool,
    /// Needs the password (folders never do).
    encrypted: bool,
    password_bytes: Option<std::sync::Arc<[u8]>>,
    /// Its compression method's id, to name one Iris can't read.
    method: u16,
    /// Where it goes under the destination; `None` for a name that isn't safe.
    rel: Option<PathBuf>,
    /// A folder entry.
    dir: bool,
}

/// What became of one zip entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ZipOutcome {
    Excluded,
    /// Unsafe name or a link: skipped.
    Unsafe,
    /// A folder, made (or already there).
    Dir,
    File(Written),
}

impl ZipOutcome {
    const fn count(self, summary: &mut ExtractSummary) {
        match self {
            Self::Excluded => {}
            Self::Unsafe => summary.skipped_unsafe += 1,
            Self::Dir => summary.dirs += 1,
            Self::File(written) => written.count(summary),
        }
    }
}

fn extract_zip(
    file: impl Read + io::Seek,
    archive: Option<&Path>,
    dest: &Path,
    opts: &ExtractOptions<'_>,
) -> Result<ExtractSummary, ArchiveError> {
    let mut zip =
        zip::ZipArchive::new(BufReader::new(file)).map_err(|source: zip::result::ZipError| {
            ArchiveError::NotZip {
                source: Box::new(source),
            }
        })?;
    let mut progress = ExtractProgress::default();
    let mut entries: Vec<ZipEntryInfo> = (0..zip.len())
        .map(|i| {
            let Ok(entry) = zip.by_index_data(i) else {
                return ZipEntryInfo::default();
            };
            let name = zip_name(entry.name_raw(), &entry, opts.decode_legacy);
            if !matches_member(name.as_bytes(), opts) {
                return ZipEntryInfo {
                    excluded: true,
                    ..Default::default()
                };
            }
            progress.total = progress.total.saturating_add(entry.size());
            #[expect(
                deprecated,
                reason = "the number names the methods the crate has no constant for"
            )]
            let method = entry.compression().to_u16();
            ZipEntryInfo {
                excluded: false,
                encrypted: entry.encrypted() && !entry.is_dir(),
                password_bytes: None,
                method,
                rel: safe_relative_path(name.as_bytes(), opts.decode_legacy),
                dir: entry.is_dir(),
            }
        })
        .collect();
    // A password-protected entry: ask for the password instead of calling the archive damaged
    // (#282), and check it against every such entry (each has its own check value, read without
    // decoding anything) before anything is written, so a mixed archive isn't left half extracted.
    if entries.iter().any(|e| e.encrypted) {
        let password = opts.password.ok_or(ArchiveError::Encrypted)?;
        let encodings: Vec<std::sync::Arc<[u8]>> = zip_password::forms(password)
            .into_iter()
            .map(std::sync::Arc::from)
            .collect();
        for (i, entry) in entries.iter_mut().enumerate().filter(|(_, e)| e.encrypted) {
            if cancelled(opts) {
                return Ok(ExtractSummary {
                    cancelled: true,
                    ..Default::default()
                });
            }
            for bytes in &encodings {
                match zip.by_index_decrypt(i, bytes) {
                    Ok(_) => {
                        entry.password_bytes = Some(std::sync::Arc::clone(bytes));
                        break;
                    }
                    Err(zip::result::ZipError::InvalidPassword) => {}
                    Err(source) => return Err(zip_error(source, true, entry.method)),
                }
            }
            if entry.password_bytes.is_none() {
                return Err(ArchiveError::WrongPassword);
            }
        }
    }
    (opts.progress)(progress);
    let workers = zip_parallel::workers(&entries, opts.workers);
    if workers > 1
        && let Some(archive) = archive
    {
        return zip_parallel::extract(zip, archive, &entries, dest, opts, progress, workers);
    }
    let mut summary = ExtractSummary::default();
    for (i, info) in entries.iter().enumerate() {
        if cancelled(opts) {
            summary.cancelled = true;
            return Ok(summary);
        }
        let mut on_bytes = |n: u64| {
            progress.done = progress.done.saturating_add(n);
            (opts.progress)(progress);
        };
        extract_zip_entry(&mut zip, i, info, dest, opts, &mut on_bytes)?.count(&mut summary);
        progress.files = summary.files;
        if opts.member.is_some() && summary.files > 0 {
            break;
        }
    }
    summary.cancelled = cancelled(opts);
    Ok(summary)
}

/// Extracts entry `i` of `zip` (described by `info`) under `dest`. The same for one thread and
/// for several (`zip_parallel`).
fn extract_zip_entry<R: Read + io::Seek>(
    zip: &mut zip::ZipArchive<R>,
    i: usize,
    info: &ZipEntryInfo,
    dest: &Path,
    opts: &ExtractOptions<'_>,
    on_bytes: &mut dyn FnMut(u64),
) -> Result<ZipOutcome, ArchiveError> {
    if info.excluded {
        return Ok(ZipOutcome::Excluded);
    }
    let encrypted = info.encrypted;
    // zstd is decoded here, from the raw bytes (`zstd.rs`); encrypted, it is left to the
    // zip crate, which says it can't.
    let zstd = info.method == zstd::ZIP_ZSTD && !encrypted;
    let entry = match info.password_bytes.as_deref() {
        Some(password) => zip.by_index_decrypt(i, password),
        None if zstd => zip.by_index_raw(i),
        None => zip.by_index(i),
    };
    let mut entry = entry.map_err(|source| zip_error(source, encrypted, info.method))?;
    let Some(rel) = &info.rel else {
        return Ok(ZipOutcome::Unsafe);
    };
    if entry.is_symlink() || (!opts.test_only && !clear_archive_path(dest, rel)) {
        return Ok(ZipOutcome::Unsafe);
    }
    let target = dest.join(rel);
    if entry.is_dir() {
        if !opts.test_only {
            fs::create_dir_all(&target).map_err(|source| ArchiveError::Create {
                path: target.clone(),
                source,
            })?;
        }
        return Ok(ZipOutcome::Dir);
    }
    let size = entry.size();
    let written = if zstd {
        let (packed, crc) = (entry.compressed_size(), entry.crc32());
        match zstd::ZstdEntry::new(&mut entry, packed, crc) {
            Ok(mut decoded) => write_new_file(&target, &mut decoded, Some(size), on_bytes, opts),
            Err(source) => Err(ArchiveError::Read {
                path: target.clone(),
                source,
            }),
        }
    } else {
        write_new_file(&target, &mut entry, Some(size), on_bytes, opts)
    };
    // ZipCrypto's check value is one byte: one wrong password in 256 passes it and decodes
    // to garbage, which fails here (bad data or CRC).
    let written = match written {
        // The zip crate says it can't decode a method only once it is read.
        Err(ArchiveError::Read { source, .. }) if source.kind() == io::ErrorKind::Unsupported => {
            Err(ArchiveError::UnsupportedMethod {
                method: zip_method_name(info.method),
            })
        }
        Err(ArchiveError::Read { .. }) if encrypted => Err(ArchiveError::WrongPassword),
        written => written,
    };
    Ok(ZipOutcome::File(written?))
}

/// Maps a zip error for an entry (`encrypted`: a password was needed for it; `method`: its
/// compression method's id).
fn zip_error(source: zip::result::ZipError, encrypted: bool, method: u16) -> ArchiveError {
    use zip::result::ZipError;
    match source {
        ZipError::UnsupportedArchive(ZipError::PASSWORD_REQUIRED) => ArchiveError::Encrypted,
        ZipError::InvalidPassword => ArchiveError::WrongPassword,
        // A method Iris doesn't decode (old PKZIP ones, JPEG, WavPack...): said so by name, not
        // called damage, so the app can offer another program (#341).
        ZipError::UnsupportedArchive(_) => ArchiveError::UnsupportedMethod {
            method: zip_method_name(method),
        },
        // Garbage from a wrong password (see above) can also fail as the stream starts.
        ZipError::Io(_) if encrypted => ArchiveError::WrongPassword,
        source => ArchiveError::CorruptZip {
            source: Box::new(source),
        },
    }
}

/// A zip compression method's name (APPNOTE 4.4.5), or its number.
fn zip_method_name(id: u16) -> String {
    match id {
        1 => "Shrink".into(),
        2..=5 => "Reduce".into(),
        6 => "Implode".into(),
        10 => "PKWARE DCL Implode".into(),
        18 => "IBM TERSE".into(),
        19 => "IBM LZ77".into(),
        93 => "zstd".into(),
        96 => "JPEG".into(),
        97 => "WavPack".into(),
        id => format!("#{id}"),
    }
}

fn extract_tar(
    reader: CountingReader<File>,
    total: u64,
    dest: &Path,
    opts: &ExtractOptions<'_>,
) -> Result<ExtractSummary, ArchiveError> {
    let counter = reader.read_counter();
    extract_tar_with_counter(
        reader,
        &|| counter.load(Ordering::Relaxed),
        total,
        dest,
        opts,
    )
}

fn extract_tar_with_counter(
    reader: impl Read,
    // Compressed position so far, the progress unit for tar streams.
    read: &dyn Fn() -> u64,
    total: u64,
    dest: &Path,
    opts: &ExtractOptions<'_>,
) -> Result<ExtractSummary, ArchiveError> {
    let mut archive = tar::Archive::new(reader);
    let mut summary = ExtractSummary::default();
    let mut progress = ExtractProgress {
        total,
        ..ExtractProgress::default()
    };
    (opts.progress)(progress);
    let entries = archive
        .entries()
        .map_err(|source| ArchiveError::NotTar { source })?;
    for entry in entries {
        if cancelled(opts) {
            summary.cancelled = true;
            return Ok(summary);
        }
        let mut entry = entry.map_err(|source| ArchiveError::CorruptTar { source })?;
        if !matches_member(&entry.path_bytes(), opts) {
            continue;
        }
        let Some(rel) = safe_relative_path(&entry.path_bytes(), opts.decode_legacy)
            .filter(|rel| opts.test_only || clear_archive_path(dest, rel))
        else {
            summary.skipped_unsafe += 1;
            continue;
        };
        let target = dest.join(&rel);
        match entry.header().entry_type() {
            tar::EntryType::Directory => {
                if !opts.test_only {
                    fs::create_dir_all(&target).map_err(|source| ArchiveError::Create {
                        path: target.clone(),
                        source,
                    })?;
                }
                summary.dirs += 1;
            }
            tar::EntryType::Regular | tar::EntryType::Continuous => {
                let mut on_bytes = |_: u64| {
                    progress.done = read();
                    (opts.progress)(progress);
                };
                let size = entry.size();
                write_new_file(&target, &mut entry, Some(size), &mut on_bytes, opts)?
                    .count(&mut summary);
                progress.files = summary.files;
                if opts.member.is_some() && summary.files > 0 {
                    break;
                }
            }
            // pax / GNU long names are handled by the tar crate; links and device files are
            // skipped.
            tar::EntryType::XGlobalHeader | tar::EntryType::XHeader => {}
            _ => summary.skipped_unsafe += 1,
        }
    }
    summary.cancelled = cancelled(opts);
    Ok(summary)
}

/// Counts bytes read (tar.gz uses the compressed read position as overall progress).
struct CountingReader<R> {
    inner: R,
    read: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

impl<R> CountingReader<R> {
    fn new(inner: R) -> Self {
        Self {
            inner,
            read: std::sync::Arc::default(),
        }
    }

    fn read_counter(&self) -> std::sync::Arc<std::sync::atomic::AtomicU64> {
        Arc::clone(&self.read)
    }
}

impl<R: Read> Read for CountingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.read.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
}

/// The format of the open archive `file` (at `path`): what its first bytes say, else `by_name`.
/// This is the one place the format of a file that is read is decided. One read of up to
/// [`HEAD_LEN`] bytes of a file that is about to be read anyway; `file` is rewound to the start.
/// The volumes of a split set (`x.7z.001`) keep their name's format: the set is named for it.
fn kind_of_file(
    file: &mut File,
    path: &Path,
    by_name: ArchiveKind,
) -> Result<ArchiveKind, ArchiveError> {
    use io::Seek as _;
    use iris_core::archive::{HEAD_LEN, kind_by_head};
    if matches!(by_name, ArchiveKind::SplitZip | ArchiveKind::SplitSevenZip) {
        return Ok(by_name);
    }
    let mut head = [0_u8; HEAD_LEN];
    let mut len = 0;
    while len < HEAD_LEN {
        match file.read(&mut head[len..]) {
            Ok(0) => break,
            Ok(read) => len += read,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            // The open that follows reports what is wrong with the file.
            Err(_) => break,
        }
    }
    file.rewind().map_err(|source| ArchiveError::Open {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(kind_by_head(&head[..len]).unwrap_or(by_name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use iris_core::archive::folder_name_for;
    use parking_lot::Mutex;
    use zip::write::SimpleFileOptions;

    mod formats;
    mod parallel;

    #[test]
    fn opening_one_zip_member_keeps_other_entries_in_the_archive() {
        let sandbox = Sandbox::new("member");
        let source = sandbox.0.join("archive.zip");
        let mut writer = zip::ZipWriter::new(File::create(&source).unwrap());
        for (name, data) in [("first.txt", b"one"), ("docs/second.txt", b"two")] {
            writer
                .start_file(name, SimpleFileOptions::default())
                .unwrap();
            writer.write_all(data).unwrap();
        }
        writer.finish().unwrap();
        let destination = sandbox.0.join("open");
        let cancel = AtomicBool::new(false);
        let options = ExtractOptions {
            test_only: false,
            selection: None,
            member: Some("docs/second.txt"),
            ..opts(&cancel, &|_| {})
        };
        let result = extract(&source, &destination, ArchiveKind::Zip, &options).unwrap();
        assert_eq!(result.files, 1);
        assert_eq!(
            fs::read(destination.join("docs/second.txt")).unwrap(),
            b"two"
        );
        assert!(!destination.join("first.txt").exists());
    }

    /// Tests run only in their own folder under %TEMP%, deleted afterwards (also when a test
    /// panics). The second field is what deletes it.
    struct Sandbox(
        PathBuf,
        #[expect(dead_code, reason = "held for its Drop, which deletes the folder")]
        tempfile::TempDir,
    );

    impl Sandbox {
        fn new(tag: &str) -> Self {
            let guard = tempfile::Builder::new()
                .prefix(&format!("arke-archive-test-{tag}-"))
                .tempdir()
                .unwrap();
            Self(guard.path().to_path_buf(), guard)
        }
    }

    /// Fake "Big5" for tests: maps 0xA4 0xA4 to a single CJK char.
    fn fake_big5(bytes: &[u8]) -> String {
        if bytes == [0xA4, 0xA4, b'.', b't', b'x', b't'] {
            "中.txt".into()
        } else {
            String::from_utf8_lossy(bytes).into_owned()
        }
    }

    fn opts<'a>(
        cancel: &'a AtomicBool,
        progress: &'a (dyn Fn(ExtractProgress) + Sync),
    ) -> ExtractOptions<'a> {
        ExtractOptions {
            test_only: false,
            selection: None,
            member: None,
            cancel,
            progress,
            decode_legacy: &fake_big5,
            password: None,
            // Big enough zips take the parallel path (`zip_parallel`).
            workers: 4,
        }
    }

    fn write_zip(path: &Path, entries: &[(&[u8], &[u8])]) {
        let mut zip = zip::ZipWriter::new(File::create(path).unwrap());
        for (name, body) in entries {
            if name.ends_with(b"/") {
                zip.add_directory(String::from_utf8_lossy(name), SimpleFileOptions::default())
                    .unwrap();
            } else {
                // Raw bytes as the name (an old zip without the UTF-8 flag).
                zip.start_file_from_path(unsafe_name(name), SimpleFileOptions::default())
                    .unwrap();
                zip.write_all(body).unwrap();
            }
        }
        zip.finish().unwrap();
    }

    fn unsafe_name(name: &[u8]) -> PathBuf {
        // The zip writer only takes strings; the non-UTF-8 case is tested separately in
        // safe_relative_path.
        PathBuf::from(String::from_utf8_lossy(name).into_owned())
    }

    #[expect(
        clippy::unnecessary_wraps,
        reason = "matches the zip writer's time callback"
    )]
    fn fixed_local_time(_: std::time::SystemTime) -> Option<[u16; 6]> {
        Some([2026, 11, 10, 9, 30, 0])
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "exercises the archive through an entire update and collision rollback"
    )]
    fn archive_update_preserves_original_and_refuses_collisions() {
        let root = tempfile::tempdir().unwrap();
        let cancel = AtomicBool::new(false);
        let opts = CompressOptions {
            cancel: &cancel,
            progress: &|_| {},
            local_time: &fixed_local_time,
        };
        let added = root.path().join("added.txt");
        fs::write(&added, b"new data").unwrap();
        for ext in ["zip", "7z"] {
            let path = root.path().join(format!("sample.{ext}"));
            if ext == "zip" {
                write_zip(&path, &[(b"old.txt", b"original")]);
            } else {
                let mut w = sevenz_rust2::ArchiveWriter::create(&path).unwrap();
                w.push_archive_entry(
                    sevenz_rust2::ArchiveEntry {
                        name: "old.txt".into(),
                        ..Default::default()
                    },
                    Some(io::Cursor::new(b"original")),
                )
                .unwrap();
                w.finish().unwrap();
            }
            let before = fs::read(&path).unwrap();
            cancel.store(true, Ordering::Relaxed);
            assert!(
                add_files(
                    std::slice::from_ref(&added),
                    &path,
                    "docs",
                    &fake_big5,
                    &opts
                )
                .unwrap()
                .cancelled
            );
            assert_eq!(before, fs::read(&path).unwrap());
            cancel.store(false, Ordering::Relaxed);
            let updated = add_files(
                std::slice::from_ref(&added),
                &path,
                "docs",
                &fake_big5,
                &opts,
            )
            .unwrap();
            assert_eq!(updated.files, 1);
            let after = fs::read(&path).unwrap();
            assert!(matches!(
                add_files(
                    std::slice::from_ref(&added),
                    &path,
                    "docs",
                    &fake_big5,
                    &opts
                ),
                Err(ArchiveError::Exists { .. })
            ));
            assert_eq!(after, fs::read(&path).unwrap());
            let extracted = root.path().join(ext);
            let kind = archive_kind(&format!("a.{ext}")).unwrap();
            let read = super::tests::opts(&cancel, &|_| {});
            extract(&path, &extracted, kind, &read).unwrap();
            assert_eq!(fs::read(extracted.join("old.txt")).unwrap(), b"original");
            assert_eq!(
                fs::read(extracted.join("docs/added.txt")).unwrap(),
                b"new data"
            );
            let selected = root.path().join(format!("selected-{ext}"));
            let roots = std::collections::HashSet::from(["docs".to_owned()]);
            let read = ExtractOptions {
                selection: Some(&roots),
                ..read
            };
            let result = extract(&path, &selected, kind, &read).unwrap();
            assert_eq!(result.files, 1);
            assert_eq!(result.skipped_unsafe, 0);
            assert!(!selected.join("old.txt").exists());
            let scratch = root.path().join(format!("test-{ext}"));
            let verified = extract(
                &path,
                &scratch,
                kind,
                &ExtractOptions {
                    test_only: true,
                    selection: None,
                    ..read
                },
            )
            .unwrap();
            assert_eq!(verified.files, 2);
            assert!(!scratch.join("old.txt").exists());
            let roots = std::collections::HashSet::from(["old.txt".to_owned()]);
            move_members(&path, kind, &roots, "docs", &cancel, &fake_big5).unwrap();
            let moved = root.path().join(format!("moved-{ext}"));
            extract(
                &path,
                &moved,
                kind,
                &ExtractOptions {
                    selection: None,
                    ..read
                },
            )
            .unwrap();
            assert_eq!(fs::read(moved.join("docs/old.txt")).unwrap(), b"original");
            assert!(!moved.join("old.txt").exists());
            let before = fs::read(&path).unwrap();
            assert!(
                move_members(
                    &path,
                    kind,
                    &std::collections::HashSet::from(["docs".into()]),
                    "docs",
                    &cancel,
                    &fake_big5
                )
                .is_err()
            );
            assert_eq!(before, fs::read(&path).unwrap());
        }
    }

    #[test]
    fn archive_legacy_encoding_is_used_even_for_unflagged_valid_utf8() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("legacy.zip");
        let mut zip = zip::ZipWriter::new(File::create(&path).unwrap());
        zip.start_file("xx.txt", SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"legacy").unwrap();
        zip.finish().unwrap();
        let mut bytes = fs::read(&path).unwrap();
        for pos in 0..bytes.len() - 6 {
            if &bytes[pos..pos + 6] == b"xx.txt" {
                bytes[pos..pos + 2].copy_from_slice(&[0xc2, 0xa2]);
            }
        }
        fs::write(&path, bytes).unwrap();
        let decode = |_: &[u8]| "legacy.txt".to_owned();
        assert_eq!(
            list_path(ArchiveKind::Zip, &path, 10, &decode)
                .unwrap()
                .items[0]
                .path,
            "legacy.txt"
        );
        let output = root.path().join("dest");
        let cancel = AtomicBool::new(false);
        extract(
            &path,
            &output,
            ArchiveKind::Zip,
            &ExtractOptions {
                member: Some("legacy.txt"),
                decode_legacy: &decode,
                ..opts(&cancel, &|_| {})
            },
        )
        .unwrap();
        assert_eq!(fs::read(output.join("legacy.txt")).unwrap(), b"legacy");
    }

    #[test]
    fn archive_test_detects_corrupt_file_contents() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("bad.zip");
        let mut zip = zip::ZipWriter::new(File::create(&path).unwrap());
        zip.start_file(
            "test.txt",
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored),
        )
        .unwrap();
        zip.write_all(b"find this payload").unwrap();
        zip.finish().unwrap();
        let mut bytes = fs::read(&path).unwrap();
        let pos = bytes
            .windows(17)
            .position(|w| w == b"find this payload")
            .unwrap();
        bytes[pos] ^= 1;
        fs::write(&path, bytes).unwrap();
        let cancel = AtomicBool::new(false);
        let result = extract(
            &path,
            &root.path().join("test"),
            ArchiveKind::Zip,
            &ExtractOptions {
                test_only: true,
                ..opts(&cancel, &|_| {})
            },
        );
        assert!(result.is_err());
    }

    #[test]
    fn compresses_folders_and_round_trips() {
        let sb = Sandbox::new("zip-make");
        let src = sb.0.join("project");
        fs::create_dir_all(src.join("sub")).unwrap();
        fs::create_dir_all(src.join("empty")).unwrap();
        fs::write(src.join("a.txt"), "aaa").unwrap();
        // Non-ASCII name: must survive the round trip (zip UTF-8 name flag).
        fs::write(src.join("sub").join("中文.md"), "# Title").unwrap();
        fs::write(sb.0.join("x.txt"), "xxx").unwrap();
        let dest = sb.0.join("project.zip");
        let cancel = AtomicBool::new(false);
        let progress = |_: ExtractProgress| {};
        let opts = CompressOptions {
            cancel: &cancel,
            progress: &progress,
            local_time: &fixed_local_time,
        };
        let stale = dest.with_extension("zip.partial");
        fs::write(&stale, b"previous task").unwrap();
        let summary = compress(&[src.clone(), sb.0.join("x.txt")], &dest, &opts).unwrap();
        assert_eq!(fs::read(&stale).unwrap(), b"previous task");
        assert_eq!(
            (summary.files, summary.dirs, summary.cancelled),
            (3, 3, false)
        );
        assert_eq!(fs::read(&stale).unwrap(), b"previous task");
        // No overwrite.
        assert!(matches!(
            compress(&[sb.0.join("x.txt")], &dest, &opts),
            Err(ArchiveError::Exists { path }) if path == dest
        ));

        let mut names: Vec<String> = zip::ZipArchive::new(File::open(&dest).unwrap())
            .unwrap()
            .file_names()
            .map(|n| n.unwrap().into_owned())
            .collect();
        names.sort();
        assert_eq!(
            names,
            [
                "project/",
                "project/a.txt",
                "project/empty/",
                "project/sub/",
                "project/sub/中文.md",
                "x.txt"
            ]
        );
        let out = sb.0.join("out");
        let noop = |_: ExtractProgress| {};
        extract(&dest, &out, ArchiveKind::Zip, &self::opts(&cancel, &noop)).unwrap();
        assert_eq!(
            fs::read_to_string(out.join("project").join("sub").join("中文.md")).unwrap(),
            "# Title"
        );
        assert!(out.join("project").join("empty").is_dir());

        // Cancel: leaves no files.
        cancel.store(true, Ordering::Relaxed);
        let dest2 = sb.0.join("cancelled.zip");
        let summary = compress(&[src], &dest2, &opts).unwrap();
        assert!(summary.cancelled);
        assert!(!dest2.exists() && !sb.0.join("cancelled.zip.partial").exists());
    }

    fn tree_paths(items: &[(&str, bool)]) -> Vec<String> {
        let listing = ArchiveListing {
            items: items
                .iter()
                .map(|&(path, is_dir)| ArchiveItem {
                    path: path.into(),
                    size: u64::from(!is_dir),
                    is_dir,
                })
                .collect(),
            dirs: items.iter().filter(|i| i.1).count(),
            files: items.iter().filter(|i| !i.1).count(),
            ..ArchiveListing::default()
        };
        let ordered = listing.into_tree_order();
        assert_eq!(ordered.dirs + ordered.files, ordered.items.len());
        ordered
            .items
            .into_iter()
            .map(|i| {
                if i.is_dir {
                    format!("{}/", i.path)
                } else {
                    i.path
                }
            })
            .collect()
    }

    #[test]
    fn archive_items_are_listed_in_tree_order() {
        // Archive order: contents before their folders, and '-' (0x2D) sorting before '/'.
        let ordered = tree_paths(&[
            ("a/c/d.txt", false),
            ("a-b.txt", false),
            ("a/b.txt", false),
            ("a/c", true),
            ("a", true),
            ("Z.txt", false),
            ("file10.txt", false),
            ("file2.txt", false),
        ]);
        assert_eq!(
            ordered,
            [
                "a/",
                "a/c/",
                "a/c/d.txt",
                "a/b.txt",
                "a-b.txt",
                "file2.txt",
                "file10.txt",
                "Z.txt",
            ]
        );
    }

    #[test]
    fn folders_only_named_in_paths_are_listed() {
        // No folder records at all, as zips made by some tools are.
        let ordered = tree_paths(&[
            ("a/c/d.txt", false),
            ("a-b.txt", false),
            ("a/b.txt", false),
            ("b/x.txt", false),
        ]);
        assert_eq!(
            ordered,
            [
                "a/",
                "a/c/",
                "a/c/d.txt",
                "a/b.txt",
                "b/",
                "b/x.txt",
                "a-b.txt"
            ]
        );
    }

    #[test]
    fn lists_zip_without_extracting() {
        let sb = Sandbox::new("zip-list");
        let zip = sb.0.join("a.zip");
        write_zip(
            &zip,
            &[
                (b"dir/", b""),
                (b"dir/report.txt", b"hello"),
                (b"b.bin", b"xy"),
            ],
        );
        let listing = list(ArchiveKind::Zip, File::open(&zip).unwrap(), 2, &fake_big5).unwrap();
        assert!(listing.complete);
        assert_eq!((listing.files, listing.dirs, listing.size), (2, 1, 7));
        assert_eq!(
            listing.items,
            [
                ArchiveItem {
                    path: "dir".into(),
                    size: 0,
                    is_dir: true
                },
                ArchiveItem {
                    path: "dir/report.txt".into(),
                    size: 5,
                    is_dir: false
                },
            ]
        );
        assert!(!sb.0.join("dir").exists(), "listing extracts nothing");
    }

    #[test]
    fn numbered_zip_parts_list_extract_and_report_a_gap() {
        let sb = Sandbox::new("numbered-zip");
        let file = sb.0.join("完整.zip");
        write_zip(&file, &[("报告.txt".as_bytes(), b"hello from both parts")]);
        let zipped = fs::read(file).unwrap();
        let first = sb.0.join("报告.zip.001");
        let second = sb.0.join("报告.zip.002");
        let third = sb.0.join("报告.zip.003");
        let cut = zipped.len() / 3;
        fs::write(&first, &zipped[..cut]).unwrap();
        fs::write(&second, &zipped[cut..cut * 2]).unwrap();
        fs::write(&third, &zipped[cut * 2..]).unwrap();
        let kind = archive_kind("报告.zip.001").unwrap();
        let listing = list_path(kind, &first, 10, &fake_big5).unwrap();
        assert!(listing.split);
        assert_eq!(listing.items[0].path, "报告.txt");
        let cancel = AtomicBool::new(false);
        let destination = sb.0.join("out");
        extract(&first, &destination, kind, &opts(&cancel, &|_| {})).unwrap();
        assert_eq!(
            fs::read(destination.join("报告.txt")).unwrap(),
            b"hello from both parts"
        );
        fs::remove_file(second).unwrap();
        assert!(matches!(
            list_path(kind, &first, 10, &fake_big5),
            Err(ArchiveError::Open { source, .. }) if source.kind() == io::ErrorKind::NotFound
        ));
    }

    #[test]
    fn numbered_seven_zip_uses_the_existing_password_reader() {
        let sb = Sandbox::new("numbered-seven-zip");
        let archive = include_bytes!("engine/tests/fixtures/aes.7z");
        let first = sb.0.join("backup.7z.001");
        fs::write(&first, &archive[..archive.len() / 2]).unwrap();
        fs::write(sb.0.join("backup.7z.002"), &archive[archive.len() / 2..]).unwrap();
        let kind = archive_kind("backup.7z.001").unwrap();
        assert!(matches!(
            list_path(kind, &first, 10, &fake_big5),
            Err(ArchiveError::Encrypted)
                | Ok(ArchiveListing {
                    split: true,
                    encrypted: true,
                    ..
                })
        ));
        let cancel = AtomicBool::new(false);
        let options = ExtractOptions {
            password: Some("secret"),
            ..opts(&cancel, &|_| {})
        };
        let out = sb.0.join("out");
        extract(&first, &out, kind, &options).unwrap();
        assert!(fs::metadata(out.join("a.txt")).unwrap().len() > 0);
    }

    #[test]
    fn disk_numbered_zip_normalizes_offsets_and_extracts_across_disks() {
        let sb = Sandbox::new("disk-numbered-zip");
        let file = sb.0.join("original.zip");
        write_zip(
            &file,
            &[(b"first.txt", b"first"), (b"second.txt", b"second")],
        );
        let mut zipped = fs::read(file).unwrap();
        let signature_at = |bytes: &[u8], signature| {
            bytes
                .windows(4)
                .position(|bytes| bytes == signature)
                .unwrap()
        };
        let directory = signature_at(&zipped, b"PK\x01\x02");
        let second_header = signature_at(&zipped[5..directory], b"PK\x03\x04") + 5;
        let cut = second_header - 2;
        let second_entry = directory + 1 + signature_at(&zipped[directory + 1..], b"PK\x01\x02");
        let end = signature_at(&zipped[directory..], b"PK\x05\x06") + directory;
        zipped[second_entry + 34..second_entry + 36].copy_from_slice(&1u16.to_le_bytes());
        zipped[second_entry + 42..second_entry + 46].copy_from_slice(&2u32.to_le_bytes());
        zipped[end + 4..end + 6].copy_from_slice(&1u16.to_le_bytes());
        zipped[end + 6..end + 8].copy_from_slice(&1u16.to_le_bytes());
        zipped[end + 16..end + 20]
            .copy_from_slice(&u32::try_from(directory - cut).unwrap().to_le_bytes());
        zipped[end + 20..end + 22].copy_from_slice(&3u16.to_le_bytes());
        zipped.extend_from_slice(b"abc");
        let last = sb.0.join("volume.zip");
        fs::write(sb.0.join("volume.z01"), &zipped[..cut]).unwrap();
        fs::write(&last, &zipped[cut..]).unwrap();
        assert!(
            list_path(ArchiveKind::Zip, &last, 10, &fake_big5)
                .unwrap()
                .split
        );
        let cancel = AtomicBool::new(false);
        let dest = sb.0.join("out");
        extract(&last, &dest, ArchiveKind::Zip, &opts(&cancel, &|_| {})).unwrap();
        assert_eq!(fs::read(dest.join("first.txt")).unwrap(), b"first");
        assert_eq!(fs::read(dest.join("second.txt")).unwrap(), b"second");
    }

    #[test]
    fn extracts_zip_with_nested_dirs_and_chinese_names() {
        // CJK names are the point here: they must extract to the same Unicode paths.
        let sb = Sandbox::new("zip");
        let zip_path = sb.0.join("專案.zip");
        let big = vec![7u8; 300_000];
        write_zip(
            &zip_path,
            &[
                ("資料夾/".as_bytes(), b""),
                ("資料夾/報告.txt".as_bytes(), b"hello"),
                (b"a/b/c.bin", &big),
            ],
        );
        let dest = sb.0.join(folder_name_for("專案.zip"));
        let cancel = AtomicBool::new(false);
        let seen = Mutex::new(Vec::new());
        let progress = |p: ExtractProgress| seen.lock().push(p);
        let summary = extract(
            &zip_path,
            &dest,
            ArchiveKind::Zip,
            &opts(&cancel, &progress),
        )
        .unwrap();
        assert_eq!(summary.files, 2);
        assert!(!summary.cancelled);
        assert_eq!(
            fs::read_to_string(dest.join("資料夾/報告.txt")).unwrap(),
            "hello"
        );
        assert_eq!(fs::metadata(dest.join("a/b/c.bin")).unwrap().len(), 300_000);
        let last = *seen.lock().last().unwrap();
        assert_eq!(last.done, last.total);
        assert_eq!(last.total, 300_005);
    }

    #[test]
    fn never_overwrites_and_rejects_path_traversal() {
        let sb = Sandbox::new("safe");
        let zip_path = sb.0.join("evil.zip");
        // ZipWriter refuses `..`, so test the path check directly and "no overwrite" separately.
        write_zip(
            &zip_path,
            &[(b"keep.txt", b"from zip"), (b"new.txt", b"new")],
        );
        let dest = sb.0.join("dest");
        fs::create_dir_all(&dest).unwrap();
        fs::write(dest.join("keep.txt"), "user data").unwrap();
        let cancel = AtomicBool::new(false);
        let progress = |_: ExtractProgress| {};
        let summary = extract(
            &zip_path,
            &dest,
            ArchiveKind::Zip,
            &opts(&cancel, &progress),
        )
        .unwrap();
        assert_eq!(summary.skipped_existing, 1);
        assert_eq!(summary.files, 1);
        assert_eq!(
            fs::read_to_string(dest.join("keep.txt")).unwrap(),
            "user data"
        );

        let none = |_: &[u8]| String::new();
        for bad in [
            &b"../evil.txt"[..],
            b"a/../../evil.txt",
            b"/etc/passwd",
            b"\\windows\\system32\\x.dll",
            b"C:/Windows/x.dll",
            b"C:x.dll",
            b"a\0b",
            b"",
            b"./",
        ] {
            assert_eq!(
                safe_relative_path(bad, &none),
                None,
                "{:?}",
                String::from_utf8_lossy(bad)
            );
        }
        assert_eq!(
            safe_relative_path(b"a\\b/./c.txt", &none),
            Some(PathBuf::from("a").join("b").join("c.txt"))
        );
        assert_eq!(
            safe_relative_path(b"dir/CON.txt", &none),
            Some(PathBuf::from("dir").join("_CON.txt"))
        );
        assert_eq!(
            safe_relative_path(b"what?.txt", &none),
            Some(PathBuf::from("what_.txt"))
        );
        // Non-UTF-8 legacy names go through the decoder.
        assert_eq!(
            safe_relative_path(&[0xA4, 0xA4, b'.', b't', b'x', b't'], &fake_big5),
            Some(PathBuf::from("中.txt"))
        );
    }

    #[test]
    fn extracts_tar_gz_and_can_cancel() {
        let sb = Sandbox::new("tgz");
        let tgz = sb.0.join("backup.tar.gz");
        {
            let gz = flate2::write::GzEncoder::new(
                File::create(&tgz).unwrap(),
                flate2::Compression::fast(),
            );
            let mut builder = tar::Builder::new(gz);
            for i in 0..20 {
                let body = vec![b'x'; 10_000];
                let mut header = tar::Header::new_gnu();
                header.set_size(body.len() as u64);
                header.set_mode(0o644);
                header.set_cksum();
                builder
                    .append_data(&mut header, format!("docs/file_{i}.txt"), &body[..])
                    .unwrap();
            }
            builder.into_inner().unwrap().finish().unwrap();
        }
        assert_eq!(archive_kind("backup.TAR.GZ"), Some(ArchiveKind::TarGz));
        assert_eq!(folder_name_for("backup.tar.gz"), "backup");
        // Preview: only the first few items; tar is not read further.
        let listing = list(ArchiveKind::TarGz, File::open(&tgz).unwrap(), 5, &fake_big5).unwrap();
        assert_eq!(listing.items.len(), 5);
        assert!(!listing.complete);
        assert_eq!(listing.items[0].path, "docs/file_0.txt");
        assert_eq!(listing.items[0].size, 10_000);

        let cancel = AtomicBool::new(false);
        let progress = |_: ExtractProgress| {};
        let dest = sb.0.join("all");
        let summary = extract(&tgz, &dest, ArchiveKind::TarGz, &opts(&cancel, &progress)).unwrap();
        assert_eq!(summary.files, 20);
        assert!(dest.join("docs").join("file_7.txt").exists());

        let disguised = sb.0.join("backup.tar");
        fs::copy(&tgz, &disguised).unwrap();
        let items = list_path(ArchiveKind::Tar, &disguised, 100, &fake_big5).unwrap();
        assert!(items.complete);
        assert_eq!(items.items.len(), 20);
        let out = sb.0.join("disguised");
        assert_eq!(
            extract(
                &disguised,
                &out,
                ArchiveKind::Tar,
                &opts(&cancel, &progress)
            )
            .unwrap()
            .files,
            20
        );
        assert_eq!(
            fs::read(out.join("docs/file_19.txt")).unwrap(),
            vec![b'x'; 10_000]
        );

        // Cancel at the third file.
        let cancel = AtomicBool::new(false);
        let progress = |p: ExtractProgress| {
            if p.files >= 3 {
                cancel.store(true, Ordering::Relaxed);
            }
        };
        let dest = sb.0.join("partial");
        let summary = extract(&tgz, &dest, ArchiveKind::TarGz, &opts(&cancel, &progress)).unwrap();
        assert!(summary.cancelled);
        assert!(summary.files < 20, "{summary:?}");
    }

    /// An archive that breaks off inside a file (an old tar.exe stops at a RAR entry it can't
    /// decode) is an error, and the half-written file is not left behind looking like the real
    /// one; the files before it stay (#229).
    #[test]
    fn a_file_cut_off_is_not_left_half_written() {
        let sb = Sandbox::new("cut");
        let tar_path = sb.0.join("cut.tar");
        {
            let mut builder = tar::Builder::new(File::create(&tar_path).unwrap());
            for (name, len) in [("whole.docx", 5_000usize), ("cut.docx", 200_000)] {
                let body = vec![b'w'; len];
                let mut header = tar::Header::new_gnu();
                header.set_size(len as u64);
                header.set_mode(0o644);
                header.set_cksum();
                builder.append_data(&mut header, name, &body[..]).unwrap();
            }
            builder.finish().unwrap();
        }
        // Keep the first entry and part of the second.
        let bytes = fs::read(&tar_path).unwrap();
        fs::write(&tar_path, &bytes[..512 + 5_120 + 512 + 60_000]).unwrap();

        let cancel = AtomicBool::new(false);
        let progress = |_: ExtractProgress| {};
        let dest = sb.0.join("out");
        let result = extract(
            &tar_path,
            &dest,
            ArchiveKind::Tar,
            &opts(&cancel, &progress),
        );
        assert!(result.is_err(), "{result:?}");
        assert_eq!(fs::read(dest.join("whole.docx")).unwrap().len(), 5_000);
        assert!(!dest.join("cut.docx").exists(), "no half-written file");
    }

    /// Cancelling inside a big file removes that file instead of keeping part of it.
    #[test]
    fn cancelling_inside_a_file_removes_it() {
        let sb = Sandbox::new("cancel-mid");
        let tar_path = sb.0.join("big.tar");
        {
            let mut builder = tar::Builder::new(File::create(&tar_path).unwrap());
            let body = vec![b'b'; 4 * 1024 * 1024];
            let mut header = tar::Header::new_gnu();
            header.set_size(body.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder
                .append_data(&mut header, "big.bin", &body[..])
                .unwrap();
            builder.finish().unwrap();
        }
        let cancel = AtomicBool::new(false);
        let progress = |p: ExtractProgress| {
            if p.done > 0 {
                cancel.store(true, Ordering::Relaxed);
            }
        };
        let dest = sb.0.join("out");
        let summary = extract(
            &tar_path,
            &dest,
            ArchiveKind::Tar,
            &opts(&cancel, &progress),
        )
        .unwrap();
        assert!(summary.cancelled);
        assert_eq!(summary.files, 0);
        assert_eq!(summary.skipped_existing, 0, "not counted as already there");
        assert!(!dest.join("big.bin").exists());
    }

    #[test]
    fn garbage_is_a_clear_error() {
        let sb = Sandbox::new("bad");
        let path = sb.0.join("bad.zip");
        fs::write(&path, b"definitely not a zip").unwrap();
        let cancel = AtomicBool::new(false);
        let progress = |_: ExtractProgress| {};
        let err = extract(
            &path,
            &sb.0.join("out"),
            ArchiveKind::Zip,
            &opts(&cancel, &progress),
        )
        .unwrap_err();
        assert!(matches!(err, ArchiveError::NotZip { .. }), "{err:?}");
        assert!(err.to_string().contains("zip"), "{err}");
    }

    // ───────────────────────── 7z, RAR and compressed tars ─────────────────────────

    /// Names outside every ANSI code page (Korean, Simplified Chinese, emoji next to Traditional
    /// Chinese): they must come out exact, which tar.exe can't do.
    const CJK_DIR: &str = "資料夾";
    const CJK_FILE: &str = "資料夾/報告.txt";
    const WIDE_FILE: &str = "한국어_简体_😀.txt";

    #[test]
    fn detects_new_formats_and_rar_volumes() {
        for (name, kind) in [
            ("a.7z", ArchiveKind::SevenZip),
            ("A.RAR", ArchiveKind::Rar),
            ("a.tar.xz", ArchiveKind::TarXz),
            ("a.TXZ", ArchiveKind::TarXz),
            ("a.tar.bz2", ArchiveKind::TarBz2),
            ("a.tbz", ArchiveKind::TarBz2),
            ("a.tar.zst", ArchiveKind::TarZst),
            ("a.tzst", ArchiveKind::TarZst),
            ("movie.part1.rar", ArchiveKind::Rar),
            ("movie.PART001.rar", ArchiveKind::Rar),
            ("a.party.rar", ArchiveKind::Rar),
        ] {
            assert_eq!(archive_kind(name), Some(kind), "{name}");
        }
        // Later volumes can't be opened on their own.
        assert_eq!(archive_kind("movie.part2.rar"), None);
        assert_eq!(archive_kind("movie.part02.RAR"), None);
        assert_eq!(folder_name_for("movie.part01.rar"), "movie");
        assert_eq!(folder_name_for("a.party.rar"), "a.party");
        assert_eq!(folder_name_for("資料.7z"), "資料");
        assert_eq!(folder_name_for("x.tar.zst"), "x");
        assert!(ArchiveKind::Rar.needs_path() && ArchiveKind::TarXz.needs_path());
        assert!(!ArchiveKind::SevenZip.needs_path() && !ArchiveKind::TarGz.needs_path());
        assert!(matches!(
            list(ArchiveKind::Rar, io::Cursor::new(Vec::new()), 1, &fake_big5),
            Err(ArchiveError::NeedsFile { format: "RAR" })
        ));

        let sb = Sandbox::new("volumes");
        for name in [
            "set.part01.rar",
            "set.part02.rar",
            "set.part03.rar",
            "set.part05.rar",
        ] {
            fs::write(sb.0.join(name), b"").unwrap();
        }
        assert_eq!(
            rar_volumes(&sb.0.join("set.part01.rar")),
            ["set.part01.rar", "set.part02.rar", "set.part03.rar"].map(|n| sb.0.join(n))
        );
        for name in ["old.rar", "old.r00", "old.r01"] {
            fs::write(sb.0.join(name), b"").unwrap();
        }
        assert_eq!(
            rar_volumes(&sb.0.join("old.rar")),
            ["old.rar", "old.r00", "old.r01"].map(|n| sb.0.join(n))
        );
        assert_eq!(
            rar_volumes(&sb.0.join("single.rar")),
            [sb.0.join("single.rar")]
        );
    }

    /// Writes a 7z: `solid` entries go into one solid block, after the separate ones.
    fn write_7z(path: &Path, separate: Vec<(sevenz_rust2::ArchiveEntry, Vec<u8>)>, solid: usize) {
        use sevenz_rust2::{ArchiveEntry, ArchiveWriter, SourceReader};
        let mut writer = ArchiveWriter::create(path).unwrap();
        for (entry, body) in separate {
            writer.push_archive_entry(entry, Some(&body[..])).unwrap();
        }
        if solid > 0 {
            let bodies: Vec<Vec<u8>> = (0..solid)
                .map(|i| vec![b'a' + (i % 26) as u8; 10_000])
                .collect();
            let entries = (0..solid)
                .map(|i| ArchiveEntry::new_file(&format!("solid/檔案_{i}.txt")))
                .collect();
            let readers = bodies.iter().map(|b| SourceReader::new(&b[..])).collect();
            writer.push_archive_entries(entries, readers).unwrap();
        }
        writer.finish().unwrap();
    }

    #[test]
    fn replacing_a_file_inside_a_solid_block_keeps_other_members() {
        let sb = Sandbox::new("replacing-solid");
        let path = sb.0.join("archive.7z");
        let edited = sb.0.join("edited.txt");
        let dest = sb.0.join("out");
        write_7z(
            &path,
            vec![(
                sevenz_rust2::ArchiveEntry::new_file("separate.txt"),
                b"copy".to_vec(),
            )],
            3,
        );
        fs::write(&edited, b"revised").unwrap();
        let meta = fs::metadata(&path).unwrap();
        let original = (meta.len(), meta.modified().unwrap());
        let cancel = AtomicBool::new(false);
        assert!(
            replace_member(
                &path,
                &edited,
                "solid/檔案_1.txt",
                (original.0 + 1, original.1),
                &cancel,
                &fake_big5
            )
            .is_err()
        );
        replace_member(
            &path,
            &edited,
            "solid/檔案_1.txt",
            original,
            &cancel,
            &fake_big5,
        )
        .unwrap();
        extract(&path, &dest, ArchiveKind::SevenZip, &opts(&cancel, &|_| {})).unwrap();
        assert_eq!(fs::read(dest.join("solid/檔案_1.txt")).unwrap(), b"revised");
        assert_eq!(
            fs::read(dest.join("solid/檔案_2.txt")).unwrap(),
            vec![b'c'; 10_000]
        );
        assert_eq!(fs::read(dest.join("separate.txt")).unwrap(), b"copy");
    }

    #[test]
    fn deleting_selected_members_preserves_other_files_in_zip_and_solid_7z() {
        for (ext, kind) in [("zip", ArchiveKind::Zip), ("7z", ArchiveKind::SevenZip)] {
            use sevenz_rust2::ArchiveEntry;
            let sb = Sandbox::new("delete-members");
            let path = sb.0.join(format!("archive.{ext}"));
            let remove = "solid/檔案_0.txt";
            let keep = "solid/檔案_1.txt";
            if kind == ArchiveKind::Zip {
                let mut writer = zip::ZipWriter::new(File::create(&path).unwrap());
                for (name, bytes) in [
                    (remove, vec![b'a'; 10_000]),
                    (keep, vec![b'b'; 10_000]),
                    ("delete/one.txt", b"remove".to_vec()),
                    ("keep.txt", b"retained".to_vec()),
                    ("empty.txt", vec![]),
                ] {
                    writer
                        .start_file(name, zip::write::SimpleFileOptions::default())
                        .unwrap();
                    std::io::Write::write_all(&mut writer, &bytes).unwrap();
                }
                writer.finish().unwrap();
            } else {
                write_7z(
                    &path,
                    vec![
                        (ArchiveEntry::new_file("delete/one.txt"), b"remove".to_vec()),
                        (ArchiveEntry::new_file("keep.txt"), b"retained".to_vec()),
                        (ArchiveEntry::new_file("empty.txt"), vec![]),
                    ],
                    2,
                );
            }
            let meta = fs::metadata(&path).unwrap();
            let stamp = (meta.len(), meta.modified().unwrap());
            let cancel = AtomicBool::new(false);
            let roots = std::collections::HashSet::from([remove.to_owned(), "delete".to_owned()]);
            assert!(
                delete_members(&path, &roots, (stamp.0 + 1, stamp.1), &cancel, &fake_big5).is_err()
            );
            assert_eq!(fs::metadata(&path).unwrap().len(), stamp.0);
            delete_members(&path, &roots, stamp, &cancel, &fake_big5).unwrap();
            let dest = sb.0.join("out");
            extract(&path, &dest, kind, &opts(&cancel, &|_| {})).unwrap();
            assert!(!dest.join(remove).exists());
            assert!(!dest.join("delete").exists());
            assert_eq!(fs::read(dest.join(keep)).unwrap(), vec![b'b'; 10_000]);
            assert_eq!(fs::read(dest.join("keep.txt")).unwrap(), b"retained");
            assert_eq!(fs::read(dest.join("empty.txt")).unwrap(), b"");
        }
    }

    fn sample_7z(path: &Path) {
        use sevenz_rust2::ArchiveEntry;
        let mut link = ArchiveEntry::new_file("link");
        link.has_windows_attributes = true;
        link.windows_attributes = 0x400;
        write_7z(
            path,
            vec![
                (ArchiveEntry::new_directory(CJK_DIR), Vec::new()),
                (ArchiveEntry::new_file(CJK_FILE), b"hello".to_vec()),
                (ArchiveEntry::new_file(WIDE_FILE), b"wide".to_vec()),
                (ArchiveEntry::new_file("../evil.txt"), b"evil".to_vec()),
                (link, b"C:\\Windows".to_vec()),
            ],
            4,
        );
    }

    #[test]
    fn lists_and_extracts_7z_with_cjk_names() {
        let sb = Sandbox::new("7z");
        let path = sb.0.join("專案.7z");
        sample_7z(&path);

        let listing = list_path(ArchiveKind::SevenZip, &path, 100, &fake_big5).unwrap();
        assert!(listing.complete);
        assert_eq!((listing.files, listing.dirs), (8, 1));
        let names: Vec<&str> = listing.items.iter().map(|i| i.path.as_str()).collect();
        assert!(
            names.contains(&CJK_FILE) && names.contains(&WIDE_FILE),
            "{names:?}"
        );
        assert!(names.contains(&"solid/檔案_3.txt"), "{names:?}");
        let short = list(
            ArchiveKind::SevenZip,
            File::open(&path).unwrap(),
            2,
            &fake_big5,
        )
        .unwrap();
        assert_eq!((short.items.len(), short.files + short.dirs), (2, 9));

        let dest = sb.0.join(folder_name_for("專案.7z"));
        let cancel = AtomicBool::new(false);
        let seen = Mutex::new(Vec::new());
        let progress = |p: ExtractProgress| seen.lock().push(p);
        let summary = extract(
            &path,
            &dest,
            ArchiveKind::SevenZip,
            &opts(&cancel, &progress),
        )
        .unwrap();
        assert_eq!(
            (summary.files, summary.dirs, summary.skipped_unsafe),
            (6, 1, 2),
            "{summary:?}"
        );
        assert_eq!(fs::read_to_string(dest.join(CJK_FILE)).unwrap(), "hello");
        assert_eq!(fs::read_to_string(dest.join(WIDE_FILE)).unwrap(), "wide");
        assert_eq!(
            fs::read(dest.join("solid").join("檔案_2.txt")).unwrap(),
            vec![b'c'; 10_000]
        );
        assert!(!dest.join("link").exists() && !sb.0.join("evil.txt").exists());
        let last = *seen.lock().last().unwrap();
        assert_eq!((last.done, last.total), (40_023, 40_023));

        // Again into the same folder: nothing is overwritten, even inside the solid block.
        fs::write(dest.join("solid").join("檔案_1.txt"), "user data").unwrap();
        let summary = extract(
            &path,
            &dest,
            ArchiveKind::SevenZip,
            &opts(&cancel, &progress),
        )
        .unwrap();
        assert_eq!((summary.files, summary.skipped_existing), (0, 6));
        assert_eq!(
            fs::read_to_string(dest.join("solid").join("檔案_1.txt")).unwrap(),
            "user data"
        );
    }

    #[test]
    fn cancels_7z_and_reports_garbage() {
        let sb = Sandbox::new("7z-cancel");
        let path = sb.0.join("many.7z");
        write_7z(&path, Vec::new(), 20);
        let cancel = AtomicBool::new(false);
        let progress = |p: ExtractProgress| {
            if p.files >= 3 {
                cancel.store(true, Ordering::Relaxed);
            }
        };
        let summary = extract(
            &path,
            &sb.0.join("out"),
            ArchiveKind::SevenZip,
            &opts(&cancel, &progress),
        )
        .unwrap();
        assert!(summary.cancelled);
        assert!(summary.files >= 3 && summary.files < 20, "{summary:?}");

        let bad = sb.0.join("bad.7z");
        fs::write(&bad, b"not a 7z at all").unwrap();
        let err = list_path(ArchiveKind::SevenZip, &bad, 10, &fake_big5).unwrap_err();
        assert!(matches!(err, ArchiveError::NotSevenZip { .. }), "{err:?}");
        assert!(err.to_string().contains("7z"), "{err}");
    }

    /// A password-protected zip says so (as a 7z does), not that the archive is damaged (#282).
    #[test]
    fn a_zip_with_a_password_says_so() {
        let sb = Sandbox::new("zip-password");
        let path = sb.0.join("secret.zip");
        write_zip(&path, &[(b"a.txt", b"hello")]);
        // Set "encrypted" (general purpose flag bit 0) in the local and central headers, as an
        // encrypting zip tool does.
        let mut bytes = fs::read(&path).unwrap();
        for (signature, flags_at) in [(0x0403_4b50_u32, 6), (0x0201_4b50, 8)] {
            let at = bytes
                .windows(4)
                .position(|w| w == signature.to_le_bytes())
                .unwrap();
            bytes[at + flags_at] |= 1;
        }
        fs::write(&path, bytes).unwrap();
        let cancel = AtomicBool::new(false);
        let err = extract(
            &path,
            &sb.0.join("out"),
            ArchiveKind::Zip,
            &opts(&cancel, &|_| {}),
        )
        .unwrap_err();
        assert!(matches!(err, ArchiveError::Encrypted), "{err:?}");
    }

    /// Only the second entry is password-protected: it fails before the first is written.
    #[test]
    fn a_zip_with_one_encrypted_entry_extracts_nothing() {
        let sb = Sandbox::new("zip-mixed-password");
        let path = sb.0.join("mixed.zip");
        write_zip(&path, &[(b"a.txt", b"hello"), (b"b.txt", b"secret")]);
        // Set the "encrypted" flag on the second entry's local and central headers only.
        let mut bytes = fs::read(&path).unwrap();
        for (signature, flags_at) in [(0x0403_4b50_u32, 6), (0x0201_4b50, 8)] {
            let sig = signature.to_le_bytes();
            let second = bytes
                .windows(4)
                .enumerate()
                .filter(|(_, w)| *w == sig)
                .nth(1)
                .unwrap()
                .0;
            bytes[second + flags_at] |= 1;
        }
        fs::write(&path, bytes).unwrap();
        let out = sb.0.join("out");
        let cancel = AtomicBool::new(false);
        let err = extract(&path, &out, ArchiveKind::Zip, &opts(&cancel, &|_| {})).unwrap_err();
        assert!(matches!(err, ArchiveError::Encrypted), "{err:?}");
        assert!(!out.join("a.txt").exists(), "nothing was written");
    }

    /// `System32\tar.exe`, or `None` (the test is then skipped).
    #[cfg(windows)]
    fn system_tar() -> Option<PathBuf> {
        bsdtar::tar_exe()
    }

    #[cfg(windows)]
    fn run_tar(args: &[&std::ffi::OsStr]) -> bool {
        system_tar().is_some_and(|tar| {
            std::process::Command::new(tar)
                .args(args)
                .output()
                .is_ok_and(|o| o.status.success())
        })
    }

    #[cfg(windows)]
    #[test]
    fn reads_7z_made_by_windows_tar() {
        // libarchive's 7z writer (LZMA by default) and our reader must agree. ASCII names only:
        // tar.exe reads names from disk in the ANSI code page, which varies between machines.
        let sb = Sandbox::new("7z-bsdtar");
        let src = sb.0.join("src");
        fs::create_dir_all(src.join("sub")).unwrap();
        fs::write(src.join("sub").join("a.txt"), "from bsdtar").unwrap();
        let path = sb.0.join("made.7z");
        let made = run_tar(&[
            "--format".as_ref(),
            "7zip".as_ref(),
            "-cf".as_ref(),
            path.as_os_str(),
            "-C".as_ref(),
            src.as_os_str(),
            "sub".as_ref(),
        ]);
        if !made {
            return; // No tar.exe, or one without a 7z writer (Windows 10).
        }
        let cancel = AtomicBool::new(false);
        let progress = |_: ExtractProgress| {};
        let dest = sb.0.join("out");
        let summary = extract(
            &path,
            &dest,
            ArchiveKind::SevenZip,
            &opts(&cancel, &progress),
        )
        .unwrap();
        assert_eq!(summary.files, 1);
        assert_eq!(
            fs::read_to_string(dest.join("sub").join("a.txt")).unwrap(),
            "from bsdtar"
        );
    }

    /// One pax record (`LEN key=value\n`, where LEN counts the whole record).
    fn pax_record(key: &str, value: &str) -> Vec<u8> {
        let body = format!(" {key}={value}\n");
        let mut len = body.len() + 1;
        loop {
            let record = format!("{len}{body}");
            if record.len() == len {
                return record.into_bytes();
            }
            len = record.len();
        }
    }

    enum Item<'a> {
        Dir(&'a str),
        File(&'a str, &'a [u8]),
        Symlink(&'a str, &'a str),
    }

    /// A pax tar whose names are UTF-8 pax records (what tar.exe and libarchive read as Unicode).
    fn write_pax_tar(path: &Path, items: &[Item<'_>]) {
        let mut builder = tar::Builder::new(File::create(path).unwrap());
        for item in items {
            let (name, kind, body): (&str, tar::EntryType, &[u8]) = match item {
                Item::Dir(name) => (name, tar::EntryType::Directory, b""),
                Item::File(name, body) => (name, tar::EntryType::Regular, body),
                Item::Symlink(name, _) => (name, tar::EntryType::Symlink, b""),
            };
            let mut records = pax_record("path", name);
            if let Item::Symlink(_, target) = item {
                records.extend(pax_record("linkpath", target));
            }
            let mut pax = tar::Header::new_ustar();
            pax.set_entry_type(tar::EntryType::XHeader);
            pax.set_path("PaxHeader").unwrap();
            pax.set_size(records.len() as u64);
            pax.set_mode(0o644);
            pax.set_cksum();
            builder.append(&pax, &records[..]).unwrap();
            let mut header = tar::Header::new_ustar();
            header.set_entry_type(kind);
            // Placeholder; the pax path above is what readers use.
            header.set_path("placeholder").unwrap();
            header.set_size(body.len() as u64);
            header.set_mode(if kind == tar::EntryType::Directory {
                0o755
            } else {
                0o644
            });
            header.set_cksum();
            builder.append(&header, body).unwrap();
        }
        builder.into_inner().unwrap().flush().unwrap();
    }

    fn sample_pax_tar(path: &Path, extra_files: usize) {
        let bodies: Vec<(String, Vec<u8>)> = (0..extra_files)
            .map(|i| (format!("bulk/file_{i}.txt"), vec![b'x'; 10_000]))
            .collect();
        let mut items = vec![
            Item::Dir(CJK_DIR),
            Item::File(CJK_FILE, b"hello"),
            Item::File(WIDE_FILE, b"wide"),
            Item::File("../evil.txt", b"evil"),
            Item::Symlink("link", "C:/Windows"),
        ];
        items.extend(bodies.iter().map(|(n, b)| Item::File(n, b)));
        write_pax_tar(path, &items);
    }

    #[cfg(windows)]
    #[test]
    fn system_libarchive_keeps_unicode_names() {
        let Some(api) = libarchive::api() else {
            return; // Before Windows 11 23H2: no archiveint.dll.
        };
        let sb = Sandbox::new("libarchive");
        // Uncompressed on purpose: libarchive always accepts no compression, so the name handling
        // of the DLL is tested without needing an xz writer here (real xz is tested below).
        let path = sb.0.join("名前.tar.xz");
        sample_pax_tar(&path, 3);
        let listing = libarchive::list(api, ArchiveKind::TarXz, &path, 100, &fake_big5).unwrap();
        // The public entry point recognizes the uncompressed tar behind
        // the .xz suffix. Both readers must expose the same members.
        let detected = list_path(ArchiveKind::TarXz, &path, 100, &fake_big5).unwrap();
        assert!(detected.complete);
        assert!(
            detected
                .items
                .iter()
                .map(|item| (&item.path, item.is_dir, item.size))
                .eq(listing
                    .items
                    .iter()
                    .map(|item| (&item.path, item.is_dir, item.size)))
        );
        let names: Vec<&str> = listing.items.iter().map(|i| i.path.as_str()).collect();
        assert_eq!(
            names,
            [
                CJK_DIR,
                CJK_FILE,
                WIDE_FILE,
                "../evil.txt",
                "bulk/file_0.txt",
                "bulk/file_1.txt",
                "bulk/file_2.txt"
            ]
        );
        assert!(listing.complete);

        let dest = sb.0.join("out");
        let cancel = AtomicBool::new(false);
        let seen = Mutex::new(Vec::new());
        let progress = |p: ExtractProgress| seen.lock().push(p);
        let summary = libarchive::extract(
            api,
            ArchiveKind::TarXz,
            &path,
            &dest,
            &opts(&cancel, &progress),
        )
        .unwrap();
        assert_eq!(
            (summary.files, summary.dirs, summary.skipped_unsafe),
            (5, 1, 2),
            "{summary:?}"
        );
        assert_eq!(fs::read_to_string(dest.join(CJK_FILE)).unwrap(), "hello");
        assert_eq!(fs::read_to_string(dest.join(WIDE_FILE)).unwrap(), "wide");
        assert!(!dest.join("link").exists() && !sb.0.join("evil.txt").exists());
        let last = *seen.lock().last().unwrap();
        assert_eq!(last.done, last.total);

        fs::write(dest.join(WIDE_FILE), "user data").unwrap();
        let summary = extract(&path, &dest, ArchiveKind::TarXz, &opts(&cancel, &progress)).unwrap();
        assert_eq!((summary.files, summary.skipped_existing), (0, 5));
        assert_eq!(
            fs::read_to_string(dest.join(WIDE_FILE)).unwrap(),
            "user data"
        );

        // Cancel partway.
        let many = sb.0.join("many.tar.xz");
        sample_pax_tar(&many, 20);
        let cancel = AtomicBool::new(false);
        let progress = |p: ExtractProgress| {
            if p.files >= 3 {
                cancel.store(true, Ordering::Relaxed);
            }
        };
        let summary = extract(
            &many,
            &sb.0.join("partial"),
            ArchiveKind::TarXz,
            &opts(&cancel, &progress),
        )
        .unwrap();
        assert!(summary.cancelled && summary.files < 22, "{summary:?}");

        // Not a RAR: a clear error naming the format.
        let bad = sb.0.join("bad.rar");
        fs::write(&bad, b"Rar! but not really").unwrap();
        let err = list_path(ArchiveKind::Rar, &bad, 10, &fake_big5).unwrap_err();
        assert!(
            matches!(err, ArchiveError::NotSystemFormat { format: "RAR", .. }),
            "{err:?}"
        );
        assert!(err.to_string().contains("RAR"), "{err}");
    }

    #[cfg(windows)]
    #[test]
    fn system_libarchive_reads_real_xz() {
        let Some(api) = libarchive::api() else {
            return;
        };
        let sb = Sandbox::new("libarchive-xz");
        let src = sb.0.join("src");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("a.txt"), "xz data").unwrap();
        let path = sb.0.join("real.tar.xz");
        if !run_tar(&[
            "-cJf".as_ref(),
            path.as_os_str(),
            "-C".as_ref(),
            src.as_os_str(),
            "a.txt".as_ref(),
        ]) {
            return;
        }
        let listing = list_path(ArchiveKind::TarXz, &path, 10, &fake_big5).unwrap();
        assert_eq!(listing.items[0].path, "a.txt");
        let cancel = AtomicBool::new(false);
        let progress = |_: ExtractProgress| {};
        let dest = sb.0.join("out");
        libarchive::extract(
            api,
            ArchiveKind::TarXz,
            &path,
            &dest,
            &opts(&cancel, &progress),
        )
        .unwrap();
        assert_eq!(fs::read_to_string(dest.join("a.txt")).unwrap(), "xz data");
    }

    #[cfg(windows)]
    #[test]
    fn tar_exe_fallback_extracts_safely() {
        let Some(tar) = system_tar() else {
            return;
        };
        let sb = Sandbox::new("bsdtar");
        // ASCII names here: tar.exe goes through the ANSI code page (see below for the rest).
        let path = sb.0.join("名前.tar.xz");
        write_pax_tar(
            &path,
            &[
                Item::Dir("dir"),
                Item::File("dir/a.txt", b"hello"),
                Item::File("../evil.txt", b"evil"),
                Item::Symlink("link", "C:/Windows"),
                Item::File("keep.txt", b"from archive"),
            ],
        );
        let listing = bsdtar::list(&tar, ArchiveKind::TarXz, &path, 4, &fake_big5).unwrap();
        let names: Vec<&str> = listing.items.iter().map(|i| i.path.as_str()).collect();
        // The skipped link must not use one of the four preview slots.
        assert_eq!(names, ["dir", "dir/a.txt", "../evil.txt", "keep.txt"]);
        assert!(listing.complete);

        let dest = sb.0.join("out");
        fs::create_dir_all(&dest).unwrap();
        fs::write(dest.join("keep.txt"), "user data").unwrap();
        let cancel = AtomicBool::new(false);
        let seen = Mutex::new(Vec::new());
        let progress = |p: ExtractProgress| seen.lock().push(p);
        let summary = bsdtar::extract(
            &tar,
            ArchiveKind::TarXz,
            &path,
            &dest,
            &opts(&cancel, &progress),
        )
        .unwrap();
        assert_eq!(
            (
                summary.files,
                summary.skipped_existing,
                summary.skipped_unsafe
            ),
            (1, 1, 2),
            "{summary:?}"
        );
        assert_eq!(
            fs::read_to_string(dest.join("dir").join("a.txt")).unwrap(),
            "hello"
        );
        assert_eq!(
            fs::read_to_string(dest.join("keep.txt")).unwrap(),
            "user data"
        );
        assert!(!dest.join("link").exists() && !sb.0.join("evil.txt").exists());
        let last = *seen.lock().last().unwrap();
        assert!(last.total > 0 && last.done <= last.total, "{last:?}");

        // A name no ANSI code page has: tar.exe crashes (reported as a name problem), unless the
        // system code page is UTF-8, in which case the name comes out exact.
        let wide = sb.0.join("wide.tar");
        write_pax_tar(&wide, &[Item::File(WIDE_FILE, b"wide")]);
        let dest = sb.0.join("wide-out");
        match bsdtar::extract(
            &tar,
            ArchiveKind::Rar,
            &wide,
            &dest,
            &opts(&cancel, &progress),
        ) {
            Ok(summary) => {
                assert_eq!(summary.files, 1);
                assert_eq!(fs::read_to_string(dest.join(WIDE_FILE)).unwrap(), "wide");
            }
            Err(e) => assert!(matches!(e, ArchiveError::TarNames { .. }), "{e:?}"),
        }

        // Cancel partway: tar.exe is killed and the call returns.
        let many = sb.0.join("many.tar");
        sample_pax_tar_ascii(&many, 30);
        let cancel = AtomicBool::new(false);
        let progress = |p: ExtractProgress| {
            if p.files >= 3 {
                cancel.store(true, Ordering::Relaxed);
            }
        };
        let summary = bsdtar::extract(
            &tar,
            ArchiveKind::TarXz,
            &many,
            &sb.0.join("partial"),
            &opts(&cancel, &progress),
        )
        .unwrap();
        assert!(summary.cancelled && summary.files < 30, "{summary:?}");

        // Garbage: tar.exe's complaint becomes a localized "can't read" error.
        let bad = sb.0.join("bad.rar");
        fs::write(&bad, b"not a rar").unwrap();
        let err = bsdtar::list(&tar, ArchiveKind::Rar, &bad, 10, &fake_big5).unwrap_err();
        assert!(
            matches!(err, ArchiveError::SystemUnsupported { format: "RAR", .. }),
            "{err:?}"
        );
    }

    #[cfg(windows)]
    fn sample_pax_tar_ascii(path: &Path, files: usize) {
        let bodies: Vec<(String, Vec<u8>)> = (0..files)
            .map(|i| (format!("bulk/file_{i}.txt"), vec![b'x'; 10_000]))
            .collect();
        let items: Vec<Item<'_>> = bodies.iter().map(|(n, b)| Item::File(n, b)).collect();
        write_pax_tar(path, &items);
    }

    #[test]
    fn precompressed_extensions_are_stored() {
        assert!(is_precompressed("photos/IMG_1.JPG"));
        assert!(is_precompressed("a.b.mp4"));
        assert!(is_precompressed("report.docx"));
        assert!(!is_precompressed("notes.txt"));
        assert!(!is_precompressed("doc.pdf"));
        assert!(!is_precompressed("jpg"));
    }

    #[test]
    fn sample_decides_between_stored_and_deflate() {
        // A xorshift stream does not compress; repeated text does.
        let mut x = 0x2545_F491_4F6C_DD1Du64;
        let noise: Vec<u8> = (0..SAMPLE_LEN)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x.to_le_bytes()[0]
            })
            .collect();
        assert!(!compresses_well(&noise));
        let text = "the quick brown fox jumps over the lazy dog
"
        .repeat(2000);
        assert!(compresses_well(&text.as_bytes()[..SAMPLE_LEN]));
    }
}
