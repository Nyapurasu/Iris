//! The video conversion extension's pinned FFmpeg and FFprobe runtime.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Cursor, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui::{App, Global};
use rust_i18n::t;
use sevenz_rust2::{ArchiveReader, EntryDecision, Password};
use sha2::{Digest, Sha256};

use super::download_notice::{self, Install};

const RELEASE_VERSION: &str = "https://www.gyan.dev/ffmpeg/builds/release-version";
const MAX_DOWNLOAD: u64 = 40 * 1024 * 1024;

#[derive(serde::Deserialize)]
struct RuntimePackage {
    version: &'static str,
    download: &'static str,
    archive_dir: &'static str,
    package_size: u64,
    archive_hash: &'static str,
    ffmpeg_hash: &'static str,
    ffprobe_hash: &'static str,
}

#[expect(
    clippy::expect_used,
    reason = "the shipped manifest is checked in and tested"
)]
static PACKAGE: LazyLock<RuntimePackage> = LazyLock::new(|| {
    serde_json::from_str(include_str!(
        "../../assets/extensions/iris-video-conversion.json"
    ))
    .expect("video conversion runtime package")
});

fn root() -> Option<PathBuf> {
    crate::paths::local_dir().as_deref().map(cache_dir)
}

pub(crate) fn cache_dir(local_profile: &Path) -> PathBuf {
    local_profile.join("extensions").join("video-conversion")
}

fn runtime(root: &Path) -> PathBuf {
    root.join(format!("ffmpeg-{}-x64", PACKAGE.version))
}

pub(crate) fn status() -> String {
    format!("FFmpeg {}", PACKAGE.version)
}

pub(crate) struct Runtime {
    pub(crate) path: PathBuf,
    _lease: File,
}

pub(crate) fn enabled() -> bool {
    root().is_some_and(|root| installed_at(&root))
}

fn installed_at(root: &Path) -> bool {
    let dir = runtime(root);
    !disabled_marker(root).exists()
        && ["ffmpeg.exe", "ffprobe.exe"].into_iter().all(|name| {
            fs::symlink_metadata(dir.join(name)).is_ok_and(|file| file.file_type().is_file())
        })
}

pub(crate) fn size_label() -> String {
    let installed = root()
        .filter(|root| installed_at(root))
        .map_or_default(|root| {
            let dir = runtime(&root);
            ["ffmpeg.exe", "ffprobe.exe", "LICENSE", "README.txt"]
                .into_iter()
                .filter_map(|name| fs::symlink_metadata(dir.join(name)).ok())
                .filter(|file| file.file_type().is_file())
                .map(|file| file.len())
                .sum::<u64>()
        });
    if installed > 0 {
        t!(
            "video_convert.runtime_size",
            size = iris_core::format::format_size(installed)
        )
        .into_owned()
    } else {
        t!(
            "video_convert.package_size",
            size = iris_core::format::format_size(PACKAGE.package_size)
        )
        .into_owned()
    }
}

fn disabled_marker(root: &Path) -> PathBuf {
    root.with_file_name("video-conversion.disabled")
}

fn open_lease(root: &Path) -> io::Result<File> {
    let parent = root
        .parent()
        .ok_or_else(|| io::Error::other("Missing extensions directory"))?;
    fs::create_dir_all(parent)?;
    iris_core::session_cache::children(parent)?;
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.with_file_name("video-conversion.lock"))
}

pub(crate) fn prepare(cancel: &AtomicBool) -> io::Result<Runtime> {
    let root = root().ok_or_else(|| io::Error::other("LOCALAPPDATA"))?;
    acquire(&root, None, cancel)
}

fn acquire(root: &Path, bundled: Option<&[u8]>, cancel: &AtomicBool) -> io::Result<Runtime> {
    require_installed(root)?;
    let lease = open_lease(root)?;
    loop {
        check_cancelled(cancel)?;
        match lease.try_lock_shared() {
            Ok(()) => break,
            Err(fs::TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(50)),
            Err(fs::TryLockError::Error(error)) => return Err(error),
        }
    }
    require_installed(root)?;
    let path = prepare_at(root, bundled, cancel, None)?;
    Ok(Runtime {
        path,
        _lease: lease,
    })
}

