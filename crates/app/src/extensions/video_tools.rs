//! The video conversion extension's pinned FFmpeg and FFprobe runtime.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Cursor, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui::{App, Global};
use rust_i18n::t;
use serde::{Deserialize, Serialize};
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum RuntimeMode {
    Bundled,
    Local {
        /// `None` resolves `ffmpeg.exe` and `ffprobe.exe` from system `PATH`.
        /// `Some(path)` uses an explicit local `ffmpeg.exe` path.
        #[serde(default)]
        path: Option<PathBuf>,
        /// Detected FFmpeg version token (e.g. `"7.1.1"`), if probed.
        #[serde(default)]
        version: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum InstalledKind {
    NotInstalled,
    Bundled,
    Local {
        configured: Option<PathBuf>,
        resolved: Option<PathBuf>,
        version: Option<String>,
    },
}

fn root() -> Option<PathBuf> {
    crate::paths::local_dir().as_deref().map(cache_dir)
}

pub(crate) fn cache_dir(local_profile: &Path) -> PathBuf {
    local_profile.join("extensions").join("video-conversion")
}

fn runtime(root: &Path) -> PathBuf {
    root.join(format!("ffmpeg-{}-x64", PACKAGE.version))
}

fn mode_file(root: &Path) -> PathBuf {
    root.join("mode.json")
}

pub(crate) fn bundled_version() -> &'static str {
    PACKAGE.version
}

pub(crate) fn bundled_package_size_label() -> String {
    t!(
        "video_convert.package_size",
        size = iris_core::format::format_size(PACKAGE.package_size)
    )
    .into_owned()
}

pub(crate) fn status() -> String {
    match installed_kind() {
        InstalledKind::Local {
            version: Some(version),
            ..
        } => t!("video_convert.local_status_version", version = version).into_owned(),
        InstalledKind::Local { version: None, .. } => t!("video_convert.local_status").into_owned(),
        InstalledKind::Bundled | InstalledKind::NotInstalled => {
            format!("FFmpeg {}", PACKAGE.version)
        }
    }
}

pub(crate) struct Runtime {
    pub(crate) path: PathBuf,
    _lease: File,
}

#[cfg(test)]
thread_local! {
    static TEST_INSTALL: std::cell::RefCell<Option<tempfile::TempDir>> = const { std::cell::RefCell::new(None) };
}

/// Exercise the real installation check without relying on a developer's
/// FFmpeg installation. Only UI discovery sees these inert marker files.
#[cfg(test)]
pub(crate) fn install_for_ui_test() {
    let root = tempfile::tempdir().unwrap();
    let dir = runtime(root.path());
    fs::create_dir(&dir).unwrap();
    for name in ["ffmpeg.exe", "ffprobe.exe"] {
        fs::write(dir.join(name), []).unwrap();
    }
    assert!(matches!(
        installed_kind_at(root.path()),
        InstalledKind::Bundled
    ));
    TEST_INSTALL.set(Some(root));
}

pub(crate) fn installed_kind() -> InstalledKind {
    #[cfg(test)]
    if let Some(kind) =
        TEST_INSTALL.with_borrow(|root| root.as_ref().map(|d| installed_kind_at(d.path())))
    {
        return kind;
    }
    root().map_or(InstalledKind::NotInstalled, |root| installed_kind_at(&root))
}

pub(crate) fn installed() -> bool {
    !matches!(installed_kind(), InstalledKind::NotInstalled)
}

pub(crate) fn enabled() -> bool {
    matches!(
        installed_kind(),
        InstalledKind::Bundled
            | InstalledKind::Local {
                resolved: Some(_),
                ..
            }
    )
}

fn bundled_installed_at(root: &Path) -> bool {
    let dir = runtime(root);
    ["ffmpeg.exe", "ffprobe.exe"].into_iter().all(|name| {
        fs::symlink_metadata(dir.join(name)).is_ok_and(|file| file.file_type().is_file())
    })
}

fn read_mode(root: &Path) -> Option<RuntimeMode> {
    if disabled_marker(root).exists() {
        return None;
    }
    if let Ok(bytes) = fs::read(mode_file(root))
        && let Ok(mode) = serde_json::from_slice::<RuntimeMode>(&bytes)
    {
        return Some(mode);
    }
    bundled_installed_at(root).then_some(RuntimeMode::Bundled)
}

fn write_mode(root: &Path, mode: &RuntimeMode) -> io::Result<()> {
    fs::create_dir_all(root)?;
    let bytes = serde_json::to_vec_pretty(mode).map_err(io::Error::other)?;
    iris_core::fs::replace_file(&mode_file(root), &root.join("mode.tmp"), bytes)
}

fn installed_kind_at(root: &Path) -> InstalledKind {
    match read_mode(root) {
        None => InstalledKind::NotInstalled,
        Some(RuntimeMode::Bundled) => {
            if bundled_installed_at(root) {
                InstalledKind::Bundled
            } else {
                InstalledKind::NotInstalled
            }
        }
        Some(RuntimeMode::Local { path, version }) => {
            let resolved = match &path {
                Some(path) => validate_local_ffmpeg(path).ok(),
                None => detect_local_ffmpeg(),
            };
            InstalledKind::Local {
                configured: path,
                resolved,
                version,
            }
        }
    }
}

pub(crate) fn normalize_local_ffmpeg(input: &Path) -> PathBuf {
    if input.is_dir() {
        input.join("ffmpeg.exe")
    } else {
        input.to_path_buf()
    }
}

pub(crate) fn validate_local_ffmpeg(candidate: &Path) -> io::Result<PathBuf> {
    let path = normalize_local_ffmpeg(candidate);
    if !path.is_absolute()
        || iris_core::remote::is_remote(&path)
        || !path
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("ffmpeg.exe"))
    {
        return Err(io::Error::other(
            t!("video_convert.local_invalid_path").into_owned(),
        ));
    }
    if !fs::metadata(&path).is_ok_and(|file| file.is_file()) {
        return Err(io::Error::other(
            t!("video_convert.local_not_found").into_owned(),
        ));
    }
    let ffprobe = path.with_file_name("ffprobe.exe");
    if !fs::metadata(&ffprobe).is_ok_and(|file| file.is_file()) {
        return Err(io::Error::other(
            t!("video_convert.local_missing_ffprobe").into_owned(),
        ));
    }
    Ok(path)
}

