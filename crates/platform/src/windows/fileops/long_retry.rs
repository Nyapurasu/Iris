//! What the copy engine leaves of an item with a path past `MAX_PATH` (#1905).
//!
//! The engine can't copy such a path. It reports the first item it can't take (as an 8.3 name, or
//! as a bare name with no folder, `FOLDER~1`) and stops the whole operation there, so besides that
//! item what comes after it is never tried and nothing says so. After it ran,
//! [`complete`] finds the items of the copy that hold the failed path, and copies here, by
//! [`fast_copy::retry_long`], whatever of them is not at the destination yet (the same for the
//! items it never got to), on supported local drives. Costs nothing when the engine had no such failure.

use std::collections::BTreeSet;
use std::os::windows::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use iris_core::failure::FailReason;

use super::engine::EngineUndo;
use crate::error::PlatformError;
use crate::types::{ItemFailure, Landing, OpOutcome, OpProgress, SettledOp, Undo};
use crate::windows::{fast_copy, long_path};

/// Entries looked at, at most, when finding a failed item by its short name or what is left to
/// copy of a folder.
const SCAN_MAX: usize = 200_000;

/// Whether the engine failed on `failure` for a path it can't take: its reason (every code the
/// engine and Windows give for a path too long map to [`FailReason::PathTooLong`], in
/// `iris_core::failure`), or a path past `MAX_PATH` whatever it says (a long path that "isn't
/// found" is one the engine couldn't parse).
fn too_long(failure: &ItemFailure) -> bool {
    failure.reason == FailReason::PathTooLong
        || (matches!(failure.reason, FailReason::Gone | FailReason::Other)
            && long_path::engine_cannot_take(&failure.path))
}

/// `path` relative to `base`, the names compared without regard to case; `None` when it isn't in it.
fn relative_to(path: &Path, base: &Path) -> Option<PathBuf> {
    use iris_core::path::unverbatim;
    let (path, base) = (unverbatim(path), unverbatim(base));
    let lower = |c: std::path::Component<'_>| c.as_os_str().to_string_lossy().to_lowercase();
    let mut inside = path.components();
    for part in base.components() {
        if lower(inside.next()?) != lower(part) {
            return None;
        }
    }
    Some(inside.as_path().to_path_buf())
}

/// Whether anything under `root` is named `short` (an 8.3 name) or has it as its short name.
fn holds_short_name(root: &Path, short: &std::ffi::OsStr) -> bool {
    let mut dirs = vec![iris_core::path::verbatim(root)];
    let mut seen = 0usize;
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            seen += 1;
            if seen > SCAN_MAX {
                return false;
            }
            let path = entry.path();
            let named = entry.file_name().eq_ignore_ascii_case(short)
                || long_path::short_form(&path)
                    .and_then(|s| s.file_name().map(|n| n.eq_ignore_ascii_case(short)))
                    .unwrap_or(false);
            if named {
                return true;
            }
            if entry
                .metadata()
                .is_ok_and(|m| m.is_dir() && m.file_attributes() & 0x400 == 0)
            {
                dirs.push(path);
            }
        }
    }
    false
}

/// Which of `sources` (the items being copied) holds `failed`, as the engine reported it: by a
/// path (in 8.3 form or not, read back to the long names), or, when it gave only a name, by that
/// name looked for inside each (as its short name too).
fn owner_of(sources: &[&Path], failed: &Path) -> Option<usize> {
    let has_folder = failed.parent().is_some_and(|p| !p.as_os_str().is_empty());
    if has_folder {
        let long = super::long_form(failed);
        // A source can be given in 8.3 form too (a temp folder under C:\Users\RUNNER~1): both
        // sides are compared by their long names as well.
        return sources.iter().position(|source| {
            relative_to(failed, source).is_some()
                || relative_to(&long, source).is_some()
                || relative_to(&long, &super::long_form(source)).is_some()
        });
    }
    let name = failed.file_name()?;
    let mut matches = sources
        .iter()
        .enumerate()
        .filter(|(_, source)| holds_short_name(source, name));
    let (first, _) = matches.next()?;
    matches.next().is_none().then_some(first)
}

