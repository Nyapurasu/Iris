use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::hash::BuildHasher;
use std::io::{self, BufReader};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use super::{commit_update, is_reparse_point, zip_name};
use iris_core::archive::{ArchiveError, ArchiveKind, archive_kind, safe_relative_path};

fn normalized(name: &str) -> String {
    name.replace('\\', "/")
        .split('/')
        .filter(|s| !s.is_empty() && *s != ".")
        .collect::<Vec<_>>()
        .join("/")
}

fn invalid(message: &str) -> ArchiveError {
    ArchiveError::Component {
        message: message.to_owned(),
        unsupported: false,
    }
}

struct Moves {
    replacements: HashMap<String, String>,
}
impl Moves {
    fn plan(
        names: impl Iterator<Item = (String, bool)>,
        roots: &HashSet<String, impl BuildHasher>,
        dest: &str,
    ) -> Result<Self, ArchiveError> {
        let mut all = HashSet::new();
        let mut dirs = HashSet::new();
        for (name, dir) in names {
            let name = normalized(&name);
            for (i, _) in name.match_indices('/') {
                dirs.insert(name[..i].to_lowercase());
            }
            if dir {
                dirs.insert(name.to_lowercase());
            }
            all.insert(name.to_lowercase());
        }
        all.extend(dirs.iter().cloned());
        let lower = dest.to_lowercase();
        if !dest.is_empty() && !dirs.contains(&lower) {
            return Err(invalid("Destination folder has changed"));
        }
        let mut replacements = HashMap::new();
        for root in roots {
            let key = root.to_lowercase();
            if !all.contains(&key)
                || safe_relative_path(root.as_bytes(), &|_| String::new()).is_none()
            {
                return Err(invalid("Source has changed"));
            }
            if key == lower || lower.starts_with(&format!("{key}/")) {
                return Err(invalid("Cannot move a folder into itself"));
            }
            let (parent, name) = root.rsplit_once('/').unwrap_or(("", root));
            if parent == dest {
                continue;
            }
            let target = if dest.is_empty() {
                name.to_owned()
            } else {
                format!("{dest}/{name}")
            };
            if !all.insert(target.to_lowercase()) {
                return Err(ArchiveError::Exists {
                    path: PathBuf::from(target),
                });
            }
            replacements.insert(root.clone(), target);
        }
        Ok(Self { replacements })
    }
    fn renamed(&self, name: &str) -> Option<String> {
        let path = normalized(name);
        for end in path
            .match_indices('/')
            .map(|(i, _)| i)
            .chain(std::iter::once(path.len()))
        {
            if let Some(target) = self.replacements.get(&path[..end]) {
                return Some(format!("{target}{}", &path[end..]));
            }
        }
        None
    }
}

