use std::fs::{self, File, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::manifest::{self, Installed, MANIFEST, MAX_MANIFEST, Manifest};

mod archive;
pub(super) mod runtime_image;

const INDEX: &str = ".active.json";
const VERSIONS: &str = ".versions";

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
enum Revision {
    #[default]
    Original,
    OriginalDigest(String),
    Digest(String),
}

impl Revision {
    fn directory(&self, folder: &Path) -> io::Result<PathBuf> {
        match self {
            Self::Original | Self::OriginalDigest(_) => Ok(folder.to_owned()),
            Self::Digest(digest)
                if digest.len() == 64
                    && digest
                        .bytes()
                        .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f')) =>
            {
                let versions = folder.join(VERSIONS);
                manifest::plain(&versions, true)?;
                Ok(versions.join(digest))
            }
            Self::Digest(_) => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid revision",
            )),
        }
    }

    fn inspect(&self, folder: &Path, id: &str) -> io::Result<Installed> {
        let installed = Installed::inspect(self.directory(folder)?, id)?;
        if let Self::Digest(digest) | Self::OriginalDigest(digest) = self
            && installed.package != *digest
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "plugin revision changed",
            ));
        }
        Ok(installed)
    }
}

#[derive(Default, Deserialize, Serialize)]
struct Active {
    current: Revision,
    previous: Option<Revision>,
    #[serde(default)]
    trial: bool,
}

impl Active {
    fn read(folder: &Path) -> io::Result<Self> {
        manifest::plain(folder, true)?;
        let index = folder.join(INDEX);
        match manifest::plain(&index, false) {
            Ok(()) => {
                let mut data = Vec::new();
                File::open(index)?.take(1025).read_to_end(&mut data)?;
                if data.len() > 1024 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "oversize plugin index",
                    ));
                }
                Ok(serde_json::from_slice(&data)?)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error),
        }
    }

    fn write(&self, root: &Path, folder: &Path) -> Result<()> {
        let stage = Stage::new(root)?;
        iris_core::fs::replace_file(
            &folder.join(INDEX),
            &stage.0.join("index"),
            serde_json::to_vec(self)?,
        )?;
        Ok(())
    }
}

pub(super) fn inspect(folder: &Path, id: &str) -> io::Result<Installed> {
    Active::read(folder)?.current.inspect(folder, id)
}

/// Commit the first package with one rename. Updating is a separate user action.
pub(super) fn install_zip(root: &Path, source: &Path) -> Result<String> {
    install_staged(root, |stage| archive::stage(source, &stage.0))
}

#[cfg(test)]
pub(super) fn install(root: &Path, source: &Path) -> Result<String> {
    install_staged(root, |stage| stage.copy(source))
}

fn install_staged(
    root: &Path,
    prepare: impl FnOnce(&Stage) -> Result<Installed>,
) -> Result<String> {
    let _lock = lock(root)?;
    let stage = Stage::new(root)?;
    let candidate = prepare(&stage)?;
    let id = candidate.manifest.id;
    fs::rename(&stage.0, root.join(&id))?;
    Ok(id)
}

/// Publish both the new active and previous revision in a single atomic write.
pub(super) fn update(root: &Path, source: &Path, id: &str, expected: &str) -> Result<()> {
    let _lock = lock(root)?;
    let folder = plugin_folder(root, id)?;
    let state = Active::read(&folder)?;
    let current = state.current.inspect(&folder, id)?;
    if current.package != expected {
        return Err("the installed plugin changed while the update was being selected".into());
    }
    let pending = Stage::new(root)?;
    let candidate = pending.copy(source)?;
    if candidate.manifest.id != id {
        return Err("the update belongs to another plugin".into());
    }
    if candidate.package == current.package {
        return Err("this version is already installed".into());
    }
    let versions = folder.join(VERSIONS);
    fs::create_dir_all(&versions)?;
    manifest::plain(&versions, true)?;
    let revision = Revision::Digest(candidate.package);
    let path = revision.directory(&folder)?;
    match fs::rename(&pending.0, &path) {
        Ok(()) => {}
        Err(error) if revision.inspect(&folder, id).is_ok() => drop(error),
        Err(error) => return Err(error.into()),
    }
    let previous = match state.current {
        Revision::Original => Revision::OriginalDigest(current.package),
        revision => revision,
    };
    let next = Active {
        current: revision,
        previous: Some(previous),
        trial: true,
    };
    next.write(root, &folder)?;
    if let Some(discard @ Revision::Digest(_)) = state.previous
        && Some(&discard) != next.previous.as_ref()
        && discard != next.current
        && let Ok(path) = discard.directory(&folder)
        && manifest::plain(&path, true).is_ok()
    {
        let _ = fs::remove_dir_all(path);
    }
    Ok(())
}

