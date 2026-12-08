//! Identifies the extracted document across editor saves and cleanup retries.
use std::fs::{self, OpenOptions};
use std::io;
use std::os::windows::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::os::windows::io::AsRawHandle as _;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{GENERIC_READ, HANDLE};
use windows::Win32::Storage::FileSystem::{
    DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FileDispositionInfo, SetFileInformationByHandle,
};

#[derive(serde::Serialize, serde::Deserialize)]
struct Baseline {
    member: String,
    digest: [u8; 32],
    #[serde(default)]
    logon: Option<crate::edit_session::Logon>,
    #[serde(default)]
    last_changed: Option<Stamp>,
}

pub(crate) fn record(root: &Path, member: &str, digest: [u8; 32]) -> io::Result<()> {
    use std::io::Write as _;
    let data = serde_json::to_vec(&Baseline {
        member: member.to_owned(),
        digest,
        logon: crate::edit_session::current_logon(),
        last_changed: None,
    })?;
    fs::File::create_new(root.with_extension("baseline"))?.write_all(&data)
}

pub(crate) fn forget(root: &Path) {
    let _ = fs::remove_file(root.with_extension("baseline"));
}

fn baseline(root: &Path) -> Option<Baseline> {
    use std::io::Read as _;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(root.with_extension("baseline"))
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file()
        || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
        || meta.len() > 65536
    {
        return None;
    }
    serde_json::from_reader(file.take(65536)).ok()
}

pub(crate) fn recorded_member(root: &Path) -> Option<(PathBuf, [u8; 32])> {
    member_path(root, &baseline(root)?)
}

fn member_path(root: &Path, baseline: &Baseline) -> Option<(PathBuf, [u8; 32])> {
    let member =
        iris_core::archive::safe_relative_path(baseline.member.as_bytes(), &|_| String::new())?;
    Some((root.join(member), baseline.digest))
}

/// Called once off the UI thread. A previous Iris exit alone does not prove a document is closed.
pub(crate) fn reap_previous_logons(root: &Path) {
    let Some(parent) = root.parent() else { return };
    if ![parent, root].into_iter().all(plain_directory) {
        return;
    }
    if let Ok(entries) = fs::read_dir(root) {
        for entry in entries.flatten() {
            let path = entry.path();
            if iris_core::session_cache::random_suffix(
                &entry.file_name().to_string_lossy(),
                "member-",
            ) && plain_directory(&path)
                && entry
                    .metadata()
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.elapsed().ok())
                    .is_some_and(|age| age.as_secs() > 7 * 24 * 60 * 60)
            {
                let _ = fs::remove_dir_all(path);
            }
        }
    }
    let mut sessions = None;
    reap_ended(root, |logon| {
        sessions
            .get_or_insert_with(crate::edit_session::ActiveLogons::read)
            .as_ref()
            .is_some_and(|s| s.ended(logon))
    });
}

fn reap_ended(root: &Path, mut ended: impl FnMut(&crate::edit_session::Logon) -> bool) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        let name = entry.file_name();
        if !name
            .to_str()
            .and_then(|s| s.strip_prefix("edit-"))
            .is_some_and(|s| s.len() == 6 && s.bytes().all(|c| c.is_ascii_alphanumeric()))
            || !plain_directory(&dir)
        {
            continue;
        }
        let Some(mut record) = baseline(&dir) else {
            continue;
        };
        let Some(logon) = record.logon.as_ref() else {
            continue;
        };
        if ended(logon)
            && let Some((path, digest)) = member_path(&dir, &record)
            && !office_lock(&path)
            && let Ok(file) = open_checked(&dir, &path, true)
        {
            let Ok(stamp) = stamp(&file) else { continue };
            if record.last_changed == Some(stamp) {
                continue;
            }
            match digest_file(&file) {
                Ok(actual) if actual == digest => {
                    drop_verified(file, &dir, &path);
                }
                Ok(_) => {
                    record.last_changed = Some(stamp);
                    // This hint may only skip work and can never authorize deletion.
                    if let Ok(data) = serde_json::to_vec(&record)
                        && let Ok(mut temp) = tempfile::Builder::new()
                            .prefix(iris_core::archive::wire::CACHE.staging)
                            .tempfile_in(root)
                        && std::io::Write::write_all(&mut temp, &data).is_ok()
                    {
                        let _ = temp.persist(dir.with_extension("baseline"));
                    }
                }
                Err(_) => {}
            }
        }
    }
}

