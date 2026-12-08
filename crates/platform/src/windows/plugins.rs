//! Windows loading and child-window operations for the optional plugin host.

mod process;
mod staged_copy;
mod transform;

pub use process::{PluginJob, constrain_helper, remove_profile, spawn_plugin};
pub use staged_copy::{file_identity, stage_new_copy};
pub use transform::{TransformDestination, TransformInput, TransformOutput};

use std::fs;
use std::io;
use std::num::NonZeroIsize;
use std::os::windows::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::Path;

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_SHARE_READ, FILE_SHARE_WRITE,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    GetClientRect, GetParent, GetWindowThreadProcessId, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetWindowPos,
};

use crate::types::WindowRef;

/// Verifies that the package entry is an ordinary file or directory.
pub fn plain(path: &Path, directory: bool) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    check_plain(&metadata, directory)
}

fn check_plain(metadata: &fs::Metadata, directory: bool) -> io::Result<()> {
    if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
        || (directory && !metadata.is_dir())
        || (!directory && !metadata.is_file())
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected a regular file or directory without a reparse point",
        ));
    }
    Ok(())
}

/// Guard the path used by CreateProcess against writes, reparse points and renames.
pub struct ImageGuard {
    path: std::path::PathBuf,
    _image: fs::File,
    _manifest: fs::File,
    _ancestors: Vec<fs::File>,
}

/// Opens both verified files and pins their directory chain for a guarded launch.
pub fn guard_image(path: &Path, manifest: &Path) -> io::Result<ImageGuard> {
    let directory = path
        .parent()
        .filter(|dir| path.is_absolute() && manifest.parent() == Some(*dir))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid image paths"))?;
    let ancestors = guard_directories(directory)?;
    Ok(ImageGuard {
        path: path.to_owned(),
        _image: guard(path, false)?,
        _manifest: guard(manifest, false)?,
        _ancestors: ancestors,
    })
}

fn guard(path: &Path, directory: bool) -> io::Result<fs::File> {
    let share = if directory {
        FILE_SHARE_READ | FILE_SHARE_WRITE
    } else {
        FILE_SHARE_READ
    };
    let file = fs::File::options()
        .read(true)
        .share_mode(share.0)
        .custom_flags(if directory {
            (FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS).0
        } else {
            FILE_FLAG_OPEN_REPARSE_POINT.0
        })
        .open(path)?;
    check_plain(&file.metadata()?, directory)?;
    Ok(file)
}

/// Prevent a live staging directory from being renamed by another cache worker.
pub fn pin_directory(path: &Path) -> io::Result<fs::File> {
    guard(path, true)
}

/// Exclusive, crash-releasing ownership of a file operation receipt.
pub fn claim_receipt(path: &Path) -> io::Result<fs::File> {
    use windows::Win32::Storage::FileSystem::FILE_FLAG_DELETE_ON_CLOSE;
    let file = fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .custom_flags((FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_DELETE_ON_CLOSE).0)
        .open(path)?;
    check_plain(&file.metadata()?, false)?;
    Ok(file)
}

/// Whether a receipt claim failed because another writer still holds it.
pub fn receipt_is_claimed(error: &io::Error) -> bool {
    error.raw_os_error()
        == Some(
            windows::Win32::Foundation::ERROR_SHARING_VIOLATION
                .0
                .cast_signed(),
        )
}

fn guard_directories(directory: &Path) -> io::Result<Vec<fs::File>> {
    let parents: Vec<_> = directory.ancestors().filter(|p| p.has_root()).collect();
    parents
        .into_iter()
        .rev()
        .map(|path| guard(path, true))
        .collect()
}

/// Locks short cache and ACL updates without holding a catalog lock at runtime.
pub fn lock_cache(path: &Path) -> io::Result<fs::File> {
    let file = fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE).0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)?;
    check_plain(&file.metadata()?, false)?;
    file.lock()?;
    Ok(file)
}

/// Serialize changes to the plugin catalog across Iris instances.
pub fn lock_packages(path: &Path) -> io::Result<fs::File> {
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid package lock",
        ));
    }
    Ok(file)
}

/// Whether a proposed preview parent belongs to the calling UI thread.
pub fn on_ui_thread(parent: NonZeroIsize) -> bool {
    let parent = HWND(parent.get() as _);
    // SAFETY: a stale HWND returns zero. No output pointer is used.
    let owner = unsafe { GetWindowThreadProcessId(parent, None) };
    // SAFETY: the thread query takes no parameters.
    owner == unsafe { GetCurrentThreadId() }
}

/// Fits a preview child to the container without activating either window.
pub fn fit_preview(parent: NonZeroIsize, child: WindowRef) -> bool {
    let (parent, child) = (HWND(parent.get() as _), HWND(child.raw() as _));
    // SAFETY: stale handles do not match the expected relationship.
    if unsafe { GetParent(child) }.ok() != Some(parent) {
        return false;
    }
    let mut rect = RECT::default();
    // SAFETY: rect is writable for the duration of this call.
    if unsafe { GetClientRect(parent, &raw mut rect) }.is_err() {
        return false;
    }
    let flags = SWP_NOACTIVATE | SWP_NOZORDER;
    let flags = if rect.right > 0 && rect.bottom > 0 {
        flags | SWP_SHOWWINDOW
    } else {
        flags | SWP_HIDEWINDOW | SWP_NOSIZE | SWP_NOMOVE
    };
    // SAFETY: the child relationship was checked on this thread above.
    unsafe { SetWindowPos(child, None, 0, 0, rect.right, rect.bottom, flags) }.is_ok()
}
