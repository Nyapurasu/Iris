//! A short-lived copy watches the first startup after a standalone upgrade.
//! The pipe closes even on an abort. Never accept a path from the command line.
use crate::update;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, Command, ExitCode, Stdio};
use std::time::Duration;

pub(crate) const ARG: &str = "--watch-iris-update";

fn marker(exe: &Path) -> Option<PathBuf> {
    let hash = Sha256::digest(exe.as_os_str().as_encoded_bytes());
    let key = u128::from_le_bytes(hash[..16].try_into().ok()?);
    Some(
        update::updates_dir()?
            .parent()?
            .join(format!("update-{key:x}.pending")),
    )
}

fn digest(file: &Path) -> io::Result<[u8; 32]> {
    let mut hash = Sha256::new();
    let mut input = fs::File::open(file)?;
    let mut buffer = vec![0; 65536];
    loop {
        let n = input.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    Ok(hash.finalize().into())
}

pub(crate) fn prepare(exe: &Path, next: &Path) -> io::Result<PathBuf> {
    let path = marker(exe).ok_or_else(|| io::Error::other("update state folder unavailable"))?;
    let old = digest(exe)?;
    let new = digest(next)?;
    let mut tmp = tempfile::NamedTempFile::new_in(
        path.parent()
            .ok_or_else(|| io::Error::other("no update folder"))?,
    )?;
    tmp.write_all(&old)?;
    tmp.write_all(&new)?;
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(&path).map_err(|e| e.error)?;
    Ok(path)
}

pub(crate) fn forget(exe: &Path) {
    if let Some(path) = marker(exe) {
        let _ = fs::remove_file(path);
    }
}

pub(crate) fn start() -> Option<ChildStdin> {
    let exe = std::env::current_exe().ok()?;
    if !marker(&exe)?.is_file() {
        return None;
    }
    let mut child = match Command::new(&exe).arg(ARG).stdin(Stdio::piped()).spawn() {
        Ok(child) => child,
        Err(e) => {
            log::warn!("update: cannot start the startup monitor: {e}");
            return None;
        }
    };
    let mut pipe = child.stdin.take()?;
    pipe.write_all(&std::process::id().to_le_bytes()).ok()?;
    Some(pipe)
}

/// Wait for the first UI event loop turns and the registration worker's COM
/// check (or command fallback). A background launch has no window to wait for.
pub(crate) fn confirm(
    mut pipe: ChildStdin,
    registration: Option<flume::Receiver<bool>>,
    cx: &mut gpui::App,
) {
    cx.spawn(async move |cx| {
        if let Some(rx) = registration
            && rx.recv_async().await != Ok(true)
        {
            log::warn!("update: shell registration failed, keeping the previous version");
            return;
        }
        cx.background_executor().timer(Duration::from_secs(3)).await;
        let _ = pipe.write_all(b"Y");
    })
    .detach();
}

pub(crate) fn watch() -> ExitCode {
    let Ok(exe) = std::env::current_exe() else {
        return ExitCode::FAILURE;
    };
    let Some(path) = marker(&exe) else {
        return ExitCode::FAILURE;
    };
    let mut pipe = io::stdin().lock();
    let mut pid = [0; 4];
    if !path.is_file() || pipe.read_exact(&mut pid).is_err() {
        return ExitCode::FAILURE;
    }
    let pid = u32::from_le_bytes(pid);
    let mut signal = [0];
    let healthy = pipe.read_exact(&mut signal).is_ok() && signal == *b"Y";
    drop(pipe);
    if !healthy {
        crate::platform::sys::wait_for_process(pid, Duration::from_secs(10));
        if crate::platform::sys::process_running(pid) {
            // No takeover of a live process, even if its COM check failed.
            return ExitCode::FAILURE;
        }
    }
    if finish(
        &exe,
        &path,
        healthy,
        crate::platform::takeover::recover_failed_update,
    )
    .is_ok()
    {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn finish(
    exe: &Path,
    path: &Path,
    healthy: bool,
    recover: impl FnOnce(&Path) -> bool,
) -> io::Result<()> {
    let old = update::old_path(exe);
    let record = fs::read(path)?;
    if record.len() != 64 {
        return Err(io::Error::other("invalid update record"));
    }
    let current = match digest(exe) {
        Ok(current) => current,
        Err(error) if !healthy && error.kind() == io::ErrorKind::NotFound => {
            // The new image disappeared between the swap and confirmation.
            // Only the backup recorded for this update can take its place.
            if digest(&old).is_ok_and(|hash| hash == record[..32])
                && update::restore_missing(exe).is_ok()
            {
                return fs::remove_file(path);
            }
            recover(exe);
            return Err(error);
        }
        Err(error) => return Err(error),
    };
    if current != record[32..] {
        if healthy && current == record[..32] {
            // An interrupted swap already put the old version back.
            return fs::remove_file(path);
        }
        return Err(io::Error::other("update no longer current"));
    }
    let matched = digest(&old).is_ok_and(|hash| hash == record[..32]);
    if healthy {
        if matched {
            fs::remove_file(&old)?;
        }
    } else if !matched {
        recover(exe);
        return Err(io::Error::other("previous version missing or changed"));
    } else if let Err(err) = update::roll_back(exe) {
        recover(exe);
        return Err(err);
    }
    fs::remove_file(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn startup_confirmation_commits_or_rolls_back_only_the_matching_pair() {
        for healthy in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let exe = dir.path().join("iris.exe");
            let old = update::old_path(&exe);
            let path = dir.path().join("pending");
            fs::write(&old, b"old").unwrap();
            fs::write(&exe, b"new").unwrap();
            fs::write(
                &path,
                [digest(&old).unwrap(), digest(&exe).unwrap()].concat(),
            )
            .unwrap();
            fs::write(&exe, b"another").unwrap();
            assert!(finish(&exe, &path, healthy, |_| panic!()).is_err());
            fs::write(&exe, b"new").unwrap();
            finish(&exe, &path, healthy, |_| panic!()).unwrap();
            assert_eq!(
                fs::read(&exe).unwrap(),
                if healthy { b"new" } else { b"old" }
            );
            assert!(!old.exists() && !path.exists());
        }
    }
    #[test]
    fn a_vanished_image_restores_only_its_own_backup() {
        for matches in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let exe = dir.path().join("iris.exe");
            let old = update::old_path(&exe);
            let path = dir.path().join("pending");
            fs::write(&old, b"original").unwrap();
            fs::write(&path, [digest(&old).unwrap(), [0; 32]].concat()).unwrap();
            if !matches {
                fs::write(&old, b"other").unwrap();
            }
            let mut recovered = false;
            let result = finish(&exe, &path, false, |_| {
                recovered = true;
                true
            });
            assert_eq!(result.is_ok(), matches);
            assert_eq!(recovered, !matches);
            assert_eq!(path.exists(), !matches);
            if matches {
                assert_eq!(fs::read(&exe).unwrap(), b"original");
            } else {
                assert!(!exe.exists());
                assert_eq!(fs::read(&old).unwrap(), b"other");
            }
        }
    }

    #[test]
    fn a_missing_backup_recovers_only_on_failed_start() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("iris.exe");
        let path = dir.path().join("pending");
        fs::write(&exe, b"new").unwrap();
        fs::write(&path, [[0; 32], digest(&exe).unwrap()].concat()).unwrap();
        let mut recovered = false;
        assert!(
            finish(&exe, &path, false, |_| {
                recovered = true;
                true
            })
            .is_err()
        );
        assert!(recovered);
        assert_eq!(fs::read(&exe).unwrap(), b"new");
        fs::write(update::old_path(&exe), b"unrelated").unwrap();
        finish(&exe, &path, true, |_| panic!("healthy start")).unwrap();
        assert!(!path.exists());
        assert_eq!(fs::read(update::old_path(&exe)).unwrap(), b"unrelated");
    }
}