fn require_installed(root: &Path) -> io::Result<()> {
    if installed_at(root) {
        Ok(())
    } else {
        Err(io::Error::other(
            t!("extensions.not_installed").into_owned(),
        ))
    }
}

fn exclusive_lease(root: &Path) -> io::Result<File> {
    let lease = open_lease(root)?;
    match lease.try_lock() {
        Ok(()) => Ok(lease),
        Err(fs::TryLockError::WouldBlock) => Err(io::Error::other(
            t!("video_convert.runtime_in_use").into_owned(),
        )),
        Err(fs::TryLockError::Error(error)) => Err(error),
    }
}

fn remove_at(root: &Path) -> io::Result<()> {
    let _lease = exclusive_lease(root)?;
    let marker = disabled_marker(root);
    let previously_disabled = marker.exists();
    if !previously_disabled {
        File::create_new(&marker)?;
    }
    if let Err(error) = iris_core::session_cache::remove(root)
        && error.kind() != io::ErrorKind::NotFound
    {
        if !previously_disabled {
            let _ = fs::remove_file(marker);
        }
        return Err(error);
    }
    Ok(())
}

fn install_at(root: &Path, bundled: Option<&[u8]>, progress: Option<&Install>) -> io::Result<()> {
    let _lease = exclusive_lease(root)?;
    prepare_at(root, bundled, &AtomicBool::new(false), progress)?;
    match fs::remove_file(disabled_marker(root)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Check,
    Install,
    Remove,
}

#[derive(Clone, Default)]
pub(crate) struct Management {
    pub(crate) busy: Option<Action>,
    pub(crate) feedback: Option<Result<String, String>>,
}

impl Global for Management {}

pub(crate) fn management(cx: &App) -> Management {
    cx.try_global::<Management>().cloned().unwrap_or_default()
}

pub(crate) fn manage(action: Action, cx: &mut App) {
    let state = cx.default_global::<Management>();
    if state.busy.is_some() {
        return;
    }
    state.busy = Some(action);
    state.feedback = None;
    cx.refresh_windows();
    let install = (action == Action::Install)
        .then(|| download_notice::begin("video-conversion", "video_convert.title", cx));
    let (send, received) = flume::bounded(1);
    crate::explorer::spawn_thread("video-extension", move || {
        let _activity = crate::uninstall::busy::Work::Files.hold();
        let result = run_management(action, install.as_ref()).map_err(|error| error.to_string());
        if let Some(install) = install {
            install.finish(result.is_ok());
        }
        let _ = send.send(result);
    });
    cx.spawn(async move |cx| {
        let feedback = received
            .recv_async()
            .await
            .unwrap_or_else(|error| Err(error.to_string()));
        cx.update(|cx| {
            let state = cx.default_global::<Management>();
            state.busy = None;
            state.feedback = Some(feedback);
            cx.refresh_windows();
        });
    })
    .detach();
}

fn run_management(action: Action, install: Option<&Install>) -> io::Result<String> {
    match action {
        Action::Check => {
            let release = crate::platform::windows::http::get_small_text(
                &format!("Iris/{}", crate::build_info::VERSION),
                RELEASE_VERSION,
                64,
                None,
            )
            .map_err(io::Error::other)?;
            let latest = release.trim();
            let version = release_number(latest)
                .ok_or_else(|| io::Error::other("Invalid FFmpeg release version"))?;
            let pinned = release_number(PACKAGE.version)
                .ok_or_else(|| io::Error::other("Invalid pinned FFmpeg version"))?;
            if version > pinned {
                Ok(t!("video_convert.new_release", version = latest).into_owned())
            } else {
                Ok(t!("video_convert.current_release").into_owned())
            }
        }
        Action::Install => {
            install_at(
                &root().ok_or_else(|| io::Error::other("LOCALAPPDATA"))?,
                None,
                install,
            )?;
            Ok(t!("video_convert.install_done").into_owned())
        }
        Action::Remove => {
            remove_at(&root().ok_or_else(|| io::Error::other("LOCALAPPDATA"))?)?;
            Ok(t!("video_convert.uninstalled").into_owned())
        }
    }
}

fn release_number(value: &str) -> Option<[u32; 3]> {
    let mut parts = value.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next().map_or(Some(0), |part| part.parse().ok())?;
    parts.next().is_none().then_some([major, minor, patch])
}

fn prepare_at(
    root: &Path,
    bundled: Option<&[u8]>,
    cancel: &AtomicBool,
    install: Option<&Install>,
) -> io::Result<PathBuf> {
    fs::create_dir_all(root)?;
    iris_core::session_cache::children(root)?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join("operation.lock"))?;
    loop {
        check_cancelled(cancel)?;
        match lock.try_lock() {
            Ok(()) => break,
            Err(fs::TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(50)),
            Err(fs::TryLockError::Error(error)) => return Err(error),
        }
    }

    let dir = runtime(root);
    let ffmpeg = dir.join("ffmpeg.exe");
    if matches!(valid_file(&ffmpeg, PACKAGE.ffmpeg_hash, cancel), Ok(true))
        && matches!(
            valid_file(&dir.join("ffprobe.exe"), PACKAGE.ffprobe_hash, cancel),
            Ok(true)
        )
    {
        return Ok(ffmpeg);
    }
    check_cancelled(cancel)?;

    let stage = tempfile::tempdir_in(root)?;
    let unpacked = stage.path().join("ffmpeg");
    fs::create_dir(&unpacked)?;
    if let Some(bytes) = bundled {
        unpack(Cursor::new(bytes), &unpacked, cancel)?;
    } else {
        let mut file = tempfile::tempfile_in(stage.path())?;
        let mut progress = install.map(|install| install.download(PACKAGE.package_size));
        crate::platform::http::get_resumed_via(
            PACKAGE.download,
            &mut file,
            &mut |done, total| {
                if let Some(report) = &mut progress {
                    report(done);
                }
                !cancel.load(Ordering::Relaxed)
                    && done <= MAX_DOWNLOAD
                    && total.is_none_or(|size| size <= MAX_DOWNLOAD)
            },
            None,
        )
        .map_err(io::Error::other)?;
        if let Some(install) = install {
            install.installing();
        }
        file.rewind()?;
        unpack(file, &unpacked, cancel)?;
    }
    check_cancelled(cancel)?;
    // Commit only a complete pair. A stale or incomplete runtime is retired under the same lock.
    match fs::rename(&dir, stage.path().join("previous")) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    fs::rename(unpacked, dir)?;
    Ok(ffmpeg)
}