/// What of the folder `source` isn't in its copy `copy` yet: each missing entry with the folder it
/// goes into. Folders in both are looked into.
fn missing_in(
    source: &Path,
    copy: &Path,
    out: &mut Vec<(PathBuf, PathBuf)>,
    progress: &OpProgress,
) -> std::io::Result<()> {
    use iris_core::path::verbatim;
    let mut pending = vec![(source.to_path_buf(), copy.to_path_buf())];
    let mut seen = 0;
    while let Some((from, into)) = pending.pop() {
        for root in [&from, &into] {
            let meta = std::fs::symlink_metadata(verbatim(root))?;
            if !meta.is_dir()
                || meta.file_attributes() & 0x400 != 0
                || crate::windows::cloud::sync_folder(root)
            {
                return Err(std::io::ErrorKind::Unsupported.into());
            }
        }
        for entry in std::fs::read_dir(verbatim(&from))? {
            seen += 1;
            if seen > SCAN_MAX || progress.cancel.load(std::sync::atomic::Ordering::Relaxed) {
                return Err(std::io::ErrorKind::Interrupted.into());
            }
            let entry = entry?;
            let child = from.join(entry.file_name());
            let dest = into.join(entry.file_name());
            match std::fs::symlink_metadata(verbatim(&dest)) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    out.push((child, into.clone()));
                }
                Ok(meta) if meta.is_dir() && entry.file_type()?.is_dir() => {
                    pending.push((child, dest));
                }
                Ok(meta)
                    if meta.is_file()
                        && meta.file_attributes() & 0x400 == 0
                        && entry.file_type()?.is_file()
                        && entry.metadata()?.len() == meta.len() => {}
                Ok(_) => return Err(std::io::ErrorKind::AlreadyExists.into()),
                Err(e) => return Err(e),
            }
        }
    }
    Ok(())
}

/// What finishing one item of the operation here came to ([`finish_item`]).
struct Finished {
    /// What failed while copying, or couldn't be taken.
    failed: Vec<ItemFailure>,
    /// Top-level copies made, for the undo.
    made_top: Vec<PathBuf>,
    /// Everything of the item is now at its copy.
    clean: bool,
}

/// Copies here what is missing of `item` at `copy` (all of it when nothing is there), folder by
/// folder. Sets `cancelled` when the operation is cancelled; stops then.
fn finish_item(
    item: &crate::types::Placed,
    copy: &Path,
    progress: &Arc<OpProgress>,
    cancelled: &mut bool,
) -> Finished {
    let mut parts: Vec<(PathBuf, PathBuf)> = Vec::new();
    if fast_copy::absent(&iris_core::path::verbatim(copy)) {
        parts.push((item.source.clone(), item.folder.clone()));
    } else if missing_in(&item.source, copy, &mut parts, progress).is_err() || parts.is_empty() {
        *cancelled = progress.cancel.load(std::sync::atomic::Ordering::Relaxed);
        return Finished {
            failed: Vec::new(),
            made_top: Vec::new(),
            clean: false,
        };
    }
    let mut done = Finished {
        failed: Vec::new(),
        made_top: Vec::new(),
        clean: true,
    };
    let mut folders = std::collections::BTreeMap::<PathBuf, Vec<PathBuf>>::new();
    for (from, folder) in parts {
        folders.entry(folder).or_default().push(from);
    }
    for (folder, from) in folders {
        if *cancelled || progress.cancel.load(std::sync::atomic::Ordering::Relaxed) {
            *cancelled = true;
            break;
        }
        let copied = fast_copy::retry_long(&from, &folder, progress);
        *cancelled = copied.cancelled;
        done.clean &= copied.failed.is_empty() && copied.rest.is_empty();
        done.failed.extend(copied.failed);
        // What it couldn't take stays unsaid by the engine too: say it here.
        done.failed.extend(
            copied
                .rest
                .into_iter()
                .map(|(_, path)| ItemFailure::new(path, FailReason::Other, String::new())),
        );
        if folder == item.folder {
            done.made_top
                .extend(copied.made.into_iter().map(|(_, shown)| shown));
        }
    }
    done
}