/// Move selected roots into another folder of the same ZIP or 7z archive.
#[expect(
    clippy::too_many_lines,
    reason = "keeps the archive preflight and rewrite together"
)]
pub fn move_members(
    path: &Path,
    kind: ArchiveKind,
    roots: &HashSet<String, impl BuildHasher>,
    dest: &str,
    cancel: &AtomicBool,
    decode: &dyn Fn(&[u8]) -> String,
) -> Result<(), ArchiveError> {
    let failure = |source| ArchiveError::Write {
        path: path.to_owned(),
        source,
    };
    let canonical = path.canonicalize().map_err(failure)?;
    let path = canonical.as_path();
    let original = File::open(path).map_err(failure)?;
    original.try_lock().map_err(|e| failure(e.into()))?;
    let mut source = BufReader::new(original);
    let mut temp = tempfile::NamedTempFile::new_in(
        path.parent()
            .ok_or_else(|| invalid("Missing archive folder"))?,
    )
    .map_err(failure)?;
    match kind {
        ArchiveKind::Zip => {
            let zip_error = |source: zip::result::ZipError| ArchiveError::Zip {
                source: Box::new(source),
            };
            let mut archive = zip::ZipArchive::new(&mut source).map_err(zip_error)?;
            let mut names = Vec::with_capacity(archive.len());
            for i in 0..archive.len() {
                let e = archive.by_index_data(i).map_err(zip_error)?;
                if e.encrypted() {
                    return Err(invalid("This encrypted archive is read-only"));
                }
                names.push((zip_name(e.name_raw(), &e, decode), e.is_dir()));
            }
            let moves = Moves::plan(names.iter().cloned(), roots, dest)?;
            if moves.replacements.is_empty() {
                return Ok(());
            }
            let mut writer = zip::ZipWriter::new(temp.as_file_mut());
            writer
                .set_raw_comment(archive.comment().into())
                .map_err(zip_error)?;
            for (i, (name, dir)) in names.into_iter().enumerate() {
                if cancel.load(Ordering::Relaxed) {
                    return Ok(());
                }
                let entry = archive.by_index_raw(i).map_err(zip_error)?;
                if let Some(mut target) = moves.renamed(&name) {
                    if dir {
                        target.push('/');
                    }
                    writer
                        .raw_copy_file_rename(entry, target)
                        .map_err(zip_error)?;
                } else {
                    writer.raw_copy_file(entry).map_err(zip_error)?;
                }
            }
            writer.finish().map_err(zip_error)?;
        }
        ArchiveKind::SevenZip => {
            let seven_error = |source: sevenz_rust2::Error| ArchiveError::CorruptSevenZip {
                source: Box::new(source),
            };
            let archive =
                sevenz_rust2::Archive::read(&mut source, &sevenz_rust2::Password::empty())
                    .map_err(seven_error)?;
            if (0..archive.files.len()).any(|i| archive.is_file_encrypted(i)) {
                return Err(invalid("This encrypted archive is read-only"));
            }
            let moves = Moves::plan(
                archive
                    .files
                    .iter()
                    .map(|e| (e.name.clone(), e.is_directory)),
                roots,
                dest,
            )?;
            if moves.replacements.is_empty() {
                return Ok(());
            }
            let mut writer =
                sevenz_rust2::ArchiveWriter::new(temp.as_file_mut()).map_err(seven_error)?;
            for ix in 0..archive.blocks.len() {
                if cancel.load(Ordering::Relaxed) {
                    return Ok(());
                }
                writer
                    .push_raw_block(&archive, ix, &mut source, |e| {
                        moves.renamed(&e.name).unwrap_or_else(|| e.name.clone())
                    })
                    .map_err(seven_error)?;
            }
            for mut empty in archive.files.into_iter().filter(|e| !e.has_stream) {
                if let Some(name) = moves.renamed(&empty.name) {
                    empty.name = name;
                }
                writer
                    .push_archive_entry(empty, None::<File>)
                    .map_err(seven_error)?;
            }
            writer.finish().map_err(failure)?;
        }
        _ => return Err(invalid("This format is read-only")),
    }
    if cancel.load(Ordering::Relaxed) {
        return Ok(());
    }
    commit_update(temp, path)
}

/// Replaces exactly one file if the archive still matches the snapshot it was opened from.
pub fn replace_member(
    path: &Path,
    edited: &Path,
    member: &str,
    expected: (u64, std::time::SystemTime),
    cancel: &AtomicBool,
    decode: &dyn Fn(&[u8]) -> String,
) -> Result<(), ArchiveError> {
    let write_error = |source| ArchiveError::Write {
        path: edited.to_owned(),
        source,
    };
    let meta = fs::symlink_metadata(edited).map_err(write_error)?;
    if !meta.is_file() || meta.file_type().is_symlink() || is_reparse_point(&meta) {
        return Err(invalid("The edited file is unavailable"));
    }
    let mut edit = File::open(edited).map_err(write_error)?;
    edit.try_lock().map_err(|e| write_error(e.into()))?;
    let wanted = normalized(member);
    if safe_relative_path(wanted.as_bytes(), decode).is_none() {
        return Err(invalid("Invalid archive member path"));
    }
    rewrite(
        path,
        expected,
        Rewrite::Replace(&wanted, &mut edit),
        cancel,
        decode,
    )
}

/// Deletes the selected files or entire directory trees, preserving the other entries.
pub fn delete_members(
    path: &Path,
    roots: &HashSet<String, impl BuildHasher>,
    expected: (u64, std::time::SystemTime),
    cancel: &AtomicBool,
    decode: &dyn Fn(&[u8]) -> String,
) -> Result<(), ArchiveError> {
    let roots: HashSet<_> = roots.iter().map(|name| normalized(name)).collect();
    if roots.is_empty()
        || roots
            .iter()
            .any(|name| safe_relative_path(name.as_bytes(), decode).is_none())
    {
        return Err(invalid("Invalid selection"));
    }
    rewrite(path, expected, Rewrite::Delete(&roots), cancel, decode)
}