fn is_under_root(path: &Path, root: Option<&Path>) -> bool {
    root.is_some_and(|root| {
        path.ancestors()
            .any(|ancestor| iris_core::path::same(ancestor, root))
    })
}

pub(crate) fn detect_local_ffmpeg() -> Option<PathBuf> {
    let own_root = root();
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let candidate = dir.join("ffmpeg.exe");
        if is_under_root(&candidate, own_root.as_deref()) {
            continue;
        }
        if let Ok(valid) = validate_local_ffmpeg(&candidate) {
            return Some(valid);
        }
    }
    None
}

fn probe_local_version(ffmpeg: &Path) -> io::Result<Option<String>> {
    const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
    let mut command = std::process::Command::new(ffmpeg);
    #[cfg(windows)]
    crate::platform::sys::as_background_helper(&mut command);
    command
        .arg("-version")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    let mut child = command.spawn().map_err(|error| {
        log::debug!("Local ffmpeg spawn failed: {error}");
        io::Error::other(t!("video_convert.local_invalid").into_owned())
    })?;
    #[cfg(windows)]
    crate::platform::sys::end_with_arke(&child);
    let reader = child.stdout.take().map(|stdout| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let mut limited = stdout.take(4096);
            let _ = limited.read_to_end(&mut buf);
            let _ = io::copy(&mut limited.into_inner(), &mut io::sink());
            buf
        })
    });
    let deadline = std::time::Instant::now() + PROBE_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(25));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                if let Some(reader) = reader {
                    let _ = reader.join();
                }
                log::debug!("Local ffmpeg version probe timed out");
                return Err(io::Error::other(
                    t!("video_convert.local_invalid").into_owned(),
                ));
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                if let Some(reader) = reader {
                    let _ = reader.join();
                }
                log::debug!("Local ffmpeg wait failed: {error}");
                return Err(io::Error::other(
                    t!("video_convert.local_invalid").into_owned(),
                ));
            }
        }
    };
    let buf = reader
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default();
    if !status.success() {
        return Err(io::Error::other(
            t!("video_convert.local_invalid").into_owned(),
        ));
    }
    let text = String::from_utf8_lossy(&buf);
    let version = text
        .lines()
        .next()
        .and_then(|line| line.strip_prefix("ffmpeg version "))
        .and_then(|rest| rest.split_whitespace().next())
        .map(str::trim)
        .filter(|token| !token.is_empty() && token.len() <= 32)
        .map(ToOwned::to_owned);
    Ok(version)
}

