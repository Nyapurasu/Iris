//! Publish one whole file on the target volume without replacing an existing target.

use std::fs::{self, File};
use std::io;
use std::os::windows::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::os::windows::io::AsRawHandle as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{
    DELETE, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_READONLY,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_FLAGS_AND_ATTRIBUTES, FILE_GENERIC_WRITE, FILE_ID_INFO,
    FILE_READ_ATTRIBUTES, FILE_RENAME_INFO, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    FileIdInfo, FileRenameInfo, GetFileInformationByHandleEx, SetFileAttributesW,
    SetFileInformationByHandle,
};
use windows::core::HSTRING;

use crate::types::OpProgress;

/// Volume serial and file ID. Comparing paths or sizes cannot establish that a copy committed.
pub fn file_identity(path: &Path) -> io::Result<[u8; 24]> {
    let file = File::options()
        .access_mode(FILE_READ_ATTRIBUTES.0)
        .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE).0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)?;
    super::check_plain(&file.metadata()?, false)?;
    identity(&file)
}

pub(super) fn identity(file: &File) -> io::Result<[u8; 24]> {
    let mut info = FILE_ID_INFO::default();
    // SAFETY: the file is open and info is a writable buffer of the requested type.
    unsafe {
        GetFileInformationByHandleEx(
            HANDLE(file.as_raw_handle()),
            FileIdInfo,
            (&raw mut info).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    }?;
    let mut identity = [0; 24];
    identity[..8].copy_from_slice(&info.VolumeSerialNumber.to_le_bytes());
    identity[8..].copy_from_slice(&info.FileId.Identifier);
    Ok(identity)
}

/// Stage and flush a copy, then let the caller record its identity before the atomic publish.
pub fn stage_new_copy(
    source: &Path,
    target: &Path,
    progress: &OpProgress,
    before_publish: impl FnOnce(&Path, [u8; 24]) -> io::Result<()>,
) -> io::Result<()> {
    let parent = target
        .parent()
        .ok_or_else(|| io::Error::other("missing copy destination"))?;
    let (Some(source_parent), true, true) =
        (source.parent(), source.is_absolute(), target.is_absolute())
    else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid file paths",
        ));
    };
    let _source_path = super::guard_directories(source_parent)?;
    let _target_path = super::guard_directories(parent)?;
    let input = super::guard(source, false)?;
    let stage = tempfile::Builder::new()
        .prefix(".arke-write-")
        .tempdir_in(parent)?;
    let _stage_path = super::guard(stage.path(), true)?;
    let directory = HSTRING::from(stage.path().as_os_str());
    // SAFETY: the path is NUL-terminated and belongs to this staging operation.
    unsafe { SetFileAttributesW(&directory, FILE_ATTRIBUTE_HIDDEN) }?;
    let file = stage.path().join("file");
    let _cleanup = RemoveStaged(file.clone());
    let source = iris_core::path::verbatim(source);
    let staged = iris_core::path::verbatim(&file);
    super::super::fast_copy::copy_for_plugin(&source, &staged, input.metadata()?.len(), progress)?;
    let output = flush_staged(&file)?;
    before_publish(&file, identity(&output)?)?;
    if progress.cancel.load(Ordering::Acquire) {
        return Err(io::ErrorKind::Interrupted.into());
    }
    publish(&output, target)
}

