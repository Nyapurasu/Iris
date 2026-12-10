//! On-disk component state. The receipt is the atomic activation point. An interrupted download
//! or a failed update therefore leaves the previous payload available.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::os::windows::fs::OpenOptionsExt;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{ARCH, Component, MANIFEST_FORMAT, MAX_MANIFEST, Version};
use crate::platform::http::HttpError;
use crate::update_sig::{self, SigError};

const MAX_PAYLOAD: u64 = 512 * 1024 * 1024;
const MAX_RECEIPT: u64 = (MAX_MANIFEST as u64) * 12 + 512;
const FILE_SHARE_READ: u32 = 1;

#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error("component is being changed in another Iris process")]
    Busy,
    #[error("invalid component manifest or payload")]
    Invalid,
    #[error("incompatible component")]
    Incompatible,
    #[error("a newer component is already installed")]
    NewerInstalled,
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Http(#[from] HttpError),
}

#[derive(Clone, Deserialize, Serialize)]
struct Receipt {
    manifest: String,
    signature: String,
}

#[derive(Clone, Deserialize)]
struct Manifest {
    component: String,
    arch: String,
    abi: u32,
    version: [u32; 3],
    iris_min: String,
    iris_max_exclusive: String,
    size: u64,
    sha256: String,
}

#[derive(Clone)]
pub(crate) struct Release {
    manifest: Manifest,
    receipt: Receipt,
}

impl Release {
    pub(crate) fn version(&self) -> [u32; 3] {
        self.manifest.version
    }

    pub(crate) fn version_label(&self) -> String {
        let [major, minor, patch] = self.version();
        format!("{major}.{minor}.{patch}")
    }

    pub(crate) fn size(&self) -> u64 {
        self.manifest.size
    }

    pub(crate) fn compatible(&self, component: Component) -> bool {
        let manifest = &self.manifest;
        let Some(iris) = Version::parse(crate::build_info::VERSION) else {
            return false;
        };
        let min = Version::parse(&manifest.iris_min);
        let max = Version::parse(&manifest.iris_max_exclusive);
        manifest.abi == component.abi()
            && manifest.version >= [1, 4, 0]
            && min.is_some_and(|min| min <= iris)
            && max.is_some_and(|max| iris < max)
    }

    pub(crate) fn asset(&self, component: Component) -> String {
        format!(
            "iris-component-{}-{ARCH}-{}.dll",
            component.id(),
            self.version_label()
        )
    }
}

#[derive(Clone, Default)]
pub(crate) struct Snapshot {
    pub(crate) installed: Option<Release>,
    pub(crate) damaged: bool,
    pub(crate) cleanup_pending: bool,
    pub(crate) partial_download: bool,
}

type Verifier = dyn Fn(&[u8], &str, &str, &str) -> Result<(), SigError>;

// A portable debug bundle can carry a receipt signed by an ephemeral build-time key.
// Only installed archive receipts can use it. Downloads still use the official verifier.
#[cfg(debug_assertions)]
fn verify_preinstalled_archive(
    data: &[u8],
    signature: &str,
    asset: &str,
    version: &str,
) -> Result<(), SigError> {
    update_sig::verify(data, signature, asset, version).or_else(|error| {
        let key = option_env!("IRIS_PORTABLE_ARCHIVE_TEST_KEY").ok_or(error)?;
        update_sig::verify_with(&[key], data, signature, asset, version)
    })
}

pub(super) struct Store<'a> {
    dir: PathBuf,
    component: Component,
    verify: &'a Verifier,
}

impl Store<'static> {
    pub(super) fn local(component: Component) -> Result<Self, Error> {
        let root = crate::paths::local_dir().ok_or_else(|| io::Error::other("LOCALAPPDATA"))?;
        Ok(Self {
            dir: root.join("extensions").join(component.id()),
            component,
            verify: &update_sig::verify,
        })
    }
}

