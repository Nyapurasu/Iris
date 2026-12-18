//! Cache directories are per verified volume. Only files Iris owns may be evicted.
use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
const LIMIT: u64 = 2 * 1024 * 1024 * 1024;
const FILES: &[&str] = &[
    "index.bin",
    "index.alt.bin",
    "index.walked",
    "index.checkpoint",
    "index.delta",
    "index.refreshed",
    "index.left",
    "index.checkpoint.tmp",
    "index.refreshed.tmp",
];
#[derive(Clone, Debug)]
pub(crate) struct Offline {
    pub id: String,
    pub days: u64,
    pub bytes: u64,
}
pub(super) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn safe(dir: &Path) -> bool {
    use std::os::windows::fs::MetadataExt as _;
    fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir() && m.file_attributes() & 0x400 == 0)
}
pub(super) fn folder(base: &Path, id: &str) -> Option<PathBuf> {
    let parent = base.with_extension("volumes");
    fs::create_dir_all(&parent).ok()?;
    if !safe(&parent) {
        return None;
    }
    let dir = parent.join(id);
    if !dir.exists() {
        fs::create_dir(&dir).ok()?;
    }
    safe(&dir).then_some(dir)
}
/// Never recurse into network caches or volume directories. Hold delete-sharing
/// handles so an earlier Iris instance cannot be writing these files.
pub(super) fn retire_legacy(base: &Path) -> std::io::Result<()> {
    use std::os::windows::fs::{MetadataExt as _, OpenOptionsExt as _};
    let Some(root) = base.parent().filter(|dir| safe(dir)) else {
        return Ok(());
    };
    if base.file_name() != Some(std::ffi::OsStr::new("index.bin")) {
        return Ok(());
    }
    let mut owned = Vec::new();
    for name in FILES {
        let path = root.join(name);
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => return Err(err),
        };
        if !meta.is_file() || meta.file_attributes() & 0x400 != 0 {
            continue;
        }
        let lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(4)
            .open(&path)?;
        owned.push((path, lock));
    }
    for (path, _lock) in owned {
        fs::remove_file(path)?;
    }
    Ok(())
}

pub(super) fn reconnect(dir: &Path, now: u64, days: u32) {
    if let Ok(value) = fs::read_to_string(dir.join("seen"))
        && let Ok(last) = value.parse::<u64>()
        && now.saturating_sub(last) >= u64::from(days) * 86400
    {
        clear(dir);
        if !dir.exists() {
            let _ = fs::create_dir(dir);
        }
    }
    seen(dir, now);
}
pub(super) fn seen(dir: &Path, now: u64) {
    if safe(dir) {
        let _ = iris_core::fs::replace_file(
            &dir.join("seen"),
            &dir.join("seen.tmp"),
            now.to_string().into_bytes(),
        );
    }
}
pub(super) fn clear(dir: &Path) {
    if !safe(dir) || !dir.parent().is_some_and(safe) {
        return;
    }
    for file in FILES {
        let _ = fs::remove_file(dir.join(file));
    }
    if FILES.iter().all(|name| !dir.join(name).exists()) {
        let _ = fs::remove_file(dir.join("seen"));
        let _ = fs::remove_dir(dir);
    }
}
fn volume_key(name: &str) -> bool {
    let Some((guid, serial_fs)) = name.split_at_checked(36) else {
        return false;
    };
    let Some((serial, fs)) = serial_fs.strip_prefix('-').and_then(|s| s.split_once('-')) else {
        return false;
    };
    guid.bytes().enumerate().all(|(i, b)| {
        if matches!(i, 8 | 13 | 18 | 23) {
            b == b'-'
        } else {
            b.is_ascii_hexdigit()
        }
    }) && serial.len() == 8
        && serial.bytes().all(|b| b.is_ascii_hexdigit())
        && !fs.is_empty()
        && fs.bytes().all(|b| b.is_ascii_alphanumeric())
}

