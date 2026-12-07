//! A bounded cache of approved native revisions. Path pinning lives in the platform adapter.

use std::fs;
use std::io;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use super::{Installed, MANIFEST, Stage, copy_into, manifest};
use crate::platform::plugins::{self, ImageGuard};

const MAX_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_IMAGES: usize = 128;
const RECENT: &str = ".recent";

pub(in crate::plugins) fn prepare(root: &Path, plugin: &Installed) -> io::Result<ImageGuard> {
    fs::create_dir_all(root)?;
    manifest::plain(root, true)?;
    // Stripes bound the number of persistent lock files across package revisions.
    let stripe = plugin
        .package
        .get(..2)
        .filter(|s| s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| io::Error::other("invalid plugin digest"))?;
    let _revision = plugins::lock_cache(&root.join(format!(".build-{stripe}.lock")))?;
    let source = Installed::inspect(plugin.directory.clone(), &plugin.manifest.id)?;
    if source.package != plugin.package {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "plugin changed since approval",
        ));
    }

    let directory = root.join(&plugin.package);
    if let Ok(image) = verify(&directory, plugin) {
        touch(&directory);
        return Ok(image);
    }
    let catalog = root.join(".cache-lock");
    let (stage, pin, displaced) = {
        let _lock = plugins::lock_cache(&catalog)?;
        let displaced = discard(root, &directory)?;
        let stage = Stage::new(root)?;
        let pin = plugins::pin_directory(&stage.0)?;
        (stage, pin, displaced)
    };
    drop(displaced);
    let candidate = copy_into(&source.directory, &stage.0)
        .map_err(|error| io::Error::other(error.to_string()))?;
    if candidate.package != source.package {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "plugin changed while staging the image",
        ));
    }
    let incoming = size(&stage.0)?;
    let mut evicted = Vec::new();
    let image = {
        let _lock = plugins::lock_cache(&catalog)?;
        make_room(root, &stage.0, incoming, &mut evicted)?;
        drop(pin);
        fs::rename(&stage.0, &directory)?;
        plugins::guard_image(
            &directory.join(&plugin.manifest.library),
            &directory.join(MANIFEST),
        )?
    };
    drop(evicted);
    verify_pinned(&directory, plugin)?;
    touch(&directory);
    Ok(image)
}

fn verify(directory: &Path, plugin: &Installed) -> io::Result<ImageGuard> {
    let path = directory.join(&plugin.manifest.library);
    let guard = plugins::guard_image(&path, &directory.join(MANIFEST))?;
    verify_pinned(directory, plugin)?;
    Ok(guard)
}

fn verify_pinned(directory: &Path, plugin: &Installed) -> io::Result<()> {
    let cached = Installed::inspect(directory.to_owned(), &plugin.manifest.id)?;
    if cached.package != plugin.package {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "cached executable failed verification",
        ));
    }
    Ok(())
}

fn touch(directory: &Path) {
    if let Err(error) = plugins::lock_cache(&directory.join(RECENT))
        .and_then(|file| file.set_modified(SystemTime::now()))
    {
        log::debug!("Cannot record plugin image use: {error}");
    }
}

fn size(directory: &Path) -> io::Result<u64> {
    fs::read_dir(directory)?.try_fold(0_u64, |sum, entry| {
        Ok(sum.saturating_add(entry?.metadata()?.len()))
    })
}

fn discard(root: &Path, directory: &Path) -> io::Result<Option<Stage>> {
    match manifest::plain(directory, true) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    }
    // An active image pins its directory. A failed rename leaves that image intact.
    let trash = Stage::new(root)?;
    fs::rename(directory, trash.0.join("image"))?;
    Ok(Some(trash))
}

fn make_room(
    root: &Path,
    incoming_dir: &Path,
    incoming: u64,
    evicted: &mut Vec<Stage>,
) -> io::Result<()> {
    let mut images = Vec::new();
    let mut bytes = 0_u64;
    let entries = fs::read_dir(root)?.collect::<io::Result<Vec<_>>>()?;
    for entry in entries {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let path = entry.path();
        // Rename first. A live staging directory is pinned until publication.
        if name.strip_prefix(".install-").is_some_and(|suffix| {
            suffix.split_once('-').is_some_and(|(pid, sequence)| {
                pid.parse::<u32>().is_ok() && sequence.parse::<usize>().is_ok()
            })
        }) && path != incoming_dir
            && manifest::plain(&path, true).is_ok()
        {
            if let Ok(Some(trash)) = discard(root, &path) {
                evicted.push(trash);
            }
            continue;
        }
        if name.len() != 64 || !name.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            continue;
        }
        manifest::plain(&path, true)?;
        let last = fs::symlink_metadata(path.join(RECENT))
            .and_then(|metadata| metadata.modified())
            .unwrap_or(UNIX_EPOCH);
        let used = size(&path)?;
        bytes = bytes.saturating_add(used);
        images.push((last, path, used));
    }
    let mut count = images.len();
    images.sort_unstable();
    for (_, path, used) in images {
        if count < MAX_IMAGES && bytes.saturating_add(incoming) <= MAX_BYTES {
            break;
        }
        if let Ok(trash) = discard(root, &path) {
            evicted.extend(trash);
            bytes -= used;
            count -= 1;
        }
    }
    if count >= MAX_IMAGES || bytes.saturating_add(incoming) > MAX_BYTES {
        return Err(io::Error::other("the native plugin cache is full"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_image_is_reused_pinned_and_rebuilt_from_approved_bytes() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        let root = temp.path().join("images");
        let id = "org.arke.cache-test";
        let entry = "test.exe";
        fs::create_dir(&source).unwrap();
        let manifest = serde_json::json!({
            "id": id,
            "name": "Cache test",
            "version": "1.0.0",
            "runtime": "native",
            "architecture": std::env::consts::ARCH,
            "api_version": iris_plugin_api::process::VERSION,
            "library": entry,
        });
        fs::write(source.join(MANIFEST), manifest.to_string()).unwrap();
        fs::write(source.join(entry), b"approved").unwrap();
        let installed = Installed::inspect(source.clone(), id).unwrap();
        let image = prepare(&root, &installed).unwrap();
        let directory = root.join(&installed.package);
        let executable = directory.join(entry);
        let modified = fs::metadata(&executable).unwrap().modified().unwrap();
        assert!(fs::write(&executable, b"other").is_err());
        assert!(discard(&root, &directory).is_err());
        // A slow publication holds this lock. A warm verification must still finish.
        let catalog = plugins::lock_cache(&root.join(".cache-lock")).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let worker_root = root.clone();
        let worker_plugin = installed.clone();
        let worker = std::thread::spawn(move || {
            tx.send(prepare(&worker_root, &worker_plugin)).unwrap();
        });
        let result = rx.recv_timeout(std::time::Duration::from_secs(3));
        drop(catalog);
        worker.join().unwrap();
        let another = result.unwrap().unwrap();
        assert_eq!(
            fs::metadata(&executable).unwrap().modified().unwrap(),
            modified
        );
        assert_eq!(fs::read(&executable).unwrap(), b"approved");
        drop((image, another));
        fs::write(&executable, b"different").unwrap();
        drop(prepare(&root, &installed).unwrap());
        assert_eq!(fs::read(&executable).unwrap(), b"approved");
        fs::write(source.join(entry), b"modified source").unwrap();
        assert!(prepare(&root, &installed).is_err());
    }
}