fn unpack(mut archive: impl Read + Seek, dest: &Path, cancel: &AtomicBool) -> io::Result<()> {
    // Check the upstream archive before allowing any of its contents to become executable.
    if !matches_hash(&mut archive, PACKAGE.archive_hash, cancel)? {
        return Err(io::Error::other("FFmpeg archive SHA-256 mismatch"));
    }
    archive.rewind()?;
    let mut archive = ArchiveReader::new(archive, Password::empty()).map_err(io::Error::other)?;
    let mut extracted = 0;
    archive
        .for_each_entries_with_decision(|entry, source| {
            check_cancelled(cancel)?;
            let name = entry
                .name()
                .strip_prefix(PACKAGE.archive_dir)
                .and_then(|path| path.strip_prefix('/'));
            let target = match name {
                Some("bin/ffmpeg.exe") => "ffmpeg.exe",
                Some("bin/ffprobe.exe") => "ffprobe.exe",
                Some("LICENSE") => "LICENSE",
                Some("README.txt") => "README.txt",
                _ => return Ok(EntryDecision::Continue),
            };
            let mut file = File::create_new(dest.join(target))?;
            let mut buffer = vec![0; 64 * 1024];
            loop {
                check_cancelled(cancel)?;
                let n = source.read(&mut buffer)?;
                if n == 0 {
                    break;
                }
                file.write_all(&buffer[..n])?;
            }
            file.sync_all()?;
            extracted += 1;
            Ok(if extracted == 4 {
                EntryDecision::Stop
            } else {
                EntryDecision::Continue
            })
        })
        .map_err(io::Error::other)?;
    if extracted != 4 {
        return Err(io::Error::other("FFmpeg archive is incomplete"));
    }
    Ok(())
}