fn cache_file(name: &str, network: bool) -> bool {
    let suffix = if network {
        let Some((hash, suffix)) = name
            .strip_prefix("index-net-")
            .and_then(|s| s.split_once('.'))
        else {
            return false;
        };
        if hash.len() != 16 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return false;
        }
        suffix
    } else {
        let Some(suffix) = name.strip_prefix("index.") else {
            return false;
        };
        suffix
    };
    if FILES
        .iter()
        .any(|f| f.strip_prefix("index.") == Some(suffix))
    {
        return true;
    }
    // Interrupted cache writes use <stem>.<pid>.<sequence>.tmp.
    suffix
        .strip_prefix("alt.")
        .unwrap_or(suffix)
        .strip_suffix(".tmp")
        .and_then(|s| s.split_once('.'))
        .is_some_and(|(pid, seq)| pid.parse::<u32>().is_ok() && seq.parse::<u64>().is_ok())
}

fn remove_files(dir: &Path, volume: bool) -> std::io::Result<()> {
    for item in fs::read_dir(dir)? {
        let item = item?;
        let name = item.file_name();
        let Some(name) = name.to_str() else { continue };
        if cache_file(name, false)
            || (!volume && cache_file(name, true))
            || (volume && matches!(name, "seen" | "seen.tmp"))
        {
            // Never follow a reparse point or remove anything recursively.
            if !item.file_type()?.is_file() {
                return Err(std::io::Error::other("Unexpected index cache entry"));
            }
            fs::remove_file(item.path())?;
        }
    }
    Ok(())
}

/// Explicit purge only. Includes the pre-volume cache and disconnected network shares.
pub(super) fn purge(base: &Path) -> std::io::Result<()> {
    let root = base
        .parent()
        .ok_or_else(|| std::io::Error::other("Missing index directory"))?;
    if !root.try_exists()? {
        return Ok(());
    }
    if !safe(root) || base.file_name().and_then(|n| n.to_str()) != Some("index.bin") {
        return Err(std::io::Error::other("Unexpected index location"));
    }
    let volumes = base.with_extension("volumes");
    if volumes.try_exists()? {
        if !safe(&volumes) {
            return Err(std::io::Error::other("Invalid volume cache directory"));
        }
        for item in fs::read_dir(&volumes)? {
            let item = item?;
            if !item.file_name().to_str().is_some_and(volume_key) {
                continue;
            }
            let dir = item.path();
            if !safe(&dir) {
                return Err(std::io::Error::other("Invalid volume cache entry"));
            }
            remove_files(&dir, true)?;
            let _ = fs::remove_dir(dir);
        }
        let _ = fs::remove_dir(volumes);
    }
    remove_files(root, false)
}

pub(super) fn prune(
    base: &Path,
    online: &[String],
    days: u32,
    now: u64,
    limit: u64,
) -> Vec<Offline> {
    let parent = base.with_extension("volumes");
    if !safe(&parent) {
        return vec![];
    }
    let mut entries = Vec::new();
    for entry in fs::read_dir(&parent).into_iter().flatten().flatten() {
        let dir = entry.path();
        let id = entry.file_name().to_string_lossy().into_owned();
        if !safe(&dir) || online.contains(&id) {
            continue;
        }
        let Some(last) = fs::read_to_string(dir.join("seen"))
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
        else {
            continue;
        };
        let age = now.saturating_sub(last) / 86400;
        let bytes = FILES
            .iter()
            .filter_map(|name| fs::symlink_metadata(dir.join(name)).ok())
            .map(|m| m.len())
            .sum();
        entries.push((
            last,
            Offline {
                id,
                days: age,
                bytes,
            },
        ));
    }
    entries.sort_by_key(|(last, _)| std::cmp::Reverse(*last));
    let mut left = limit.min(LIMIT);
    entries
        .into_iter()
        .filter_map(|(_, e)| {
            if e.days >= u64::from(days) || e.bytes > left {
                clear(&parent.join(&e.id));
                None
            } else {
                left -= e.bytes;
                Some(e)
            }
        })
        .collect()
}
/// Offline results are strings, never actionable SearchHits using stale drive letters.
pub(crate) struct Lookup {
    pub(super) dirs: Vec<PathBuf>,
    pub(super) query: String,
    pub(super) rules: iris_core::index::BuildRules,
}
impl Lookup {
    pub(crate) fn run(self, cancel: &std::sync::atomic::AtomicBool) -> Vec<String> {
        use iris_core::{index::Index, index_query::Query};
        let mut results = Vec::new();
        let q = Query::parse(&self.query, crate::platform::sys::clock());
        for dir in self.dirs {
            if cancel.load(std::sync::atomic::Ordering::Relaxed) || results.len() >= 32 {
                break;
            }
            if !safe(&dir) {
                continue;
            }
            let index = ["index.bin", "index.alt.bin"]
                .into_iter()
                .filter_map(|f| Index::open(&dir.join(f)).ok())
                .max_by_key(Index::built_at);
            let Some(index) = index else {
                continue;
            };
            if index.spelling() != self.rules.spelling
                || index.skipped_build_dirs() != self.rules.skip_build_dirs
                || index.excluded_hash() != self.rules.fingerprint()
            {
                continue;
            }
            let [root] = index.roots() else {
                continue;
            };
            let id = dir.file_name().unwrap_or_default().to_string_lossy();
            let device = id.chars().take(8).collect::<String>();
            for hit in index.find(&q, 32 - results.len(), false, 1) {
                if let Ok(path) = hit.path.strip_prefix(root) {
                    results.push(format!("{device}  ·  {}", path.display()));
                }
            }
        }
        results
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_index_retirement_skips_busy_and_unrelated_files() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let old = root.join("index.bin");
        let delta = root.join("index.delta");
        let keep = [
            folder(&old, "volume").unwrap().join("index.bin"),
            root.join("settings.json"),
            root.join("index-net-0123456789abcdef.bin"),
        ];
        for file in [&old, &delta].into_iter().chain(&keep) {
            fs::write(file, b"test").unwrap();
        }
        let busy = fs::File::open(&delta).unwrap();
        assert!(retire_legacy(&old).is_err());
        assert!(old.exists());
        drop(busy);
        retire_legacy(&old).unwrap();
        assert!(!old.exists() && !delta.exists());
        assert!(keep.iter().all(|p| p.exists()));
    }

