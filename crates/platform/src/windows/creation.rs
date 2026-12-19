//! Identity checks for undoing a newly created object.
use crate::types::{CreationStamp, RemovalSnapshot};
use std::fs::File;
use std::io::{self, Write as _};
use std::os::windows::fs::OpenOptionsExt as _;
use std::os::windows::io::AsRawHandle as _;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, GetFileInformationByHandle,
};

pub(super) fn stamp(file: &File) -> Option<CreationStamp> {
    let (stamp, reparse) = metadata_stamp(file)?;
    (!reparse).then_some(stamp)
}

fn metadata_stamp(file: &File) -> Option<(CreationStamp, bool)> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file owns the handle and info is writable for the duration of this call.
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &raw mut info) }.ok()?;
    let pair = |high: u32, low: u32| (u64::from(high) << 32) | u64::from(low);
    let index = pair(info.nFileIndexHigh, info.nFileIndexLow);
    if index == 0 {
        return None;
    }
    let created = info.ftCreationTime;
    let written = info.ftLastWriteTime;
    let stamp = CreationStamp {
        identity: (info.dwVolumeSerialNumber, index),
        times: (
            pair(created.dwHighDateTime, created.dwLowDateTime),
            pair(written.dwHighDateTime, written.dwLowDateTime),
        ),
        length: pair(info.nFileSizeHigh, info.nFileSizeLow),
        folder: info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0,
    };
    Some((
        stamp,
        info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0,
    ))
}

/// Identify the selected entry across a Shell confirmation. Placeholders
/// are allowed here: inspect the reparse point itself without reading data.
/// Never use this for recursive undo, where links must stop traversal.
pub fn shell_identity(path: &Path) -> Option<(u32, u64)> {
    let file = File::options()
        .access_mode(FILE_READ_ATTRIBUTES.0)
        .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE).0)
        .custom_flags((FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS).0)
        .open(iris_core::path::verbatim(path))
        .ok()?;
    Some(metadata_stamp(&file)?.0.identity)
}

pub(super) fn snapshot(path: &Path) -> Option<CreationStamp> {
    let file = File::options()
        .access_mode(FILE_READ_ATTRIBUTES.0)
        .share_mode((FILE_SHARE_READ | FILE_SHARE_DELETE).0)
        .custom_flags((FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS).0)
        .open(iris_core::path::verbatim(path))
        .ok()?;
    stamp(&file)
}

/// Bind a stamp from the original handle to the path actually published.
/// For New Folder, the expected number of children is always zero.
pub fn single(path: &Path, stamp: CreationStamp) -> Arc<RemovalSnapshot> {
    let mut proof = RemovalSnapshot::default();
    proof
        .items
        .insert(iris_core::path::verbatim(path), (stamp, 0));
    Arc::new(proof)
}

/// Collect metadata on the operation worker, never on the UI thread. Never
/// traverse a junction, a symbolic link, or a directory we cannot identify.
pub fn capture(paths: &[PathBuf]) -> Option<Arc<RemovalSnapshot>> {
    let mut proof = RemovalSnapshot::default();
    if paths.is_empty() {
        return None;
    }
    for path in paths {
        if !path.is_absolute() || iris_core::remote::is_remote(path) {
            return None;
        }
        visit(path, |item, stamp, count| {
            proof.items.insert(item, (stamp, count)).is_none()
        })?;
    }
    Some(Arc::new(proof))
}

// Checking the child count as well as the identity of every entry catches
// additions, missing children, and replacements even if timestamps are restored.
fn visit(root: &Path, mut check: impl FnMut(PathBuf, CreationStamp, usize) -> bool) -> Option<()> {
    let mut stack = vec![iris_core::path::verbatim(root)];
    while let Some(path) = stack.pop() {
        let stamp = snapshot(&path)?;
        let before = stack.len();
        if stamp.folder {
            for child in std::fs::read_dir(&path).ok()? {
                stack.push(child.ok()?.path());
            }
            if snapshot(&path)? != stamp {
                return None;
            }
        }
        if !check(path, stamp, stack.len() - before) {
            return None;
        }
    }
    Some(())
}