pub(super) fn publish(file: &File, target: &Path) -> io::Result<()> {
    let name = iris_core::wide(target.as_os_str());
    let name_bytes = name.len() * size_of::<u16>();
    let size = size_of::<FILE_RENAME_INFO>() + name_bytes;
    let size_u32 = u32::try_from(size).map_err(io::Error::other)?;
    let mut storage = vec![0_usize; size.div_ceil(size_of::<usize>())];
    // SAFETY: storage owns at least size initialized bytes and remains alive through the call.
    let info = unsafe { std::slice::from_raw_parts_mut(storage.as_mut_ptr().cast::<u8>(), size) };
    let length = std::mem::offset_of!(FILE_RENAME_INFO, FileNameLength);
    let name_start = std::mem::offset_of!(FILE_RENAME_INFO, FileName);
    let name_len = u32::try_from(name_bytes - size_of::<u16>()).map_err(io::Error::other)?;
    info[length..length + size_of::<u32>()].copy_from_slice(&name_len.to_le_bytes());
    for (part, unit) in info[name_start..name_start + name_bytes]
        .as_chunks_mut::<2>()
        .0
        .iter_mut()
        .zip(name)
    {
        part.copy_from_slice(&unit.to_le_bytes());
    }
    // SAFETY: storage is aligned and holds the header and name.
    // RootDirectory is null for an absolute path. ReplaceIfExists stays false. The source
    // handle pins the exact staged file across recording and publishing.
    unsafe {
        SetFileInformationByHandle(
            HANDLE(file.as_raw_handle()),
            FileRenameInfo,
            info.as_ptr().cast(),
            size_u32,
        )?;
    }
    Ok(())
}

struct RemoveStaged(PathBuf);

impl Drop for RemoveStaged {
    fn drop(&mut self) {
        if let Ok(metadata) = fs::symlink_metadata(&self.0) {
            let _ = make_writable(&self.0, metadata.file_attributes());
            let _ = fs::remove_file(&self.0);
        }
    }
}

fn flush_staged(path: &Path) -> io::Result<File> {
    let attributes = fs::metadata(path)?.file_attributes();
    make_writable(path, attributes)?;
    let flushed = File::options()
        .access_mode((FILE_GENERIC_WRITE | DELETE | FILE_READ_ATTRIBUTES).0)
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)
        .and_then(|file| {
            super::check_plain(&file.metadata()?, false)?;
            file.sync_all()?;
            Ok(file)
        });
    if attributes & FILE_ATTRIBUTE_READONLY.0 != 0 {
        set_attributes(path, attributes)?;
    }
    flushed
}

fn make_writable(path: &Path, attributes: u32) -> io::Result<()> {
    if attributes & FILE_ATTRIBUTE_READONLY.0 != 0 {
        let writable = attributes & !FILE_ATTRIBUTE_READONLY.0;
        set_attributes(
            path,
            if writable == 0 {
                FILE_ATTRIBUTE_NORMAL.0
            } else {
                writable
            },
        )?;
    }
    Ok(())
}

pub(super) fn set_attributes(path: &Path, attributes: u32) -> io::Result<()> {
    let name = HSTRING::from(path.as_os_str());
    // SAFETY: name is NUL-terminated and the attributes come from the same staged file.
    unsafe { SetFileAttributesW(&name, FILE_FLAGS_AND_ATTRIBUTES(attributes)) }?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_copy_publishes_only_the_recorded_file_and_never_clobbers() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.txt");
        let target = dir.path().join("out.txt");
        let progress = OpProgress::default();
        fs::write(&source, "approved").unwrap();
        let cancelled = stage_new_copy(&source, &target, &progress, |path, identity| {
            assert_eq!(file_identity(path).unwrap(), identity);
            assert!(!target.exists());
            Err(io::ErrorKind::Interrupted.into())
        });
        assert_eq!(cancelled.unwrap_err().kind(), io::ErrorKind::Interrupted);
        assert!(!target.exists());
        let mut staged_id = None;
        stage_new_copy(&source, &target, &progress, |_, identity| {
            staged_id = Some(identity);
            Ok(())
        })
        .unwrap();
        assert_eq!(Some(file_identity(&target).unwrap()), staged_id);
        fs::write(&source, "other").unwrap();
        assert!(stage_new_copy(&source, &target, &progress, |_, _| Ok(())).is_err());
        assert_eq!(fs::read_to_string(&target).unwrap(), "approved");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }
}