impl Store<'_> {
    fn lock(&self) -> Result<File, Error> {
        fs::create_dir_all(&self.dir)?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.dir.join("operation.lock"))?;
        match file.try_lock() {
            Ok(()) => Ok(file),
            Err(fs::TryLockError::WouldBlock) => Err(Error::Busy),
            Err(fs::TryLockError::Error(error)) => Err(error.into()),
        }
    }

    pub(super) fn release(&self, manifest: String, signature: String) -> Result<Release, Error> {
        self.validate(
            Receipt {
                manifest,
                signature,
            },
            self.verify,
        )
    }

    fn validate(&self, receipt: Receipt, verify: &Verifier) -> Result<Release, Error> {
        if receipt.manifest.len() > MAX_MANIFEST || receipt.signature.len() > MAX_MANIFEST {
            return Err(Error::Invalid);
        }
        verify(
            receipt.manifest.as_bytes(),
            &receipt.signature,
            &self.component.manifest_asset(),
            MANIFEST_FORMAT,
        )
        .map_err(|_invalid_data| Error::Invalid)?;
        let manifest: Manifest =
            serde_json::from_str(&receipt.manifest).map_err(|_invalid_data| Error::Invalid)?;
        if manifest.component != self.component.id()
            || manifest.arch != ARCH
            || manifest.size == 0
            || manifest.size > MAX_PAYLOAD
            || !digest_name(&manifest.sha256)
        {
            return Err(Error::Invalid);
        }
        Ok(Release { manifest, receipt })
    }

    fn installed(&self) -> Result<Option<Release>, Error> {
        self.receipt_at("installed.json")
    }
    fn receipt_at(&self, name: &str) -> Result<Option<Release>, Error> {
        let file = match File::open(self.dir.join(name)) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let mut bytes = Vec::new();
        file.take(MAX_RECEIPT + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_RECEIPT {
            return Err(Error::Invalid);
        }
        let receipt = serde_json::from_slice(&bytes).map_err(|_invalid_data| Error::Invalid)?;
        let verify = self.verify;
        #[cfg(debug_assertions)]
        let verify: &Verifier = if self.component == Component::ArchiveTools
            && option_env!("IRIS_PORTABLE_ARCHIVE_TEST_KEY").is_some()
            && crate::paths::is_portable()
        {
            &verify_preinstalled_archive
        } else {
            verify
        };
        self.validate(receipt, verify).map(Some)
    }

    fn payload(&self, release: &Release) -> PathBuf {
        self.dir.join(format!("{}.dll", release.manifest.sha256))
    }

    pub(super) fn has_receipt(&self) -> bool {
        self.dir.join("installed.json").is_file()
    }
    pub(super) fn pending_removal(&self) -> bool {
        self.dir.join("remove.request").is_file()
    }

    /// Share this OS lease while materializing or monitoring a private cached file.
    pub(super) fn cache_use(&self) -> Result<File, Error> {
        let file = match OpenOptions::new()
            .read(true)
            .open(self.dir.join("cache.lock"))
        {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                // Older installations create this file on first use. Serialize creation with removal.
                let _registration = self.lock()?;
                if self.pending_removal() || !self.has_receipt() {
                    return Err(Error::Busy);
                }
                self.cache_lock()?
            }
            Err(e) => return Err(e.into()),
        };
        file.try_lock_shared().map_err(|e| match e {
            fs::TryLockError::WouldBlock => Error::Busy,
            fs::TryLockError::Error(e) => Error::Io(e),
        })?;
        if self.pending_removal() || !self.has_receipt() {
            return Err(Error::Busy);
        }
        Ok(file)
    }
    pub(super) fn published_reader(&self) -> io::Result<File> {
        let file = OpenOptions::new()
            .read(true)
            .open(self.dir.join("cache.lock"))?;
        file.try_lock_shared().map_err(io::Error::from)?;
        Ok(file)
    }
    fn cache_lock(&self) -> io::Result<File> {
        OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.dir.join("cache.lock"))
    }

    pub(super) fn snapshot(&self) -> Result<Snapshot, Error> {
        let lock = if self.dir.try_exists()? {
            match self.lock() {
                Ok(lock) => Some(lock),
                Err(Error::Busy) => None,
                Err(Error::Io(error)) if error.kind() == io::ErrorKind::PermissionDenied => None,
                Err(error) => return Err(error),
            }
        } else {
            return Ok(Snapshot::default());
        };
        let mut local = Snapshot::default();
        if self.pending_removal() {
            if lock.is_some()
                && !self.has_receipt()
                && fs::read(self.dir.join("remove.request"))? == b"cache-cleared"
                && !self.cleanup(None, true)?
            {
                remove_if_exists(self.dir.join("cache.lock"))?;
                remove_if_exists(self.dir.join("remove.request"))?;
            } else {
                local.cleanup_pending = true;
            }
            return Ok(local);
        }
        match self.installed() {
            Ok(release) => {
                local.damaged = release.as_ref().is_some_and(|release| {
                    fs::metadata(self.payload(release)).map_or(true, |m| m.len() != release.size())
                });
                local.installed = release;
            }
            // Keep all payloads until the user repairs or removes an unreadable installation.
            Err(Error::Invalid) => {
                local.damaged = true;
                return Ok(local);
            }
            Err(error) => return Err(error),
        }
        if lock.is_some() {
            local.cleanup_pending = self.cleanup(local.installed.as_ref(), false)?;
            local.partial_download = fs::read_dir(&self.dir)?
                .filter_map(Result::ok)
                .any(|item| owned_file(&item.file_name().to_string_lossy(), ".part"));
        }
        Ok(local)
    }

    pub(super) fn active_payload(&self) -> Result<Option<PathBuf>, Error> {
        if self.pending_removal() {
            return Ok(None);
        }
        Ok(self
            .installed()?
            .filter(|release| release.compatible(self.component))
            .map(|release| self.payload(&release)))
    }

    pub(super) fn ready(&self) -> Result<Option<(PathBuf, File)>, Error> {
        self.verified(self.installed()?)
    }
    pub(super) fn maintenance_payload(&self) -> Result<Option<(PathBuf, File)>, Error> {
        if self.pending_removal()
            && let Some(release) = self.receipt_at("retiring.json")?
        {
            return self.verified(Some(release));
        }
        self.ready()
    }
    fn verified(&self, release: Option<Release>) -> Result<Option<(PathBuf, File)>, Error> {
        let Some(release) = release else {
            return Ok(None);
        };
        if !release.compatible(self.component) {
            return Ok(None);
        }
        let path = self.payload(&release);
        // Permit concurrent readers and prevent in-place changes/deletion while in use.
        let file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&path)?;
        verify_payload(&file, &release)?;
        Ok(Some((path, file)))
    }

    pub(super) fn install(
        &self,
        release: &Release,
        download: impl FnOnce(&mut File, u64) -> Result<(), HttpError>,
    ) -> Result<(), Error> {
        if !release.compatible(self.component) {
            return Err(Error::Incompatible);
        }
        let _lock = self.lock()?;
        if self.pending_removal() {
            return Err(Error::Busy);
        }
        match self.installed() {
            Ok(Some(local))
                if local.version() > release.version() && local.compatible(self.component) =>
            {
                return Err(Error::NewerInstalled);
            }
            Ok(_) | Err(Error::Invalid) => {}
            Err(error) => return Err(error),
        }
        let path = self.payload(release);
        if !File::open(&path).is_ok_and(|file| verify_payload(&file, release).is_ok()) {
            self.download(release, download)?;
        }
        self.cache_lock()?;
        let bytes = serde_json::to_vec(&release.receipt).map_err(io::Error::other)?;
        iris_core::fs::replace_file(
            &self.dir.join("installed.json"),
            &self.dir.join("installed.tmp"),
            bytes,
        )?;
        self.cleanup(Some(release), true)?;
        Ok(())
    }

    fn download(
        &self,
        release: &Release,
        download: impl FnOnce(&mut File, u64) -> Result<(), HttpError>,
    ) -> Result<(), Error> {
        let staging = self.dir.join(format!("{}.part", release.manifest.sha256));
        for item in fs::read_dir(&self.dir)? {
            let item = item?;
            if owned_file(&item.file_name().to_string_lossy(), ".part") && item.path() != staging {
                remove_if_exists(item.path())?;
            }
        }
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&staging)?;
        if file.metadata()?.len() > release.size() {
            file.set_len(0)?;
        }
        if file.metadata()?.len() != release.size() {
            download(&mut file, release.size())?;
        }
        if let Err(error) = verify_payload(&file, release) {
            drop(file);
            remove_if_exists(staging)?;
            return Err(error);
        }
        file.sync_all()?;
        drop(file);
        fs::rename(staging, self.payload(release))?;
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn remove(&self) -> Result<(), Error> {
        self.remove_with(|| Ok(()))
    }
    #[cfg(test)]
    pub(super) fn remove_with(&self, clean: impl FnOnce() -> io::Result<()>) -> Result<(), Error> {
        self.remove_when(
            false,
            |locked| {
                while locked() {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                crate::uninstall::busy::Choice::Ready
            },
            clean,
        )
        .map(|_| ())
    }
    /// Returns true when the feature was retired but cleanup must finish after existing users release it.
    pub(super) fn remove_when(
        &self,
        resume: bool,
        choose: impl FnOnce(&mut dyn FnMut() -> bool) -> crate::uninstall::busy::Choice,
        clean: impl FnOnce() -> io::Result<()>,
    ) -> Result<bool, Error> {
        use crate::uninstall::busy::Choice;
        let _lock = self.lock()?;
        let marker = self.dir.join("remove.request");
        if !marker.try_exists()? {
            if resume {
                return Ok(false);
            }
            fs::write(&marker, b"awaiting-choice")?;
        }
        let state = fs::read(&marker)?;
        if resume && state == b"awaiting-choice" {
            // Exiting the app with its prompt open never authorizes destructive cleanup.
            remove_if_exists(marker)?;
            return Ok(false);
        }
        let was_forced = state == b"forced";
        let cache = self.cache_lock()?;
        let mut exclusive = false;
        let mut try_exclusive = || -> io::Result<bool> {
            if !exclusive {
                match cache.try_lock() {
                    Ok(()) => exclusive = true,
                    Err(fs::TryLockError::WouldBlock) => {}
                    Err(fs::TryLockError::Error(e)) => return Err(e),
                }
            }
            Ok(exclusive)
        };
        let forced = if resume {
            cache.lock()?;
            was_forced
        } else {
            let mut error = None;
            let choice = choose(&mut || match try_exclusive() {
                Ok(acquired) => !acquired,
                Err(e) => {
                    error = Some(e);
                    false
                }
            });
            if let Some(e) = error {
                remove_if_exists(marker)?;
                return Err(e.into());
            }
            if choice == Choice::Cancel {
                remove_if_exists(marker)?;
                return Ok(false);
            }
            if choice == Choice::Force {
                fs::write(&marker, b"forced")?;
                if self.has_receipt() {
                    fs::rename(
                        self.dir.join("installed.json"),
                        self.dir.join("retiring.json"),
                    )?;
                }
                crate::uninstall::busy::cancel_archive_work();
                if !try_exclusive()? {
                    return Ok(true);
                }
            } else if !try_exclusive()? {
                // An existing clipboard reader can take a shared lease during the hand-off.
                cache.lock()?;
            }
            if choice == Choice::Ready {
                fs::write(&marker, b"approved")?;
            }
            choice == Choice::Force
        };
        if let Err(error) = clean() {
            if forced {
                log::warn!("Deferred archive cache cleanup: {error}");
                return Ok(true);
            }
            remove_if_exists(marker)?;
            return Err(error.into());
        }
        fs::write(self.dir.join("remove.request"), b"cache-cleared")?;
        remove_if_exists(self.dir.join("installed.json"))?;
        remove_if_exists(self.dir.join("installed.tmp"))?;
        remove_if_exists(self.dir.join("retiring.json"))?;
        let pending = self.cleanup(None, true)?;
        drop(cache);
        remove_if_exists(self.dir.join("cache.lock"))?;
        if !pending {
            remove_if_exists(self.dir.join("remove.request"))?;
        }
        Ok(false)
    }

    fn cleanup(&self, active: Option<&Release>, partials: bool) -> Result<bool, Error> {
        let active = active.map(|release| self.payload(release));
        let mut pending = false;
        for item in fs::read_dir(&self.dir)? {
            let item = item?;
            let name = item.file_name();
            let name = name.to_string_lossy();
            let path = item.path();
            if (owned_file(&name, ".dll") && Some(&path) != active.as_ref())
                || (partials && owned_file(&name, ".part"))
            {
                // Windows keeps a payload in use until the consumer releases it.
                pending |= remove_if_exists(path).is_err();
            }
        }
        Ok(pending)
    }
}

