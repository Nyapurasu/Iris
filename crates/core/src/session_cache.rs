//! Cleanup of Iris-owned scratch files and plugin sessions. Unrecognized neighbours stay in place.
use std::os::windows::fs::MetadataExt as _;
use std::{
    fs, io,
    path::{Path, PathBuf},
};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, MOVEFILE_COPY_ALLOWED, MOVEFILE_WRITE_THROUGH, MoveFileExW,
};
use windows::core::PCWSTR;

/// Enumerate a plain directory.
pub fn children(root: &Path) -> io::Result<Vec<fs::DirEntry>> {
    match fs::symlink_metadata(root) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
        Ok(m) if !m.is_dir() || m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 => Err(
            io::Error::other(format!("Expected a plain directory: {}", root.display())),
        ),
        Ok(_) => fs::read_dir(root)?.collect(),
    }
}

/// Remove an owned entry.
pub fn remove(path: &Path) -> io::Result<()> {
    let m = fs::symlink_metadata(path)?;
    if m.is_dir() && m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        fs::remove_dir(path)
    } else if m.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

/// Remove an empty directory.
pub fn prune(root: &Path) -> io::Result<()> {
    match fs::remove_dir(root) {
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::DirectoryNotEmpty | io::ErrorKind::NotFound
            ) =>
        {
            Ok(())
        }
        result => result,
    }
}

/// Identify a tempfile directory name.
pub fn random_suffix(name: &str, prefix: &str) -> bool {
    name.strip_prefix(prefix)
        .is_some_and(|s| s.len() == 6 && s.bytes().all(|c| c.is_ascii_alphanumeric()))
}

/// Move a tree without following links or overwriting files.
pub fn export_tree(from: &Path, to: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(from)?;
    if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err(io::Error::other(format!(
            "Review linked edit copy: {}",
            from.display()
        )));
    }
    if metadata.is_dir() {
        fs::create_dir(to)?;
        for entry in children(from)? {
            export_tree(&entry.path(), &to.join(entry.file_name()))?;
        }
        fs::remove_dir(from)
    } else {
        let src = crate::wide(from);
        let dst = crate::wide(to);
        // SAFETY: the paths are terminated. No replacement flag is set; both stay live during the move.
        unsafe {
            MoveFileExW(
                PCWSTR(src.as_ptr()),
                PCWSTR(dst.as_ptr()),
                MOVEFILE_COPY_ALLOWED | MOVEFILE_WRITE_THROUGH,
            )
        }?;
        if from.try_exists()? {
            return Err(io::Error::other(format!(
                "Edit copy still in use: {}",
                from.display()
            )));
        }
        Ok(())
    }
}

/// Per-component layout of a private cache.
pub struct SessionCache {
    /// Prefix for disposable staging directories.
    pub staging: &'static str,
    /// Prefix for editor sessions.
    pub edits: &'static str,
    /// Extension of the session record.
    pub record: &'static str,
}

impl SessionCache {
    /// Remove staging, classify editor copies, and recover remaining documents.
    pub fn purge(
        &self,
        root: &Path,
        documents: Option<&Path>,
        discard: bool,
        mut classify: impl FnMut(&Path) -> io::Result<()>,
    ) -> io::Result<Option<PathBuf>> {
        let mut recovery = None;
        self.purge_into(root, documents, discard, &mut classify, &mut recovery)
            .map_err(|error| {
                if let Some(path) = &recovery {
                    io::Error::new(
                        error.kind(),
                        format!("{error}. Recovery folder: {}", path.display()),
                    )
                } else {
                    error
                }
            })?;
        Ok(recovery)
    }

    fn purge_into(
        &self,
        root: &Path,
        documents: Option<&Path>,
        discard: bool,
        classify: &mut impl FnMut(&Path) -> io::Result<()>,
        recovery: &mut Option<PathBuf>,
    ) -> io::Result<()> {
        for entry in children(root)? {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if random_suffix(name, self.staging) {
                remove(&entry.path())?;
                continue;
            }
            if !random_suffix(name, self.edits) {
                continue;
            }
            let session = entry.path();
            if !children(&session)?.is_empty() {
                classify(&session)?;
            }
            if children(&session)?.is_empty() {
                prune(&session)?;
            } else if discard {
                remove(&session)?;
            } else {
                if recovery.is_none() {
                    let docs = documents.ok_or_else(|| {
                        io::Error::other("Cannot locate a safe Documents folder for recovery")
                    })?;
                    if fs::canonicalize(docs)?.starts_with(fs::canonicalize(root)?) {
                        return Err(io::Error::other("Recovery folder is inside the cache"));
                    }
                    *recovery = Some(
                        tempfile::Builder::new()
                            .prefix("Iris recovered edits-")
                            .tempdir_in(docs)?
                            .keep(),
                    );
                }
                if let Some(folder) = recovery.as_ref() {
                    export_tree(&session, &folder.join(name))?;
                }
            }
        }
        for entry in children(root)? {
            let path = entry.path();
            if path.extension().is_some_and(|s| s == self.record)
                && path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .is_some_and(|s| random_suffix(s, self.edits))
                && entry.file_type()?.is_file()
                && !path.with_extension("").try_exists()?
            {
                fs::remove_file(path)?;
            }
        }
        prune(root)
    }
}