/// Check a complete root before starting the batch and again in PreDeleteItem.
pub fn unchanged(path: &Path, expected: &RemovalSnapshot) -> bool {
    visit(path, |item, stamp, count| {
        expected.items.get(&item) == Some(&(stamp, count))
    })
    .is_some()
}

/// Exclusively create and fill a file. A failed write is rolled back on
/// the original handle, never by reopening or deleting a potentially reused path.
pub fn write_new(
    path: &Path,
    write: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<crate::types::CreatedFile> {
    use windows::Win32::Storage::FileSystem::{
        DELETE, FILE_DISPOSITION_INFO, FILE_GENERIC_WRITE, FileDispositionInfo,
        SetFileInformationByHandle,
    };
    let mut file = File::options()
        .write(true)
        .access_mode((FILE_GENERIC_WRITE | DELETE).0)
        .share_mode(FILE_SHARE_READ.0)
        .create_new(true)
        .open(iris_core::path::verbatim(path))?;
    if let Err(error) = write(&mut file).and_then(|()| file.flush()) {
        let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
        // SAFETY: the exclusive handle is live, and disposition has the requested layout.
        if let Err(cleanup) = unsafe {
            SetFileInformationByHandle(
                HANDLE(file.as_raw_handle()),
                FileDispositionInfo,
                (&raw const disposition).cast(),
                size_of::<FILE_DISPOSITION_INFO>() as u32,
            )
        } {
            log::warn!(
                "could not discard incomplete file {}: {cleanup}",
                path.display()
            );
        }
        // A writer error is never a collision at the destination.
        return Err(if error.kind() == io::ErrorKind::AlreadyExists {
            io::Error::other(error)
        } else {
            error
        });
    }
    // Windows may finalize the last-write time only after the handle closes.
    let before = stamp(&file);
    drop(file);
    let stamp = before.and_then(|original| {
        snapshot(path).filter(|after| {
            !after.folder && after.identity == original.identity && after.length == original.length
        })
    });
    Ok(crate::types::CreatedFile {
        path: path.to_owned(),
        stamp,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copied_tree_and_batch_detect_new_changed_and_replaced_entries() {
        let root = tempfile::tempdir().unwrap();
        let first = root.path().join("first");
        let folder = root.path().join("folder");
        std::fs::create_dir_all(folder.join("nested")).unwrap();
        let second = folder.join("nested/second");
        std::fs::write(&first, b"one").unwrap();
        std::fs::write(&second, b"two").unwrap();
        let paths = [first.clone(), folder.clone()];
        let proof = capture(&paths).unwrap();
        assert!(paths.iter().all(|p| unchanged(p, &proof)));
        std::fs::write(&second, b"edited").unwrap();
        assert!(!unchanged(&folder, &proof));
        let proof = capture(&paths).unwrap();
        std::fs::write(folder.join("nested/new"), b"new").unwrap();
        assert!(!unchanged(&folder, &proof));
        std::fs::rename(&first, root.path().join("away")).unwrap();
        std::fs::write(&first, b"one").unwrap();
        assert!(!unchanged(&first, &proof));
        assert!(capture(&[root.path().join("missing")]).is_none());
    }

    #[test]
    fn partial_writer_discards_only_the_file_it_opened() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("template.txt");
        let failed = write_new(&path, |file| {
            file.write_all(b"partial")?;
            Err(io::ErrorKind::StorageFull.into())
        });
        assert!(matches!(failed, Err(e) if e.kind()==io::ErrorKind::StorageFull));
        assert!(!path.exists());
        std::fs::write(&path, "keep").unwrap();
        assert!(
            matches!(write_new(&path, |_| Ok(())), Err(e) if e.kind()==io::ErrorKind::AlreadyExists)
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"keep");
    }
}