pub(crate) fn size_label() -> String {
    let installed = root()
        .filter(|root| matches!(installed_kind_at(root), InstalledKind::Bundled))
        .map_or(0, |root| {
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
        bundled_package_size_label()
    }
}

pub(crate) fn detail_label() -> (String, bool) {
    match installed_kind() {
        InstalledKind::Local {
            configured,
            resolved,
            ..
        } => match (configured, resolved) {
            (None, Some(path)) => (
                t!(
                    "video_convert.local_path_auto",
                    path = path.display().to_string()
                )
                .into_owned(),
                false,
            ),
            (Some(_), Some(path)) => (path.display().to_string(), false),
            (_, None) => (t!("video_convert.local_missing").into_owned(), true),
        },
        InstalledKind::Bundled | InstalledKind::NotInstalled => (size_label(), false),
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
    let path = match read_mode(root) {
        Some(RuntimeMode::Local { path, .. }) => match path {
            Some(explicit) => validate_local_ffmpeg(&explicit)?,
            None => detect_local_ffmpeg().ok_or_else(|| {
                io::Error::other(t!("video_convert.local_not_found").into_owned())
            })?,
        },
        Some(RuntimeMode::Bundled) => {
            if !bundled_installed_at(root) {
                return Err(io::Error::other(
                    t!("extensions.not_installed").into_owned(),
                ));
            }
            prepare_at(root, bundled, cancel, None)?
        }
        None => {
            return Err(io::Error::other(
                t!("extensions.not_installed").into_owned(),
            ));
        }
    };
    Ok(Runtime {
        path,
        _lease: lease,
    })
}

fn require_installed(root: &Path) -> io::Result<()> {
    if read_mode(root).is_some() && !matches!(installed_kind_at(root), InstalledKind::NotInstalled)
    {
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

fn install_bundled_at(
    root: &Path,
    bundled: Option<&[u8]>,
    progress: Option<&Install>,
) -> io::Result<()> {
    let _lease = exclusive_lease(root)?;
    prepare_at(root, bundled, &AtomicBool::new(false), progress)?;
    write_mode(root, &RuntimeMode::Bundled)?;
    match fs::remove_file(disabled_marker(root)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn install_local_at(root: &Path, custom_path: Option<&Path>, probe: bool) -> io::Result<PathBuf> {
    let _lease = exclusive_lease(root)?;
    let ffmpeg = match custom_path {
        Some(path) => validate_local_ffmpeg(path)?,
        None => detect_local_ffmpeg()
            .ok_or_else(|| io::Error::other(t!("video_convert.local_not_found").into_owned()))?,
    };
    let version = if probe {
        probe_local_version(&ffmpeg)?
    } else {
        None
    };
    // Remove any previously bundled runtime so selecting local FFmpeg never keeps an unused copy.
    if let Err(error) = iris_core::session_cache::remove(&runtime(root))
        && error.kind() != io::ErrorKind::NotFound
    {
        return Err(error);
    }
    write_mode(
        root,
        &RuntimeMode::Local {
            path: custom_path.map(|_| ffmpeg.clone()),
            version,
        },
    )?;
    match fs::remove_file(disabled_marker(root)) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    Ok(ffmpeg)
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Action {
    Check,
    InstallBundled,
    InstallLocal(Option<PathBuf>),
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
    state.busy = Some(action.clone());
    state.feedback = None;
    cx.refresh_windows();
    let install = matches!(action, Action::InstallBundled)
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
            if let InstalledKind::Local { configured, .. } = installed_kind() {
                let ffmpeg = match configured.as_deref() {
                    Some(path) => validate_local_ffmpeg(path)?,
                    None => detect_local_ffmpeg().ok_or_else(|| {
                        io::Error::other(t!("video_convert.local_not_found").into_owned())
                    })?,
                };
                let version = probe_local_version(&ffmpeg)?;
                if let Some(root) = root()
                    && let Ok(_lease) = exclusive_lease(&root)
                {
                    let _ = write_mode(
                        &root,
                        &RuntimeMode::Local {
                            path: configured,
                            version: version.clone(),
                        },
                    );
                }
                return Ok(match version {
                    Some(version) => {
                        t!("video_convert.local_ready", version = version).into_owned()
                    }
                    None => t!("video_convert.local_ready_plain").into_owned(),
                });
            }
            let release = crate::platform::http::get_small_text(
                &format!("Iris/{}", crate::build_info::VERSION),
                RELEASE_VERSION,
                64,
                None,
            )
            .map_err(io::Error::other)?;
            let latest = release.trim();
            let version = release_number(latest)
                .ok_or_else(|| io::Error::other("Invalid FFmpeg release version"))?;
            if release_number(PACKAGE.version).is_some_and(|current| version > current) {
                Ok(t!("video_convert.new_release", version = latest).into_owned())
            } else {
                Ok(t!("video_convert.current_release").into_owned())
            }
        }
        Action::InstallBundled => {
            install_bundled_at(
                &root().ok_or_else(|| io::Error::other("LOCALAPPDATA"))?,
                None,
                install,
            )?;
            Ok(t!("video_convert.install_done").into_owned())
        }
        Action::InstallLocal(path) => {
            install_local_at(
                &root().ok_or_else(|| io::Error::other("LOCALAPPDATA"))?,
                path.as_deref(),
                true,
            )?;
            Ok(t!("video_convert.local_install_done").into_owned())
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
        install_bundled_at(&cache, Some(bundle), None).unwrap();
        assert!(!disabled_marker(&cache).exists());
        assert!(valid_file(&ffmpeg, PACKAGE.ffmpeg_hash, &cancel).unwrap());
    }

    #[test]
    fn unused_extension_is_absent_until_installed() {
        let profile = tempfile::tempdir().unwrap();
        let root = cache_dir(profile.path());
        assert_eq!(installed_kind_at(&root), InstalledKind::NotInstalled);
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

    #[test]
    fn local_mode_installs_without_bundling_and_prepares_local_path() {
        let profile = tempfile::tempdir().unwrap();
        let root = cache_dir(profile.path());
        let local_bin = tempfile::tempdir().unwrap();
        let ffmpeg = local_bin.path().join("ffmpeg.exe");
        let ffprobe = local_bin.path().join("ffprobe.exe");
        fs::write(&ffmpeg, b"local-ffmpeg").unwrap();
        fs::write(&ffprobe, b"local-ffprobe").unwrap();

        let chosen = install_local_at(&root, Some(&ffmpeg), false).unwrap();
        assert_eq!(chosen, ffmpeg);
        assert!(mode_file(&root).is_file());
        assert!(
            !runtime(&root).exists(),
            "local mode must not create or download bundled FFmpeg"
        );
        assert_eq!(
            installed_kind_at(&root),
            InstalledKind::Local {
                configured: Some(ffmpeg.clone()),
                resolved: Some(ffmpeg.clone()),
                version: None,
            }
        );

        let prepared = acquire(&root, None, &AtomicBool::new(false)).unwrap();
        assert_eq!(prepared.path, ffmpeg);
        drop(prepared);

        remove_at(&root).unwrap();
        assert_eq!(installed_kind_at(&root), InstalledKind::NotInstalled);
        assert!(
            ffmpeg.is_file(),
            "uninstalling must never delete user's local ffmpeg.exe"
        );
        assert!(
            ffprobe.is_file(),
            "uninstalling must never delete user's local ffprobe.exe"
        );
    }

    #[test]
    fn local_mode_rejects_missing_ffprobe_and_remote_paths() {
        let dir = tempfile::tempdir().unwrap();
        let ffmpeg = dir.path().join("ffmpeg.exe");
        fs::write(&ffmpeg, b"local-ffmpeg").unwrap();
        assert!(validate_local_ffmpeg(&ffmpeg).is_err());

        let wrong_name = dir.path().join("other.exe");
        fs::write(&wrong_name, b"x").unwrap();
        fs::write(dir.path().join("ffprobe.exe"), b"x").unwrap();
        assert!(validate_local_ffmpeg(&wrong_name).is_err());
        assert!(validate_local_ffmpeg(Path::new(r"ffmpeg.exe")).is_err());
        assert!(validate_local_ffmpeg(Path::new(r"\\server\share\ffmpeg.exe")).is_err());

        assert_eq!(validate_local_ffmpeg(dir.path()).unwrap(), ffmpeg);
        assert_eq!(validate_local_ffmpeg(&ffmpeg).unwrap(), ffmpeg);
    }

    #[test]
    fn existing_bundled_install_without_mode_file_remains_bundled() {
        let profile = tempfile::tempdir().unwrap();
        let root = cache_dir(profile.path());
        let dir = runtime(&root);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("ffmpeg.exe"), b"bundled-ffmpeg").unwrap();
        fs::write(dir.join("ffprobe.exe"), b"bundled-ffprobe").unwrap();

        assert_eq!(installed_kind_at(&root), InstalledKind::Bundled);
    }
}