/// After the copy engine ran with `done`: copies here what it couldn't for a path past `MAX_PATH`
/// (module docs). What that copies is no longer a failure and joins the undo; what can't be taken
/// stays reported, and what fails there is reported with its own reason.
pub(super) fn complete(
    op: &SettledOp,
    (result, undo): (Result<OpOutcome, PlatformError>, EngineUndo),
    progress: &Arc<OpProgress>,
) -> (Result<OpOutcome, PlatformError>, EngineUndo) {
    let Err(PlatformError::Items { failed }) = &result else {
        return (result, undo);
    };
    let longs: Vec<usize> = (0..failed.len())
        .filter(|&at| too_long(&failed[at]))
        .collect();
    if longs.is_empty() || progress.cancel.load(std::sync::atomic::Ordering::Relaxed) {
        return (result, undo);
    }
    let items: Vec<_> = op
        .items
        .iter()
        .filter(|item| item.landing == Landing::Free && item.source.file_name().is_some())
        .collect();
    let sources: Vec<&Path> = items.iter().map(|item| item.source.as_path()).collect();
    let copy_of = |at: usize| {
        let item = items[at];
        item.folder
            .join(item.source.file_name().unwrap_or_default())
    };
    let owners: Vec<(usize, usize)> = longs
        .iter()
        .filter_map(|&at| Some((at, owner_of(&sources, &failed[at].path)?)))
        .collect();
    if owners.is_empty() {
        return (result, undo);
    }
    // The items holding a failure, and those the engine never got to (nothing of them is there,
    // and nothing says why).
    let mut wanted: BTreeSet<usize> = owners.iter().map(|&(_, item)| item).collect();
    for (at, item) in items.iter().enumerate() {
        let untouched = fast_copy::absent(&iris_core::path::verbatim(&copy_of(at)))
            && !failed
                .iter()
                .any(|f| relative_to(&f.path, &item.source).is_some());
        if untouched {
            wanted.insert(at);
        }
    }
    let mut extra: Vec<ItemFailure> = Vec::new();
    let mut made_top: Vec<PathBuf> = Vec::new();
    let mut whole: BTreeSet<usize> = BTreeSet::new();
    let mut cancelled = false;
    for &at in &wanted {
        if cancelled {
            break;
        }
        let target = copy_of(at);
        // Landing::Free was decided before the Shell ran. Another process
        // may have created this path in the meantime. Only fill in a tree
        // the Shell actually recorded as created by this operation.
        if !fast_copy::absent(&iris_core::path::verbatim(&target))
            && !matches!(&undo,EngineUndo::Recorded(Some(Undo::Remove(made))) if made.iter().any(|p|iris_core::path::same(p,&target)))
        {
            continue;
        }
        let done = finish_item(items[at], &target, progress, &mut cancelled);
        extra.extend(done.failed);
        made_top.extend(done.made_top);
        if done.clean {
            whole.insert(at);
        }
    }
    let resolved: BTreeSet<usize> = owners
        .iter()
        .filter(|(_, item)| whole.contains(item))
        .map(|&(at, _)| at)
        .collect();
    if resolved.is_empty() && extra.is_empty() && made_top.is_empty() && !cancelled {
        return (result, undo);
    }
    let mut remaining: Vec<ItemFailure> = failed
        .iter()
        .enumerate()
        .filter(|(at, _)| !resolved.contains(at))
        .map(|(_, fail)| fail.clone())
        .collect();
    remaining.extend(extra);
    let result = if cancelled {
        Ok(OpOutcome::Cancelled)
    } else if remaining.is_empty() {
        Ok(OpOutcome::Done)
    } else {
        Err(PlatformError::Items { failed: remaining })
    };
    let undo = if made_top.is_empty() {
        undo
    } else {
        undo.and(EngineUndo::Recorded(Some(Undo::Remove(made_top))))
    };
    (result, undo)
}