enum Rewrite<'a> {
    Replace(&'a str, &'a mut File),
    Delete(&'a HashSet<String>),
}

impl Rewrite<'_> {
    fn affected(&self, names: Vec<(String, bool)>) -> Result<HashSet<usize>, ArchiveError> {
        match self {
            Self::Replace(wanted, _) => {
                Ok(HashSet::from([target_index(names.into_iter(), wanted)?]))
            }
            Self::Delete(roots) => {
                let mut removed = HashSet::new();
                let mut found = HashSet::new();
                for (index, (name, _)) in names.into_iter().enumerate() {
                    let name = normalized(&name);
                    let prefixes = name.match_indices('/').map(|(end, _)| &name[..end]);
                    for prefix in prefixes.chain(std::iter::once(name.as_str())) {
                        if let Some(root) = roots.get(prefix) {
                            found.insert(root.as_str());
                            removed.insert(index);
                        }
                    }
                }
                if found.len() != roots.len() {
                    return Err(invalid("Some selected members have changed"));
                }
                Ok(removed)
            }
        }
    }
}

fn rewrite(
    path: &Path,
    expected: (u64, std::time::SystemTime),
    edit: Rewrite<'_>,
    cancel: &AtomicBool,
    decode: &dyn Fn(&[u8]) -> String,
) -> Result<(), ArchiveError> {
    let write_error = |source| ArchiveError::Write {
        path: path.to_owned(),
        source,
    };
    let path = path.canonicalize().map_err(write_error)?;
    let mut source = File::open(&path).map_err(write_error)?;
    source.try_lock().map_err(|e| write_error(e.into()))?;
    let unchanged =
        |m: fs::Metadata| m.len() == expected.0 && m.modified().ok() == Some(expected.1);
    if !unchanged(source.metadata().map_err(write_error)?) {
        return Err(invalid("The archive changed"));
    }
    let mut temp = tempfile::NamedTempFile::new_in(
        path.parent()
            .ok_or_else(|| invalid("Missing archive folder"))?,
    )
    .map_err(write_error)?;
    let kind = archive_kind(&path.file_name().unwrap_or_default().to_string_lossy());
    if kind == Some(ArchiveKind::Zip)
        && super::open_volumes(&path, super::volumes::Volumes::zip(&path, &mut source))?.is_some()
    {
        return Err(invalid("Split archives are read-only"));
    }
    let mut source = BufReader::new(source);
    match kind {
        Some(ArchiveKind::Zip) => {
            rewrite_zip(&mut source, temp.as_file_mut(), edit, cancel, decode)?;
        }
        Some(ArchiveKind::SevenZip) => rewrite_7z(&mut source, temp.as_file_mut(), edit, cancel)?,
        _ => return Err(invalid("This format is read-only")),
    }
    if cancel.load(Ordering::Relaxed) {
        return Ok(());
    }
    if !unchanged(fs::metadata(&path).map_err(write_error)?) {
        return Err(invalid("The archive changed"));
    }
    commit_update(temp, &path)
}

fn target_index(
    names: impl Iterator<Item = (String, bool)>,
    wanted: &str,
) -> Result<usize, ArchiveError> {
    let mut exact = None;
    for (index, (name, is_dir)) in names.enumerate() {
        let name = normalized(&name);
        if name.eq_ignore_ascii_case(wanted)
            && (is_dir || name != wanted || exact.replace(index).is_some())
        {
            return Err(invalid("The edited file has an ambiguous archive path"));
        }
    }
    exact.ok_or_else(|| invalid("The edited file is no longer in the archive"))
}

