//! A partial startup must never turn an existing profile into an empty one.
//! Only accessed by the existing background readers and writers.
use parking_lot::Mutex;
use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

static BLOCKED: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(Mutex::default);

pub(crate) fn protect(path: &Path) {
    BLOCKED.lock().insert(path.to_owned());
}

pub(crate) fn read(path: &Path) -> io::Result<Vec<u8>> {
    read_with_retry(path, || std::fs::read(path))
}

pub(crate) fn read_with_retry<T>(
    path: &Path,
    mut read: impl FnMut() -> io::Result<T>,
) -> io::Result<T> {
    // A short-lived lock (e.g. a sync client) should usually clear within a few frames.
    let mut delays = [20, 60, 160, 320].into_iter();
    loop {
        match read() {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                if (matches!(
                    e.kind(),
                    io::ErrorKind::PermissionDenied
                        | io::ErrorKind::WouldBlock
                        | io::ErrorKind::Interrupted
                ) || matches!(e.raw_os_error(), Some(32 | 33)))
                    && let Some(delay) = delays.next()
                {
                    std::thread::sleep(std::time::Duration::from_millis(delay));
                    continue;
                }
                protect(path);
                return Err(e);
            }
            result => return result,
        }
    }
}

pub(crate) fn replace(path: &Path, tmp: &Path, json: Vec<u8>) -> io::Result<()> {
    if BLOCKED.lock().contains(path) {
        return Err(io::Error::other(
            "profile not loaded safely, refusing to overwrite",
        ));
    }
    iris_core::fs::replace_file(path, tmp, json)
}

#[test]
fn a_failed_read_does_not_let_defaults_replace_the_file_after_unlock() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    std::fs::create_dir(&path).unwrap();
    assert!(read(&path).is_err());
    std::fs::remove_dir(&path).unwrap();
    std::fs::write(&path, b"original").unwrap();
    assert!(replace(&path, &dir.path().join("tmp"), b"defaults".to_vec()).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"original");
}