/// Move an unclaimed path with the native no-replace operation. The same
/// operation works in reverse for undo. Never walk junctions or sync roots.
pub(super) fn move_long(
    from: &Path,
    into: &Path,
    stop: &dyn Fn() -> bool,
    back: &mut Vec<crate::types::PutBack>,
) -> std::io::Result<()> {
    use iris_core::path::verbatim;
    use std::{fs, io};
    use windows::Win32::Storage::FileSystem::{
        MOVEFILE_COPY_ALLOWED, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };
    use windows::core::HSTRING;
    if stop() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    let src = verbatim(from);
    let dst = verbatim(into);
    let meta = fs::symlink_metadata(&src)?;
    let parent = from.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let name = from
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or(io::ErrorKind::InvalidInput)?;
    let destination = into.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let now = into.to_str().ok_or(io::ErrorKind::InvalidInput)?;
    if meta.file_attributes() & 0x400 != 0
        || crate::windows::cloud::managed_item(from)
        || crate::windows::cloud::sync_folder(destination)
        || iris_core::path::is_within(into, from)
    {
        return Err(io::ErrorKind::Unsupported.into());
    }
    let put_back = crate::types::PutBack {
        now: now.to_owned(),
        parent: parent.to_path_buf(),
        name: name.to_owned(),
    };
    if !meta.is_dir() {
        let (a, b) = (
            HSTRING::from(src.as_os_str()),
            HSTRING::from(dst.as_os_str()),
        );
        // SAFETY: both strings stay alive through the synchronous call. No
        // REPLACE_EXISTING. Windows owns copy and deletion across volumes.
        unsafe { MoveFileExW(&a, &b, MOVEFILE_COPY_ALLOWED | MOVEFILE_WRITE_THROUGH) }
            .map_err(io::Error::from)?;
        // A cross-volume copy can succeed even though removing its source failed.
        if !fast_copy::absent(&src) {
            return Err(io::ErrorKind::Other.into());
        }
        back.push(put_back);
        return Ok(());
    }
    match long_path::rename(from, into) {
        Ok(()) => {
            back.push(put_back);
            return Ok(());
        }
        Err(e) if e.code() == windows::Win32::Foundation::ERROR_NOT_SAME_DEVICE.to_hresult() => {}
        Err(e) => return Err(e.into()),
    }
    fs::create_dir(&dst)?;
    let checkpoint = back.len();
    for item in fs::read_dir(&src)? {
        let leaf = item?.file_name();
        move_long(&from.join(&leaf), &into.join(&leaf), stop, back)?;
    }
    // A late arrival is not ours. Only remove an empty source.
    fs::remove_dir(&src)?;
    back.truncate(checkpoint);
    back.push(put_back);
    Ok(())
}