fn plain_directory(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .is_ok_and(|m| m.is_dir() && m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0)
}

fn owner_names(member: &Path) -> Vec<String> {
    let Some(target) = member.file_name().and_then(|n| n.to_str()) else {
        return Vec::new();
    };
    let mut names = vec![format!("~${target}"), format!(".~lock.{target}#")];
    if let Some((i, _)) = target.char_indices().nth(2) {
        names.push(format!("~${}", &target[i..]));
    }
    names
}

pub(crate) fn office_lock(path: &Path) -> bool {
    path.parent().is_some_and(|parent| {
        owner_names(path)
            .iter()
            .any(|name| parent.join(name).is_file())
    })
}

fn open_checked(root: &Path, path: &Path, exclusive: bool) -> io::Result<fs::File> {
    if path == root
        || !path.strip_prefix(root).is_ok_and(|r| {
            r.components()
                .all(|c| matches!(c, std::path::Component::Normal(_)))
        })
        || path
            .ancestors()
            .skip(1)
            .take_while(|p| p.starts_with(root))
            .any(|p| !plain_directory(p))
    {
        return Err(io::Error::other("Invalid editor copy path"));
    }
    let file = OpenOptions::new()
        .access_mode(GENERIC_READ.0 | if exclusive { DELETE.0 } else { 0 })
        .share_mode(if exclusive {
            0
        } else {
            (FILE_SHARE_READ | FILE_SHARE_DELETE).0
        })
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)?;
    stamp(&file)?;
    Ok(file)
}

fn stamp(file: &fs::File) -> io::Result<Stamp> {
    let m = file.metadata()?;
    if !m.is_file() || m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err(io::Error::other("Invalid editor copy"));
    }
    Ok((m.len(), m.modified()?))
}

fn delete_verified(root: &Path, path: &Path, digest: [u8; 32]) -> bool {
    if office_lock(path) {
        return false;
    }
    open_checked(root, path, true).is_ok_and(|file| {
        digest_file(&file).ok() == Some(digest) && drop_verified(file, root, path)
    })
}

fn drop_verified(file: fs::File, root: &Path, path: &Path) -> bool {
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: the file was opened with DELETE access, and the buffer is valid for the call.
    if unsafe {
        SetFileInformationByHandle(
            HANDLE(file.as_raw_handle()),
            FileDispositionInfo,
            (&raw const disposition).cast(),
            std::mem::size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    }
    .is_err()
    {
        return false;
    }
    drop(file);
    // Prune only empty folders we created for the member's path. Leave other editor outputs alone.
    for folder in path
        .ancestors()
        .skip(1)
        .take_while(|folder| folder.starts_with(root))
    {
        if fs::remove_dir(folder).is_err() {
            break;
        }
    }
    forget(root);
    true
}

use iris_core::archive::{
    ArchiveError,
    wire::{EditReply, EditRequest, Stamp, path_from_wire as path},
};
use std::sync::atomic::{AtomicBool, Ordering};

fn error(message: impl ToString) -> ArchiveError {
    ArchiveError::Component {
        message: message.to_string(),
        unsupported: false,
    }
}

fn digest_file(mut file: &fs::File) -> io::Result<[u8; 32]> {
    use sha2::Digest as _;
    use std::io::Read as _;
    let mut hash = sha2::Sha256::new();
    let mut buf = vec![0; 256 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            return Ok(hash.finalize().into());
        }
        hash.update(&buf[..n]);
    }
}

fn probe(
    root: &Path,
    member: &Path,
    original: [u8; 32],
    previous: Option<Stamp>,
    known: Stamp,
    released: bool,
    finish: bool,
) -> EditReply {
    if office_lock(member) {
        return EditReply::Owner;
    }
    let exclusive = finish
        .then(|| open_checked(root, member, true).ok())
        .flatten();
    let can_delete = exclusive.is_some();
    let file = match exclusive.map_or_else(|| open_checked(root, member, false), Ok) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return EditReply::Missing,
        Err(_) => return EditReply::Busy,
    };
    let Ok(stamp) = stamp(&file) else {
        return EditReply::Busy;
    };
    if previous != Some(stamp) {
        return EditReply::Sample(stamp, None);
    }
    if !can_delete && stamp == known && !released {
        return if finish {
            EditReply::Busy
        } else {
            EditReply::Sample(stamp, None)
        };
    }
    let Ok(digest) = digest_file(&file) else {
        return EditReply::Busy;
    };
    if can_delete && digest == original {
        return if drop_verified(file, root, member) {
            EditReply::Removed
        } else {
            EditReply::Busy
        };
    }
    EditReply::Sample(stamp, Some(digest))
}

