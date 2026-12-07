//! File handles for selection-scoped plugin reads and same-volume publication.

use std::fs::File;
use std::io::{self, Read as _, Seek as _, SeekFrom, Write as _};
use std::os::windows::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use windows::Win32::Storage::FileSystem::{
    DELETE, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
    FILE_ATTRIBUTE_RECALL_ON_OPEN, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_WRITE,
    FILE_READ_ATTRIBUTES, FILE_SHARE_READ,
};

/// An ordinary local file pinned against replacement and writes for a transform session.
pub struct TransformInput {
    file: File,
    _parents: Vec<File>,
    len: u64,
}

impl TransformInput {
    /// Opens a source selected by the user, rejecting remote and placeholder files.
    pub fn open(path: &Path) -> io::Result<Self> {
        check_local(path)?;
        let parent = path
            .parent()
            .ok_or_else(|| io::Error::other("invalid source path"))?;
        let parents = super::guard_directories(parent)?;
        let offline = FILE_ATTRIBUTE_OFFLINE
            | FILE_ATTRIBUTE_RECALL_ON_OPEN
            | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;
        if std::fs::symlink_metadata(path)?.file_attributes() & offline.0 != 0 {
            return Err(io::Error::new(io::ErrorKind::Unsupported, "offline source"));
        }
        let file = super::guard(path, false)?;
        let metadata = file.metadata()?;
        if metadata.file_attributes() & offline.0 != 0 {
            return Err(io::Error::new(io::ErrorKind::Unsupported, "offline source"));
        }
        Ok(Self {
            file,
            _parents: parents,
            len: metadata.len(),
        })
    }

    /// Size of the pinned input in bytes.
    pub fn size(&self) -> u64 {
        self.len
    }

    /// Reads up to the caller's bounded chunk size without opening a path again.
    pub fn read(&mut self, offset: u64, length: usize) -> io::Result<Vec<u8>> {
        self.file.seek(SeekFrom::Start(offset))?;
        let mut bytes = Vec::with_capacity(length);
        (&mut self.file)
            .take(length as u64)
            .read_to_end(&mut bytes)?;
        Ok(bytes)
    }
}

/// The directory explicitly chosen in Iris's folder picker.
pub struct TransformDestination {
    path: PathBuf,
    parents: Arc<Vec<File>>,
}

impl TransformDestination {
    /// Pins a local directory for the duration of the export.
    pub fn open(path: PathBuf) -> io::Result<Self> {
        check_local(&path)?;
        let parents = super::guard_directories(&path)?;
        Ok(Self {
            path,
            parents: Arc::new(parents),
        })
    }

    /// Creates an output without granting the guest a filesystem handle.
    pub fn stage(&self, name: &str) -> io::Result<TransformOutput> {
        iris_core::path::validate_file_name(name)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, format!("{error:?}")))?;
        let stage = tempfile::Builder::new()
            .prefix(".arke-write-")
            .tempdir_in(&self.path)?;
        let directory = super::guard(stage.path(), true)?;
        super::staged_copy::set_attributes(stage.path(), FILE_ATTRIBUTE_HIDDEN.0)?;
        let path = stage.path().join("file");
        let file = File::options()
            .write(true)
            .access_mode((FILE_GENERIC_WRITE | DELETE | FILE_READ_ATTRIBUTES).0)
            .share_mode(FILE_SHARE_READ.0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
            .create_new(true)
            .open(&path)?;
        Ok(TransformOutput {
            file,
            _directory: directory,
            _stage: stage,
            _parents: Arc::clone(&self.parents),
            path,
            target: self.path.join(name),
        })
    }
}

fn check_local(path: &Path) -> io::Result<()> {
    if !path.is_absolute() || iris_core::fs::is_network_path(path) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a local path",
        ));
    }
    Ok(())
}

/// A private output on the destination volume. Dropping it removes uncommitted data.
pub struct TransformOutput {
    file: File,
    _directory: File,
    _stage: tempfile::TempDir,
    _parents: Arc<Vec<File>>,
    path: PathBuf,
    target: PathBuf,
}

impl TransformOutput {
    /// Full output path determined by the chosen folder and validated leaf name.
    pub fn target(&self) -> &Path {
        &self.target
    }

    /// Appends the next bounded chunk.
    pub fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.file.write_all(bytes)
    }

    /// Flushes and identifies the output before a journal callback and atomic publication.
    pub fn publish(
        self,
        before_publish: impl FnOnce(&Path, [u8; 24]) -> io::Result<()>,
    ) -> io::Result<()> {
        self.file.sync_all()?;
        before_publish(&self.path, super::staged_copy::identity(&self.file)?)?;
        super::staged_copy::publish(&self.file, &self.target).map_err(|error| {
            // Windows can report an occupied target as a sharing or access error.
            if error.kind() == io::ErrorKind::AlreadyExists
                || std::fs::symlink_metadata(&self.target).is_ok()
            {
                io::Error::new(io::ErrorKind::AlreadyExists, error)
            } else {
                error
            }
        })
    }
}