/// An engine refusal is only retried for the failed item's own free name.
/// Existing destinations, changed sources and unrelated failures stay refused.
pub(super) fn complete_move(
    op: &SettledOp,
    done: (Result<OpOutcome, PlatformError>, EngineUndo),
    progress: &OpProgress,
) -> (Result<OpOutcome, PlatformError>, EngineUndo) {
    use iris_core::path::key;
    use std::collections::HashMap;
    let (Err(PlatformError::Items { failed }), EngineUndo::Recorded(previous)) = done else {
        return done;
    };
    let stop = || progress.cancel.load(std::sync::atomic::Ordering::Acquire);
    if stop() || !failed.iter().any(too_long) {
        return (
            Err(PlatformError::Items { failed }),
            EngineUndo::Recorded(previous),
        );
    }

    // The Shell may stop at the first child it cannot parse. Account for every
    // source, including those it never mentioned. Never replay an unreported
    // move based solely on whether the destination looks free.
    let owners: HashMap<_, _> = op
        .items
        .iter()
        .enumerate()
        .map(|(i, item)| (key(&item.source), i))
        .collect();
    let mut recorded = vec![false; op.items.len()];
    if let Some(Undo::PutBack(moved)) = &previous {
        for entry in moved {
            if let Some(&i) = owners.get(&key(&entry.parent.join(&entry.name))) {
                recorded[i] = true;
            }
        }
    }
    let mut by_item: Vec<Vec<ItemFailure>> = (0..op.items.len()).map(|_| Vec::new()).collect();
    let mut remaining = Vec::new();
    for failure in failed {
        let path = iris_core::path::unverbatim(&failure.path);
        if let Some(&i) = path.ancestors().find_map(|p| owners.get(&key(p))) {
            by_item[i].push(failure);
        } else {
            remaining.push(failure);
        }
    }
    let mut back = Vec::new();
    for ((item, failures), moved) in op.items.iter().zip(by_item).zip(recorded) {
        if stop() {
            break;
        }
        if failures.is_empty() {
            if !moved {
                remaining.push(ItemFailure::new(
                    item.source.clone(),
                    FailReason::Other,
                    String::new(),
                ));
            }
            continue;
        }
        let Some(name) = item.source.file_name() else {
            remaining.extend(failures);
            continue;
        };
        let dst = item.folder.join(name);
        if moved
            || item.landing != Landing::Free
            || !failures.iter().all(too_long)
            || !fast_copy::absent(&iris_core::path::verbatim(&dst))
        {
            remaining.extend(failures);
            continue;
        }
        if let Err(err) = move_long(&item.source, &dst, &stop, &mut back) {
            remaining.push(ItemFailure::io(item.source.clone(), &err));
        }
    }
    let mut undo = EngineUndo::Recorded(previous);
    if !back.is_empty() {
        undo = undo.and(EngineUndo::Recorded(Some(Undo::PutBack(back))));
    }
    let result = if stop() {
        Ok(OpOutcome::Cancelled)
    } else if remaining.is_empty() {
        Ok(OpOutcome::Done)
    } else {
        Err(PlatformError::Items { failed: remaining })
    };
    (result, undo)
}
#[cfg(test)]
mod tests {
    #[test]
    fn a_long_move_never_replaces_a_late_arrival_and_can_be_undone() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("long".repeat(40)).join("path".repeat(30));
        let from = tmp.path().join("doc.txt");
        let to = dir.join("doc.txt");
        fs::create_dir_all(iris_core::path::verbatim(&dir)).unwrap();
        fs::write(&from, b"source").unwrap();
        let dst = iris_core::path::verbatim(&to);
        fs::write(&dst, b"late").unwrap();
        let mut back = Vec::new();
        assert!(move_long(&from, &to, &|| false, &mut back).is_err());
        assert!(back.is_empty());
        assert_eq!(fs::read(&dst).unwrap(), b"late");
        fs::remove_file(&dst).unwrap();
        assert!(move_long(&from, &to, &|| true, &mut back).is_err());
        assert_eq!(fs::read(&from).unwrap(), b"source");
        move_long(&from, &to, &|| false, &mut back).unwrap();
        assert_eq!(back.len(), 1);
        assert!(!from.exists());
        let original = back[0].parent.join(&back[0].name);
        move_long(&to, &original, &|| false, &mut Vec::new()).unwrap();
        assert_eq!(fs::read(&from).unwrap(), b"source");
    }

    use std::fs;

    use super::*;

    /// A failed path is found inside its item whatever its case or `\\?\` form.
    #[test]
    fn a_failed_path_is_found_inside_its_item() {
        let base = Path::new(r"C:\Src\Folder");
        assert_eq!(
            relative_to(Path::new(r"c:\src\folder\a\b.txt"), base),
            Some(PathBuf::from(r"a\b.txt"))
        );
        assert_eq!(
            relative_to(Path::new(r"\\?\C:\Src\Folder"), base),
            Some(PathBuf::new())
        );
        assert_eq!(relative_to(Path::new(r"C:\Src\Other\a.txt"), base), None);
        assert_eq!(relative_to(Path::new(r"C:\Src"), base), None);
    }

    /// Every code the engine and Windows give for a path too long counts, and so does a failure
    /// of a path past the limit whatever its reason.
    #[test]
    fn a_too_long_failure_is_told_by_code_or_by_path() {
        let of = |hr: u32, path: &str| {
            ItemFailure::new(
                PathBuf::from(path),
                iris_core::failure::from_hresult(hr.cast_signed()),
                String::new(),
            )
        };
        // COPYENGINE_E_PATH_TOO_DEEP_SRC / _DEST, Win32 error 206 as an HRESULT.
        for hr in [0x8027_001D, 0x8027_001E, 0x8007_00CE] {
            assert!(too_long(&of(hr, r"C:\a")), "{hr:#x}");
        }
        assert!(!too_long(&of(0x8007_0005, r"C:\a")), "access denied");
        let deep = format!(r"C:\{}", "d".repeat(270));
        assert!(
            too_long(&of(0x8007_0003, &deep)),
            "not found on a long path"
        );
        assert!(!too_long(&of(0x8007_0005, &deep)));
    }

    /// The engine reports the first long folder as `FOLDER~1`, with its folder or with nothing:
    /// either finds the item that holds it. Needs 8.3 names on the temp drive.
    #[test]
    fn a_short_name_finds_its_item() {
        let tmp = tempfile::Builder::new()
            .prefix("iris-test-longretry-")
            .tempdir()
            .unwrap();
        let (one, two) = (tmp.path().join("one"), tmp.path().join("two"));
        let chain = one.join("segment-of-a-long-path-xxxxxxxxxxxxxxxxxxxxxxxxxxxxxx");
        fs::create_dir_all(&chain).unwrap();
        fs::write(chain.join("deep.txt"), b"x").unwrap();
        fs::create_dir_all(&two).unwrap();
        let Some(short) = long_path::short_form(&chain) else {
            return;
        };
        let sources = [two.as_path(), one.as_path()];
        assert_eq!(owner_of(&sources, &short), Some(1), "by its 8.3 path");
        let bare = PathBuf::from(short.file_name().unwrap());
        assert_eq!(owner_of(&sources, &bare), Some(1), "by the name alone");
        assert_eq!(owner_of(&sources, Path::new("NOTHER~1")), None);
    }

    #[test]
    fn retry_only_fills_a_tree_created_by_this_operation() {
        let tmp = tempfile::Builder::new()
            .prefix("iris-test-longretry-")
            .tempdir()
            .unwrap();
        let src = tmp.path().join("source");
        let dest = tmp.path().join("dest");
        let tree = dest.join("source");
        fs::create_dir_all(&tree).unwrap();
        fs::create_dir_all(&src).unwrap();
        let path = src.join("missing.txt");
        fs::write(&path, b"copy").unwrap();
        fs::write(src.join("there.txt"), b"old").unwrap();
        fs::write(tree.join("there.txt"), b"old").unwrap();
        let op = SettledOp::unchecked(crate::types::FileOp::Copy {
            sources: vec![src],
            dest,
        });
        let retry = |undo| {
            complete(
                &op,
                (
                    Err(PlatformError::Items {
                        failed: vec![ItemFailure::new(
                            path.clone(),
                            FailReason::PathTooLong,
                            String::new(),
                        )],
                    }),
                    EngineUndo::Recorded(undo),
                ),
                &Arc::default(),
            )
        };
        assert!(retry(None).0.is_err());
        assert!(!tree.join("missing.txt").exists());
        let (result, undo) = retry(Some(Undo::Remove(vec![tree.clone()])));
        assert!(matches!(result, Ok(OpOutcome::Done)), "{result:?}");
        assert_eq!(fs::read(tree.join("missing.txt")).unwrap(), b"copy");
        assert_eq!(fs::read(tree.join("there.txt")).unwrap(), b"old");
        assert!(matches!(undo.recorded(),Some(Undo::Remove(made)) if made==[tree]));
    }

    /// What of a folder isn't in its copy yet, however deep, and not what is.
    #[test]
    fn what_is_missing_from_a_copy_is_found() {
        let tmp = tempfile::Builder::new()
            .prefix("iris-test-longretry-")
            .tempdir()
            .unwrap();
        let (src, copy) = (tmp.path().join("src"), tmp.path().join("copy"));
        fs::create_dir_all(src.join("a/b")).unwrap();
        fs::create_dir_all(copy.join("a")).unwrap();
        fs::write(src.join("a/there.txt"), b"1").unwrap();
        fs::write(copy.join("a/there.txt"), b"1").unwrap();
        fs::write(src.join("a/b/deep.txt"), b"2").unwrap();
        fs::write(src.join("top.txt"), b"3").unwrap();
        let mut out = Vec::new();
        missing_in(&src, &copy, &mut out, &OpProgress::default()).unwrap();
        out.sort();
        assert_eq!(
            out,
            [
                (src.join("a/b"), copy.join("a")),
                (src.join("top.txt"), copy.clone()),
            ]
        );
    }
}