/// Runs synchronously in the verified archive DLL, or directly in component tests.
#[expect(
    clippy::too_many_lines,
    reason = "dispatches the editor wire protocol in one match"
)]
pub fn editor_operation(
    req: EditRequest,
    cancel: &AtomicBool,
    decode: &(dyn Fn(&[u8]) -> String + Sync),
) -> Result<EditReply, ArchiveError> {
    match req {
        EditRequest::Record(root, name, digest) => record(&path(&root), &name, digest)
            .map(|()| EditReply::Watch(owner_names(Path::new(&name))))
            .map_err(error),
        EditRequest::Sweep(root) => {
            reap_previous_logons(&path(&root));
            Ok(EditReply::Done)
        }
        EditRequest::Probe {
            root,
            member,
            original,
            previous,
            known,
            released,
            finish,
        } => Ok(probe(
            &path(&root),
            &path(&member),
            original,
            previous,
            known,
            released,
            finish,
        )),
        EditRequest::Discard(root, member, digest) => {
            Ok(if delete_verified(&path(&root), &path(&member), digest) {
                EditReply::Removed
            } else {
                EditReply::Busy
            })
        }
        EditRequest::Purge(root, docs, discard) => {
            let docs = docs.as_deref().map(path);
            let result = iris_core::archive::wire::CACHE
                .purge(&path(&root), docs.as_deref(), discard, |session| {
                    if let Some((member, digest)) = recorded_member(session) {
                        if office_lock(&member) {
                            return Err(io::Error::other(format!(
                                "Close the document and retry: {}",
                                member.display()
                            )));
                        }
                        match open_checked(session, &member, true) {
                            Ok(file) => {
                                if digest_file(&file)? == digest
                                    && !drop_verified(file, session, &member)
                                {
                                    return Err(io::Error::other(
                                        "Cannot remove verified editor copy",
                                    ));
                                }
                            }
                            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                            Err(e) => return Err(e),
                        }
                    }
                    Ok(())
                })
                .map_err(error)?;
            Ok(EditReply::Purged(
                result
                    .as_deref()
                    .map(iris_core::archive::wire::path_to_wire),
            ))
        }
        EditRequest::Commit {
            root,
            member,
            archive,
            name,
            stamp: archive_stamp,
            digest,
        } => {
            let (root, member) = (path(&root), path(&member));
            if office_lock(&member)
                || !member.strip_prefix(&root).is_ok_and(|r| {
                    r.components()
                        .all(|c| matches!(c, std::path::Component::Normal(_)))
                })
                || member
                    .ancestors()
                    .skip(1)
                    .take_while(|p| p.starts_with(&root))
                    .any(|p| !plain_directory(p))
            {
                return Ok(EditReply::Busy);
            }
            // Deny writes but let the archive engine open its own reader. Keep this exact handle until commit.
            let file = OpenOptions::new()
                .access_mode(GENERIC_READ.0 | DELETE.0)
                .share_mode(FILE_SHARE_READ.0)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
                .open(&member)
                .map_err(error)?;
            if stamp(&file).is_err() || digest_file(&file).map_err(error)? != digest {
                return Ok(EditReply::Busy);
            }
            crate::engine::replace_member(
                &path(&archive),
                &member,
                &name,
                archive_stamp,
                cancel,
                decode,
            )?;
            if !cancel.load(Ordering::Relaxed) && !drop_verified(file, &root, &member) {
                return Ok(EditReply::Busy);
            }
            Ok(EditReply::Done)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uninstall_removes_only_owned_cache_and_recovers_outstanding_changes() {
        use iris_core::archive::wire::path_to_wire;
        let temp = tempfile::tempdir().unwrap();
        let cache = temp.path().join("archive-open");
        let docs = temp.path().join("Documents");
        fs::create_dir(&docs).unwrap();
        for (name, value) in [
            ("edit-Abc123", "original"),
            ("edit-Abc124", "changed"),
            ("member-Zyx012", "staged"),
            ("keep", "neighbor"),
        ] {
            let dir = cache.join(name);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("note.txt"), value).unwrap();
            if name.starts_with("edit-") {
                record(
                    &dir,
                    "note.txt",
                    <sha2::Sha256 as sha2::Digest>::digest(b"original").into(),
                )
                .unwrap();
            }
        }
        let run = || {
            editor_operation(
                EditRequest::Purge(path_to_wire(&cache), Some(path_to_wire(&docs)), false),
                &false.into(),
                &|_| String::new(),
            )
        };
        let held = OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(cache.join("edit-Abc124/note.txt"))
            .unwrap();
        assert!(run().is_err());
        assert!(cache.join("edit-Abc124/note.txt").exists());
        drop(held);
        let EditReply::Purged(Some(recovery)) = run().unwrap() else {
            panic!("expected recovery")
        };
        let moved = path(&recovery).join("edit-Abc124/note.txt");
        assert_eq!(fs::read(moved).unwrap(), b"changed");
        assert_eq!(fs::read_dir(&cache).unwrap().count(), 1);
        assert_eq!(fs::read(cache.join("keep/note.txt")).unwrap(), b"neighbor");
        assert!(matches!(run().unwrap(), EditReply::Purged(None)));
    }

    #[test]
    fn deletion_checks_contents_document_owner_and_live_handles() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("edit-Abc123");
        let folder = root.join("nested");
        fs::create_dir_all(&folder).unwrap();
        let file = folder.join("Budget.xlsx");
        fs::write(&file, b"original").unwrap();
        let digest = digest_file(&fs::File::open(&file).unwrap()).unwrap();
        record(&root, "nested/Budget.xlsx", digest).unwrap();
        assert_eq!(recorded_member(&root), Some((file.clone(), digest)));
        let held = OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&file)
            .unwrap();
        assert!(!delete_verified(&root, &file, digest));
        drop(held);
        let owner = folder.join("~$Budget.xlsx");
        fs::write(&owner, b"owner").unwrap();
        assert!(!delete_verified(&root, &file, digest));
        fs::remove_file(owner).unwrap();
        fs::write(&file, b"modified").unwrap();
        assert!(!delete_verified(&root, &file, digest));
        assert!(root.with_extension("baseline").is_file());
        let confirmed = digest_file(&fs::File::open(&file).unwrap()).unwrap();
        assert!(delete_verified(&root, &file, confirmed));
        assert!(!root.exists());
        assert!(!root.with_extension("baseline").exists());
    }

    #[test]
    fn recovery_without_a_close_signal_is_silent_and_preserves_changes() {
        let dir = tempfile::tempdir().unwrap();
        for (index, content) in ["original", "modified"].iter().enumerate() {
            let root = dir.path().join(format!("edit-Abc12{index}"));
            fs::create_dir(&root).unwrap();
            let file = root.join("note.txt");
            fs::write(&file, "original").unwrap();
            let digest = digest_file(&fs::File::open(&file).unwrap()).unwrap();
            let baseline = serde_json::json!({"member":"note.txt","digest":digest,"logon":{"machine":"pc","id":42}});
            fs::write(
                root.with_extension("baseline"),
                serde_json::to_vec(&baseline).unwrap(),
            )
            .unwrap();
            fs::write(&file, content).unwrap();
        }
        reap_ended(dir.path(), |_| false);
        assert!(dir.path().join("edit-Abc120/note.txt").exists());
        reap_ended(dir.path(), |_| true);
        assert!(!dir.path().join("edit-Abc120").exists());
        assert!(
            baseline(&dir.path().join("edit-Abc121"))
                .unwrap()
                .last_changed
                .is_some()
        );
        assert_eq!(
            fs::read(dir.path().join("edit-Abc121/note.txt")).unwrap(),
            b"modified"
        );
    }

    #[test]
    fn removes_only_the_confirmed_file_in_the_session() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("edit-abc123");
        fs::create_dir(&root).unwrap();
        let file = root.join("notes.txt");
        fs::write(&file, b"original").unwrap();
        let other = root.join("user-created.txt");
        fs::write(&other, b"new document").unwrap();
        let digest = digest_file(&fs::File::open(&file).unwrap()).unwrap();
        assert!(!delete_verified(
            &root,
            &dir.path().join("outside.txt"),
            digest
        ));
        assert!(delete_verified(&root, &file, digest));
        assert_eq!(fs::read(&other).unwrap(), b"new document");
    }
}