fn rewrite_zip(
    source: &mut BufReader<File>,
    output: &mut File,
    mut edit: Rewrite<'_>,
    cancel: &AtomicBool,
    decode: &dyn Fn(&[u8]) -> String,
) -> Result<(), ArchiveError> {
    let zip_error = |source: zip::result::ZipError| ArchiveError::Zip {
        source: Box::new(source),
    };
    let mut archive = zip::ZipArchive::new(source).map_err(zip_error)?;
    let mut names = Vec::with_capacity(archive.len());
    for index in 0..archive.len() {
        let entry = archive.by_index_data(index).map_err(zip_error)?;
        if entry.encrypted() {
            return Err(invalid("This encrypted archive is read-only"));
        }
        names.push((zip_name(entry.name_raw(), &entry, decode), entry.is_dir()));
    }
    let changed = edit.affected(names)?;
    let mut writer = zip::ZipWriter::new(output);
    writer
        .set_raw_comment(archive.comment().into())
        .map_err(zip_error)?;
    for index in 0..archive.len() {
        if cancel.load(Ordering::Relaxed) {
            return Ok(());
        }
        let entry = archive.by_index_raw(index).map_err(zip_error)?;
        if changed.contains(&index) {
            let Rewrite::Replace(wanted, edit) = &mut edit else {
                continue;
            };
            let mut options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated)
                .large_file(
                    edit.metadata()
                        .map_err(|source| zip_error(source.into()))?
                        .len()
                        >= u64::from(u32::MAX),
                );
            if let Some(mode) = entry.unix_mode() {
                options = options.unix_permissions(mode);
            }
            writer.start_file(*wanted, options).map_err(zip_error)?;
            io::copy(*edit, &mut writer).map_err(|source| zip_error(source.into()))?;
        } else {
            writer.raw_copy_file(entry).map_err(zip_error)?;
        }
    }
    writer.finish().map_err(zip_error)?;
    Ok(())
}

fn rewrite_7z(
    source: &mut BufReader<File>,
    output: &mut File,
    mut edit: Rewrite<'_>,
    cancel: &AtomicBool,
) -> Result<(), ArchiveError> {
    let seven_error = |source: sevenz_rust2::Error| ArchiveError::CorruptSevenZip {
        source: Box::new(source),
    };
    let password = sevenz_rust2::Password::empty();
    let archive = sevenz_rust2::Archive::read(source, &password).map_err(seven_error)?;
    if (0..archive.files.len()).any(|index| archive.is_file_encrypted(index)) {
        return Err(invalid("This encrypted archive is read-only"));
    }
    let changed = edit.affected(
        archive
            .files
            .iter()
            .map(|entry| (entry.name.clone(), entry.is_directory))
            .collect(),
    )?;
    let blocks: HashSet<_> = changed
        .iter()
        .filter(|&&index| archive.files[index].has_stream)
        .filter_map(|&index| archive.stream_map.file_block_index[index])
        .collect();
    let mut writer = sevenz_rust2::ArchiveWriter::new(output).map_err(seven_error)?;
    for index in 0..archive.blocks.len() {
        if cancel.load(Ordering::Relaxed) {
            return Ok(());
        }
        if blocks.contains(&index) {
            let mut next_index = archive.stream_map.block_first_file_index[index];
            let decoder = sevenz_rust2::BlockDecoder::new(1, index, &archive, &password, source);
            decoder
                .for_each_entries(&mut |entry, reader| {
                    if cancel.load(Ordering::Relaxed) {
                        return Ok(false);
                    }
                    let index = next_index;
                    next_index += 1;
                    if !entry.has_stream {
                        return Ok(true);
                    }
                    if changed.contains(&index) {
                        if let Rewrite::Replace(_, file) = &mut edit {
                            writer.push_archive_entry(entry.clone(), Some(&mut **file))?;
                        }
                    } else {
                        writer.push_archive_entry(entry.clone(), Some(reader))?;
                    }
                    Ok(true)
                })
                .map_err(seven_error)?;
        } else {
            writer
                .push_raw_block(&archive, index, source, |entry| entry.name.clone())
                .map_err(seven_error)?;
        }
    }
    for (index, entry) in archive.files.into_iter().enumerate() {
        if !entry.has_stream {
            if changed.contains(&index) {
                if let Rewrite::Replace(_, file) = &mut edit {
                    writer
                        .push_archive_entry(entry, Some(&mut **file))
                        .map_err(seven_error)?;
                }
            } else {
                writer
                    .push_archive_entry(entry, None::<File>)
                    .map_err(seven_error)?;
            }
        }
    }
    writer.finish().map_err(|source| ArchiveError::Write {
        path: PathBuf::new(),
        source,
    })?;
    Ok(())
}