/// Restore verified previous bytes even if the active revision cannot be read.
/// Keep the displaced revision as a second choice when it is still intact.
pub(super) fn rollback(root: &Path, id: &str) -> Result<()> {
    let _lock = lock(root)?;
    let folder = plugin_folder(root, id)?;
    let state = Active::read(&folder)?;
    let previous = state.previous.ok_or("no previous version is available")?;
    previous.inspect(&folder, id)?.manifest.compatibility()?;
    let next = Active {
        current: previous,
        previous: state
            .current
            .inspect(&folder, id)
            .is_ok()
            .then_some(state.current),
        trial: false,
    };
    next.write(root, &folder)
}

/// Confirm the first successful start of an update, or restore its verified predecessor.
/// The identity guard prevents an old worker from changing a newer catalog revision.
pub(super) fn finish_trial(plugin: &Installed, ready: bool) -> Result<bool> {
    let Some(versions) = plugin
        .directory
        .parent()
        .filter(|path| path.file_name().is_some_and(|name| name == VERSIONS))
    else {
        return Ok(false);
    };
    let Some(folder) = versions.parent() else {
        return Ok(false);
    };
    let Some(root) = folder.parent() else {
        return Ok(false);
    };
    let mut state = Active::read(folder)?;
    if !state.trial {
        return Ok(false);
    }
    let _lock = lock(root)?;
    state = Active::read(folder)?;
    if !state.trial || state.current != Revision::Digest(plugin.package.clone()) {
        return Ok(false);
    }
    state.trial = false;
    if !ready {
        let previous = state
            .previous
            .take()
            .ok_or("no previous version is available")?;
        previous
            .inspect(folder, &plugin.manifest.id)?
            .manifest
            .compatibility()?;
        state.current = previous;
    }
    state.write(root, folder)?;
    Ok(!ready)
}

pub(super) fn record_trial(plugin: &Installed, ready: bool) -> bool {
    finish_trial(plugin, ready).unwrap_or_else(|error| {
        log::warn!(
            "Could not finalize plugin {} update: {error}",
            plugin.manifest.id
        );
        false
    })
}

pub(super) fn can_rollback(folder: &Path) -> bool {
    Active::read(folder).is_ok_and(|active| active.previous.is_some())
}

fn lock(root: &Path) -> io::Result<File> {
    fs::create_dir_all(root)?;
    manifest::plain(root, true)?;
    crate::platform::plugins::lock_packages(&root.join(".package-lock"))
}

fn plugin_folder(root: &Path, id: &str) -> io::Result<PathBuf> {
    if !manifest::valid_id(id) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid plugin ID",
        ));
    }
    let path = root.join(id);
    manifest::plain(&path, true)?;
    Ok(path)
}

struct Stage(PathBuf);