    #[test]
    fn purge_only_removes_owned_cache_files() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let base = root.join("index.bin");
        let dir = folder(&base, "01234567-89ab-cdef-0123-456789abcdef-01234567-ntfs").unwrap();
        let other = folder(&base, "other").unwrap().join("index.bin");
        let keep = [
            other,
            root.join("settings.json"),
            root.join("index-net-invalid.bin"),
            dir.join("notes.txt"),
            root.join("index.hello.tmp"),
        ];
        let remove = [
            base.clone(),
            root.join("index.alt.bin"),
            root.join("index-net-0123456789abcdef.alt.bin"),
            root.join("index-net-0123456789abcdef.checkpoint"),
            dir.join("index.bin"),
            dir.join("index.delta"),
            root.join("index-net-0123456789abcdef.delta"),
            dir.join("index.12.34.tmp"),
            dir.join("seen"),
        ];
        for file in keep.iter().chain(&remove) {
            fs::write(file, b"sample").unwrap();
        }
        purge(&base).unwrap();
        assert!(remove.iter().all(|f| !f.exists()));
        assert!(keep.iter().all(|f| f.exists()));
        purge(&base).unwrap();
    }

    #[test]
    fn a_drive_returning_after_expiry_does_not_revive_its_cache() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = folder(&tmp.path().join("index.bin"), "disk").unwrap();
        seen(&dir, 1);
        fs::write(dir.join("index.bin"), b"old").unwrap();
        reconnect(&dir, 30 * 86400 + 1, 30);
        assert!(!dir.join("index.bin").exists());
        assert!(dir.join("seen").exists());
    }
    #[test]
    fn external_index_expiry_is_by_identity_and_never_deletes_unowned_files() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join("index.bin");
        for (id, day) in [("online", 1), ("expired", 1), ("recent", 2), ("new", 30)] {
            let dir = folder(&base, id).unwrap();
            seen(&dir, day * 86400);
            fs::write(dir.join("index.bin"), b"123").unwrap();
            fs::write(dir.join("keep.txt"), b"user").unwrap();
        }
        let active = ["online".to_owned()];
        let list = prune(&base, &active, 30, 31 * 86400, 6);
        assert_eq!(list.len(), 2);
        assert_eq!(list[1].days, 29);
        let dir = base.with_extension("volumes");
        assert!(!dir.join("expired/index.bin").exists());
        assert!(dir.join("expired/keep.txt").exists());
        let list = prune(&base, &active, 30, 31 * 86400, 3);
        assert_eq!(list[0].id, "new");
        assert!(dir.join("online/index.bin").exists());
        assert!(!dir.join("recent/index.bin").exists());
    }
}