fn remove_if_exists(path: PathBuf) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn digest_name(name: &str) -> bool {
    name.len() == 64
        && name
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn owned_file(name: &str, suffix: &str) -> bool {
    name.strip_suffix(suffix).is_some_and(digest_name)
}

fn verify_payload(mut file: &File, release: &Release) -> Result<(), Error> {
    use std::io::Seek as _;
    if file.metadata()?.len() != release.size() {
        return Err(Error::Invalid);
    }
    file.rewind()?;
    let mut hash = Sha256::new();
    let mut reader = file.take(release.size() + 1);
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hash.update(&buffer[..read]);
    }
    if iris_core::format::hex(&hash.finalize()) == release.manifest.sha256 {
        Ok(())
    } else {
        Err(Error::Invalid)
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Seek as _, Write as _};

    use super::*;
    use crate::update_sig::tests::TestKey;

    #[cfg(debug_assertions)]
    #[test]
    #[ignore = "requires a staged portable debug bundle and its build-time signing key"]
    fn portable_debug_preinstall_accepts_only_the_local_receipt() {
        assert!(crate::paths::is_portable());
        let store = Store::local(Component::ArchiveTools).unwrap();
        let state = store.snapshot().unwrap();
        assert!(!state.damaged);
        let installed = state.installed.unwrap();
        assert!(installed.compatible(Component::ArchiveTools));
        let (payload, _lease) = store.ready().unwrap().unwrap();
        assert!(payload.starts_with(crate::paths::portable_dir().unwrap()));
        assert!(matches!(
            store.release(installed.receipt.manifest, installed.receipt.signature),
            Err(Error::Invalid)
        ));
    }

    #[test]
    #[ignore = "downloads the published Archive Tools release from GitHub"]
    fn archive_tools_installs_from_github() {
        let temp = tempfile::tempdir().unwrap();
        let component = Component::ArchiveTools;
        let store = Store {
            dir: temp.path().join(component.id()),
            component,
            verify: &update_sig::verify,
        };
        let release = super::super::fetch_release(component, &store)
            .unwrap()
            .expect("the signed Archive Tools manifest is published");
        assert!(release.compatible(component));
        assert!(store.snapshot().unwrap().installed.is_none());
        super::super::install_release(component, &store, &release, None).unwrap();
        assert_eq!(
            store.snapshot().unwrap().installed.unwrap().version(),
            release.version(),
        );
        assert!(store.ready().unwrap().is_some());
    }

    fn with_store(test: impl FnOnce(&Store<'_>, &TestKey)) {
        let dir = tempfile::tempdir().unwrap();
        let key = TestKey::new();
        let public = key.public();
        let verify = move |data: &[u8], signature: &str, asset: &str, version: &str| {
            update_sig::verify_with(&[&public], data, signature, asset, version)
        };
        let store = Store {
            dir: dir.path().join("archive-tools"),
            component: Component::ArchiveTools,
            verify: &verify,
        };
        test(&store, &key);
    }

    fn release(store: &Store<'_>, key: &TestKey, version: u32, data: &[u8]) -> Release {
        let manifest = serde_json::json!({
            "component": store.component.id(),
            "arch": ARCH,
            "abi": store.component.abi(),
            "version": [1, 4, version],
            "iris_min": "0.0.0",
            "iris_max_exclusive": "9999.0.0",
            "size": data.len(),
            "sha256": iris_core::format::hex(&Sha256::digest(data)),
        })
        .to_string();
        let signature = key.sign(
            manifest.as_bytes(),
            &store.component.manifest_asset(),
            MANIFEST_FORMAT,
        );
        store.release(manifest, signature).unwrap()
    }

    fn write_all(file: &mut File, data: &[u8]) -> Result<(), HttpError> {
        file.write_all(data).map_err(HttpError::Write)
    }

    #[test]
    fn installs_updates_and_retires_a_payload_after_its_reader_releases_it() {
        with_store(|store, key| {
            assert!(store.snapshot().unwrap().installed.is_none());
            assert!(!store.dir.exists(), "inspection must not create storage");
            let first = release(store, key, 0, b"first");
            store
                .install(&first, |file, _| write_all(file, b"first"))
                .unwrap();
            let (old_path, old_file) = store.ready().unwrap().unwrap();
            let update = release(store, key, 1, b"new");
            store
                .install(&update, |file, _| write_all(file, b"new"))
                .unwrap();
            assert!(old_path.exists());
            assert!(store.snapshot().unwrap().cleanup_pending);
            let (new_path, new_file) = store.ready().unwrap().unwrap();
            assert_eq!(fs::read(&new_path).unwrap(), b"new");
            drop(old_file);
            assert!(!store.snapshot().unwrap().cleanup_pending);
            assert!(!old_path.exists());
            store.remove().unwrap();
            assert!(store.ready().unwrap().is_none());
            assert!(new_path.exists());
            drop(new_file);
            assert!(!store.snapshot().unwrap().cleanup_pending);
            assert!(!new_path.exists());
        });
    }

    #[test]
    fn removing_cache_waits_for_users_and_failed_cleanup_can_be_retried() {
        with_store(|store, key| {
            let release = release(store, key, 0, b"payload");
            store
                .install(&release, |f, _| write_all(f, b"payload"))
                .unwrap();
            let lease = store.cache_use().unwrap();
            let dir = store.dir.clone();
            let (start, wait) = std::sync::mpsc::channel();
            let worker = std::thread::spawn(move || {
                let other = Store {
                    dir,
                    component: Component::ArchiveTools,
                    verify: &update_sig::verify,
                };
                start.send(()).unwrap();
                other.remove_with(|| Err(io::Error::other("recovery destination unavailable")))
            });
            wait.recv().unwrap();
            let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while !store.pending_removal() && std::time::Instant::now() < until {
                std::thread::yield_now();
            }
            assert!(store.pending_removal() && !worker.is_finished());
            assert!(store.cache_use().is_err());
            drop(lease);
            assert!(worker.join().unwrap().is_err());
            assert!(!store.pending_removal() && store.ready().unwrap().is_some());
            fs::write(store.dir.join("remove.request"), []).unwrap();
            let partial = store.dir.join(format!("{}.part", "a".repeat(64)));
            fs::write(&partial, b"incomplete").unwrap();
            store.remove().unwrap();
            assert!(!partial.exists() && !store.has_receipt() && !store.pending_removal());
            assert!(!store.dir.join("cache.lock").exists());
        });
    }

    #[test]
    fn force_retires_receipt_and_keeps_live_files_until_release() {
        use crate::uninstall::busy::Choice;
        with_store(|store, key| {
            let release = release(store, key, 0, b"installed");
            store
                .install(&release, |f, _| write_all(f, b"installed"))
                .unwrap();
            fs::write(store.dir.join("remove.request"), b"awaiting-choice").unwrap();
            assert!(
                !store
                    .remove_when(true, |_| unreachable!(), || panic!("no consent"))
                    .unwrap()
            );
            assert!(store.active_payload().unwrap().is_some());
            let lease = store.cache_use().unwrap();
            let reader = store.published_reader().unwrap();
            let cleaned = std::cell::Cell::new(false);
            assert!(
                !store
                    .remove_when(
                        false,
                        |locked| {
                            assert!(locked());
                            Choice::Cancel
                        },
                        || panic!("cancel must preserve cache")
                    )
                    .unwrap()
            );
            assert!(store.ready().unwrap().is_some());
            assert!(
                store
                    .remove_when(
                        false,
                        |locked| {
                            assert!(locked());
                            Choice::Force
                        },
                        || panic!("live cache must survive")
                    )
                    .unwrap()
            );
            assert!(store.active_payload().unwrap().is_none() && !store.has_receipt());
            assert!(store.maintenance_payload().unwrap().is_some());
            assert!(store.cache_use().is_err());
            assert!(store.snapshot().unwrap().cleanup_pending);
            drop((lease, reader));
            assert!(
                !store
                    .remove_when(
                        true,
                        |_| panic!("resume must not prompt"),
                        || {
                            cleaned.set(true);
                            Ok(())
                        }
                    )
                    .unwrap()
            );
            assert!(cleaned.get() && !store.pending_removal() && !store.payload(&release).exists());
            store
                .install(&release, |f, _| write_all(f, b"installed"))
                .unwrap();
            store
                .remove_when(
                    true,
                    |_| panic!("stale worker"),
                    || panic!("reinstalled cache"),
                )
                .unwrap();
            assert!(store.ready().unwrap().is_some());
        });
    }

    #[test]
    fn an_interrupted_or_corrupt_update_keeps_the_previous_version() {
        with_store(|store, key| {
            let first = release(store, key, 0, b"first");
            store
                .install(&first, |file, _| write_all(file, b"first"))
                .unwrap();
            let update = release(store, key, 1, b"second");
            let stopped = store.install(&update, |file, _| {
                write_all(file, b"sec")?;
                Err(HttpError::Stopped)
            });
            assert!(matches!(stopped, Err(Error::Http(HttpError::Stopped))));
            assert_eq!(
                store.installed().unwrap().unwrap().version(),
                first.version()
            );
            let corrupt = store.install(&update, |file, _| {
                assert_eq!(file.metadata().unwrap().len(), 3);
                file.seek(io::SeekFrom::End(0)).unwrap();
                write_all(file, b"BAD")
            });
            assert!(matches!(corrupt, Err(Error::Invalid)));
            assert_eq!(
                store.installed().unwrap().unwrap().version(),
                first.version()
            );
            store
                .install(&update, |file, _| {
                    assert_eq!(file.metadata().unwrap().len(), 0);
                    write_all(file, b"second")
                })
                .unwrap();
            assert_eq!(
                store.installed().unwrap().unwrap().version(),
                update.version()
            );
            assert!(matches!(
                store.install(&first, |_, _| panic!("downgrade must not download")),
                Err(Error::NewerInstalled)
            ));
        });
    }

    #[test]
    fn rejects_modified_manifests_incompatible_abi_and_concurrent_operations() {
        with_store(|store, key| {
            let signed = release(store, key, 0, b"first");
            let mut incompatible: serde_json::Value =
                serde_json::from_str(&signed.receipt.manifest).unwrap();
            incompatible["abi"] = 123.into();
            let text = incompatible.to_string();
            assert!(matches!(
                store.release(text.clone(), signed.receipt.signature),
                Err(Error::Invalid)
            ));
            let sig = key.sign(
                text.as_bytes(),
                &store.component.manifest_asset(),
                MANIFEST_FORMAT,
            );
            let release = store.release(text, sig).unwrap();
            assert!(matches!(
                store.install(&release, |_, _| panic!(
                    "incompatible package must not download"
                )),
                Err(Error::Incompatible)
            ));
            let lock = store.lock().unwrap();
            assert!(matches!(store.remove(), Err(Error::Busy)));
            drop(lock);
            store.remove().unwrap();
        });
    }
}