impl Stage {
    fn new(root: &Path) -> io::Result<Self> {
        use std::sync::atomic::{AtomicUsize, Ordering};

        static NEXT: AtomicUsize = AtomicUsize::new(0);
        loop {
            let serial = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = root.join(format!(".install-{}-{serial}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
    }

    fn copy(&self, source: &Path) -> Result<Installed> {
        if fs::symlink_metadata(source)?.is_dir() {
            copy_into(source, &self.0)
        } else {
            archive::stage(source, &self.0)
        }
    }
}

pub(super) fn copy_into(source: &Path, target: &Path) -> Result<Installed> {
    manifest::plain(source, true)?;
    manifest::plain(target, true)?;
    copy_bounded(&source.join(MANIFEST), &target.join(MANIFEST), MAX_MANIFEST)?;
    let candidate = Manifest::read(target)?;
    candidate.compatibility()?;
    copy_bounded(
        &source.join(&candidate.library),
        &target.join(&candidate.library),
        candidate.runtime.byte_limit(),
    )?;
    Ok(Installed::inspect(target.to_owned(), &candidate.id)?)
}

impl Drop for Stage {
    fn drop(&mut self) {
        if manifest::plain(&self.0, true).is_ok() {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

fn copy_bounded(source: &Path, target: &Path, limit: u64) -> io::Result<()> {
    manifest::plain(source, false)?;
    write_bounded(File::open(source)?, target, limit)?;
    Ok(())
}

fn write_bounded(source: impl io::Read, target: &Path, limit: u64) -> io::Result<u64> {
    let mut target = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(target)?;
    let written = io::copy(&mut source.take(limit + 1), &mut target)?;
    if written > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "plugin file exceeds its size limit",
        ));
    }
    target.flush()?;
    target.sync_all()?;
    Ok(written)
}

pub(super) fn uninstall(root: &Path, id: &str) -> io::Result<()> {
    let _lock = lock(root)?;
    fs::remove_dir_all(plugin_folder(root, id)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use manifest::Runtime;
    use serde_json::json;
    use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

    fn zip_fixture(path: &Path, entries: &[(&str, &[u8])]) {
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        let mut writer = ZipWriter::new(File::create(path).unwrap());
        for &(name, bytes) in entries {
            writer.start_file(name, options).unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.finish().unwrap();
    }

    fn wasm_manifest(id: &str, version: &str, api_version: u32) -> String {
        json!({
            "id": id, "name": "ZIP fixture", "version": version,
            "runtime": "wasm", "architecture": "wasm32",
            "api_version": api_version, "library": "fixture.wasm"
        })
        .to_string()
    }

    #[test]
    fn plugin_zip_installs_both_runtimes_with_the_same_layout() {
        let temp = tempfile::tempdir().unwrap();
        let installed = temp.path().join("installed");
        let native = temp.path().join("native.ZIP");
        let module_zip = temp.path().join("wasm.zip");
        let native_manifest = json!({
            "id": "org.arke.zip-native", "name": "Native ZIP fixture", "version": "1.0.0",
            "runtime": "native", "architecture": std::env::consts::ARCH,
            "api_version": iris_plugin_api::process::VERSION, "library": "fixture.exe"
        });
        let wasm_id = "org.arke.zip-wasm";
        let module_manifest = wasm_manifest(wasm_id, "1.0.0", iris_plugin_api::ABI_VERSION);
        zip_fixture(
            &native,
            &[
                ("fixture.exe", b"native bytes"),
                (MANIFEST, native_manifest.to_string().as_bytes()),
            ],
        );
        zip_fixture(
            &module_zip,
            &[
                (MANIFEST, module_manifest.as_bytes()),
                ("fixture.wasm", b"wasm bytes"),
            ],
        );
        for (path, runtime) in [(&native, Runtime::Native), (&module_zip, Runtime::Wasm)] {
            let id = install_zip(&installed, path).unwrap();
            let plugin = inspect(&installed.join(&id), &id).unwrap();
            assert_eq!(plugin.manifest.runtime, runtime);
            assert!(plugin.verified_entry().is_ok());
        }
        assert_eq!(manifest::discover(&installed).unwrap().plugins.len(), 2);
    }

    #[test]
    fn plugin_zip_update_checks_compatibility_and_keeps_rollback() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("installed");
        let id = "org.arke.zip-update";
        let first = package_at(temp.path(), "first", id, "1.0.0");
        let next = temp.path().join("next.zip");
        install(&root, &first).unwrap();
        let folder = root.join(id);
        let previous = inspect(&folder, id).unwrap();
        let wrong = wasm_manifest(id, "2.0.0", iris_plugin_api::ABI_VERSION + 1);
        zip_fixture(
            &next,
            &[
                (MANIFEST, wrong.as_bytes()),
                ("fixture.wasm", b"wrong version"),
            ],
        );
        let error = update(&root, &next, id, &previous.package).unwrap_err();
        assert!(error.to_string().contains("Plugin API v"), "{error}");
        assert_eq!(inspect(&folder, id).unwrap().package, previous.package);
        assert!(!can_rollback(&folder));

        let correct = wasm_manifest(id, "2.0.0", iris_plugin_api::ABI_VERSION);
        zip_fixture(
            &next,
            &[
                (MANIFEST, correct.as_bytes()),
                ("fixture.wasm", b"new version"),
            ],
        );
        update(&root, &next, id, &previous.package).unwrap();
        assert_eq!(
            inspect(&folder, id).unwrap().verified_entry().unwrap(),
            b"new version"
        );
        rollback(&root, id).unwrap();
        assert_eq!(inspect(&folder, id).unwrap().package, previous.package);
    }

    #[test]
    fn plugin_zip_rejects_extra_paths_and_oversize_entries() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("installed");
        let archive = temp.path().join("invalid.zip");
        let id = "org.arke.zip-invalid";
        let manifest = wasm_manifest(id, "1.0.0", iris_plugin_api::ABI_VERSION);
        let json = (MANIFEST, manifest.as_bytes());
        zip_fixture(
            &archive,
            &[json, ("fixture.wasm", b"wasm"), ("extra.txt", b"extra")],
        );
        assert!(install(&root, &archive).is_err());
        zip_fixture(&archive, &[json, ("subdir/fixture.wasm", b"nested wasm")]);
        assert!(install(&root, &archive).is_err());
        let oversized = vec![0; usize::try_from(Runtime::Wasm.byte_limit()).unwrap() + 1];
        zip_fixture(&archive, &[json, ("fixture.wasm", &oversized)]);
        assert!(install(&root, &archive).is_err());
        assert!(!root.join(id).exists());
        assert!(
            !fs::read_dir(&root)
                .unwrap()
                .flatten()
                .any(|entry| entry.file_type().unwrap().is_dir())
        );
    }

    #[test]
    fn installing_never_replaces_an_existing_plugin() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("installed");
        let source = temp.path().join("source");
        fs::create_dir(&source).unwrap();
        let data = serde_json::json!({
            "id": "org.arke.test",
            "name": "Test",
            "version": "1.0.0",
            "architecture": std::env::consts::ARCH,
            "api_version": iris_plugin_api::process::VERSION,
            "library": "fixture.exe"
        });
        fs::write(source.join(MANIFEST), data.to_string()).unwrap();
        fs::write(source.join("fixture.exe"), b"first").unwrap();
        assert!(install_zip(&root, &source).is_err());
        assert_eq!(install(&root, &source).unwrap(), "org.arke.test");
        fs::write(source.join("fixture.exe"), b"second").unwrap();
        assert!(install(&root, &source).is_err());
        assert_eq!(
            fs::read(root.join("org.arke.test").join("fixture.exe")).unwrap(),
            b"first"
        );
        let scanned = manifest::discover(&root).unwrap();
        assert_eq!(scanned.plugins.len(), 1);
        assert!(scanned.plugins[0].verified_entry().is_ok());
        fs::write(root.join("org.arke.test").join("fixture.exe"), b"changed").unwrap();
        assert!(scanned.plugins[0].verified_entry().is_err());
        uninstall(&root, "org.arke.test").unwrap();
        assert!(manifest::discover(&root).unwrap().plugins.is_empty());
    }

    fn package_at(parent: &Path, folder: &str, id: &str, version: &str) -> PathBuf {
        let source = parent.join(folder);
        fs::create_dir(&source).unwrap();
        let manifest = serde_json::json!({
            "id": id, "name": "Update fixture", "version": version,
            "runtime": "wasm", "architecture": "wasm32",
            "api_version": iris_plugin_api::ABI_VERSION, "library": "fixture.wasm"
        });
        fs::write(source.join(MANIFEST), manifest.to_string()).unwrap();
        fs::write(source.join("fixture.wasm"), version).unwrap();
        source
    }

    #[test]
    fn updates_commit_a_separate_revision_and_roll_back_verified_bytes() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("installed");
        let id = "org.arke.update";
        let first = package_at(temp.path(), "first", id, "1.0.0");
        let second = package_at(temp.path(), "second", id, "2.0.0");
        install(&root, &first).unwrap();
        let folder = root.join(id);
        let old = inspect(&folder, id).unwrap();

        update(&root, &second, id, &old.package).unwrap();
        let updated = inspect(&folder, id).unwrap();
        assert_eq!(updated.manifest.version, "2.0.0");
        assert_ne!(updated.package, old.package);
        assert!(can_rollback(&folder));
        let wrong = package_at(temp.path(), "wrong", "org.arke.other", "3.0.0");
        assert!(update(&root, &wrong, id, &updated.package).is_err());
        assert!(update(&root, &second, id, &old.package).is_err());
        assert_eq!(inspect(&folder, id).unwrap().package, updated.package);

        fs::write(updated.directory.join("fixture.wasm"), b"tampered").unwrap();
        let scan = manifest::discover(&root).unwrap();
        assert!(scan.plugins.is_empty());
        assert!(scan.rollback.contains(id));
        rollback(&root, id).unwrap();
        assert_eq!(inspect(&folder, id).unwrap().package, old.package);
        assert!(!can_rollback(&folder));
    }

    #[test]
    fn automatic_restore_only_applies_to_the_current_unconfirmed_update() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("installed");
        let id = "org.arke.trial";
        let first = package_at(temp.path(), "first", id, "1.0.0");
        let second = package_at(temp.path(), "second", id, "2.0.0");
        let third = package_at(temp.path(), "third", id, "3.0.0");
        install(&root, &first).unwrap();
        let folder = root.join(id);
        let old = inspect(&folder, id).unwrap();
        update(&root, &second, id, &old.package).unwrap();
        let accepted = inspect(&folder, id).unwrap();
        assert!(!finish_trial(&old, false).unwrap());
        assert!(!finish_trial(&accepted, true).unwrap());
        assert!(!finish_trial(&accepted, false).unwrap());
        update(&root, &third, id, &accepted.package).unwrap();
        let trial = inspect(&folder, id).unwrap();
        assert!(!finish_trial(&accepted, false).unwrap());
        assert!(finish_trial(&trial, false).unwrap());
        assert_eq!(inspect(&folder, id).unwrap().package, accepted.package);
        assert!(!can_rollback(&folder));
    }
}