fn valid_file(path: &Path, expected: &str, cancel: &AtomicBool) -> io::Result<bool> {
    matches_hash(File::open(path)?, expected, cancel)
}

fn matches_hash(mut source: impl Read, expected: &str, cancel: &AtomicBool) -> io::Result<bool> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 64 * 1024];
    loop {
        check_cancelled(cancel)?;
        let n = source.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    Ok(iris_core::format::hex(&hasher.finalize()) == expected)
}

fn check_cancelled(cancel: &AtomicBool) -> io::Result<()> {
    if cancel.load(Ordering::Relaxed) {
        Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires IRIS_FFMPEG_TEST_ARCHIVE"]
    fn installs_and_repairs_the_pinned_tools_offline() {
        let bundle = fs::read(std::env::var_os("IRIS_FFMPEG_TEST_ARCHIVE").unwrap()).unwrap();
        let bundle = bundle.as_slice();
        let root = tempfile::tempdir().unwrap();
        let cancel = AtomicBool::new(false);
        let cache = root.path().join("video-conversion");
        let prepare = |archive| prepare_at(&cache, Some(archive), &cancel, None);

        let ffmpeg = prepare(bundle).unwrap();
        let ffprobe = ffmpeg.with_file_name("ffprobe.exe");
        assert!(valid_file(&ffmpeg, PACKAGE.ffmpeg_hash, &cancel).unwrap());
        assert!(valid_file(&ffprobe, PACKAGE.ffprobe_hash, &cancel).unwrap());
        assert!(ffmpeg.with_file_name("LICENSE").is_file());
        assert_eq!(prepare(b"invalid archive").unwrap(), ffmpeg);

        fs::write(&ffprobe, b"truncated executable").unwrap();
        assert!(prepare(b"invalid archive").is_err());
        assert_eq!(fs::read(&ffprobe).unwrap(), b"truncated executable");
        assert_eq!(prepare(bundle).unwrap(), ffmpeg);
        assert!(valid_file(&ffprobe, PACKAGE.ffprobe_hash, &cancel).unwrap());

        let held = acquire(&cache, Some(bundle), &cancel).unwrap();
        assert!(
            remove_at(&cache).is_err(),
            "a running converter holds the runtime"
        );
        drop(held);
        remove_at(&cache).unwrap();
        assert!(!cache.exists());
        assert!(disabled_marker(&cache).exists());
        assert!(acquire(&cache, Some(bundle), &cancel).is_err());
        install_at(&cache, Some(bundle), None).unwrap();
        assert!(!disabled_marker(&cache).exists());
        assert!(valid_file(&ffmpeg, PACKAGE.ffmpeg_hash, &cancel).unwrap());
    }

    #[test]
    fn unused_extension_is_absent_until_installed() {
        let profile = tempfile::tempdir().unwrap();
        let root = cache_dir(profile.path());
        assert!(!installed_at(&root));
        assert!(acquire(&root, None, &AtomicBool::new(false)).is_err());
        assert_eq!(profile.path().read_dir().unwrap().count(), 0);
    }

    #[test]
    fn checks_numeric_release_versions() {
        assert_eq!(release_number("9.1"), Some([9, 1, 0]));
        assert!(release_number("9.10") > release_number("9.2.3"));
        assert_eq!(release_number("9.1.0.1"), None);
        assert_eq!(release_number("ffmpeg-9.1"), None);
    }
}