#[cfg(test)]
mod move_recovery {
    use super::*;
    use crate::types::FileOp;
    #[test]
    fn unfinished_sources_after_a_shell_stop_are_reported() {
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("target");
        std::fs::create_dir(&dest).unwrap();
        let first = tmp.path().join("first");
        let last = tmp.path().join("last");
        std::fs::create_dir(&first).unwrap();
        std::fs::write(&last, b"still here").unwrap();
        let failed_path = first.join("nested".repeat(33)).join("leaf".repeat(24));
        let failed_path = iris_core::path::verbatim(&failed_path);
        std::fs::create_dir_all(failed_path.parent().unwrap()).unwrap();
        std::fs::write(&failed_path, b"test").unwrap();
        let op = SettledOp::unchecked(FileOp::Move {
            sources: vec![first, last.clone()],
            dest: dest.clone(),
        });
        let failed = vec![ItemFailure::new(
            failed_path,
            FailReason::PathTooLong,
            String::new(),
        )];
        let (res, _) = complete_move(
            &op,
            (
                Err(PlatformError::Items { failed }),
                EngineUndo::Recorded(None),
            ),
            &OpProgress::default(),
        );
        assert!(
            matches!(res,Err(PlatformError::Items {failed}) if failed.len()==1 && failed[0].path==last)
        );
        assert!(dest.join("first").is_dir());
        assert!(last.is_file());
    }
    #[test]
    fn short_failures_pass_through_unchanged() {
        for n in [50, 100, 200, 400] {
            let sources: Vec<_> = (0..n)
                .map(|i| PathBuf::from(format!(r"C:\fake\src\file-{i}")))
                .collect();
            let failed = sources
                .iter()
                .map(|p| ItemFailure::new(p.clone(), FailReason::Other, String::new()))
                .collect();
            let op = SettledOp::unchecked(FileOp::Move {
                sources,
                dest: PathBuf::from(r"C:\fake\dest"),
            });

            let (res, _) = complete_move(
                &op,
                (
                    Err(PlatformError::Items { failed }),
                    EngineUndo::Recorded(None),
                ),
                &OpProgress::default(),
            );

            assert!(matches!(res,Err(PlatformError::Items{failed}) if failed.len()==n));
        }
    }
}
