//! Uninstall cleanup for Iris-owned storage.
#[cfg(test)]
use iris_core::session_cache::export_tree;
use iris_core::session_cache::{children, prune, random_suffix, remove};
use std::{
    fs, io,
    path::{Path, PathBuf},
};
fn numbered(name: &str) -> bool {
    name.split_once('-')
        .is_some_and(|(pid, n)| pid.parse::<u32>().is_ok() && n.parse::<u64>().is_ok())
}

pub(crate) fn pending_edits() -> io::Result<Vec<PathBuf>> {
    let root = crate::paths::scratch_dir();
    if let Some(data) = crate::paths::portable_dir() {
        children(data)?;
    }
    if !children(&root)?
        .iter()
        .any(|entry| entry.file_name() == "archive-open")
    {
        return Ok(Vec::new());
    }
    let mut edits = Vec::new();
    for session in children(&root.join("archive-open"))? {
        if random_suffix(&session.file_name().to_string_lossy(), "edit-") {
            let mut folders = vec![session.path()];
            while let Some(folder) = folders.pop() {
                for entry in children(&folder)? {
                    if entry.file_type()?.is_dir() {
                        folders.push(entry.path());
                    } else {
                        edits.push(entry.path());
                    }
                }
            }
        }
    }
    Ok(edits)
}

pub(crate) fn archive_cache(root: &Path, discard: bool) -> io::Result<Option<PathBuf>> {
    if root != crate::paths::scratch_dir() {
        return Err(io::Error::other("Unexpected cache root"));
    }
    if let Some(data) = crate::paths::portable_dir() {
        children(data)?;
    }
    if !children(root)?
        .iter()
        .any(|e| e.file_name() == "archive-open")
    {
        return Ok(None);
    }
    let cache = root.join("archive-open");
    let docs =
        crate::platform::windows::known_folder(&windows::Win32::UI::Shell::FOLDERID_Documents)
            .filter(|path| {
                fs::canonicalize(path).is_ok_and(|p| {
                    ![
                        Some(root.to_owned()),
                        crate::paths::local_dir(),
                        crate::paths::roaming_root().map(|p| p.join(crate::paths::APP_DIR)),
                    ]
                    .into_iter()
                    .flatten()
                    .filter_map(|d| fs::canonicalize(d).ok())
                    .any(|dir| p.starts_with(dir))
                })
            });
    crate::archive_tools::purge_cache(&cache, docs.as_deref(), discard)
}

pub(crate) fn scratch(
    root: &Path,
    discard: bool,
    keep_open_edits: bool,
) -> io::Result<Option<String>> {
    let portable = crate::paths::portable_dir();
    if portable.is_some_and(|data| data.join("scratch") != root)
        || root != crate::paths::scratch_dir()
    {
        return Err(io::Error::other("Unexpected scratch directory"));
    }
    if let Some(data) = portable {
        children(data)?;
    }
    let mut recovery: Option<String> = None;
    for entry in children(root)? {
        let path = entry.path();
        match entry.file_name().to_str() {
            Some("archive-open") => {
                // A force decision can outlive the editor's supervising Iris process. Its process
                // or lock signal is no longer available, so keep outstanding sessions at their open paths.
                if keep_open_edits
                    && children(&path)?
                        .iter()
                        .any(|e| random_suffix(&e.file_name().to_string_lossy(), "edit-"))
                {
                    for stage in children(&path)? {
                        if random_suffix(&stage.file_name().to_string_lossy(), "member-") {
                            remove(&stage.path())?;
                        }
                    }
                    recovery = Some(path.display().to_string());
                } else {
                    recovery = archive_cache(root, discard)?.map(|p| p.display().to_string());
                }
            }
            Some("remote" | "lists" | "drops") => remove(&path)?,
            _ => {}
        }
    }
    prune(root)?;
    if portable.is_none() {
        let temp = std::env::temp_dir();
        let drops = temp.join("Iris drops");
        for entry in children(&drops)? {
            if numbered(&entry.file_name().to_string_lossy()) {
                remove(&entry.path())?;
            }
        }
        prune(&drops)?;
        for entry in children(&temp)? {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if ["arke-list-", "arke-teracopy-"].iter().any(|prefix| {
                name.strip_prefix(prefix)
                    .and_then(|s| s.strip_suffix(".txt"))
                    .is_some_and(numbered)
            }) && entry.file_type()?.is_file()
            {
                fs::remove_file(entry.path())?;
            }
        }
    }
    Ok(recovery)
}

pub(crate) fn portable(exe: &Path, data: &Path, keep: bool) -> io::Result<()> {
    if exe
        .parent()
        .is_none_or(|parent| parent.join("data") != data)
    {
        return Err(io::Error::other("Unexpected portable directory"));
    }
    for entry in children(data)? {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let setting = name.strip_suffix(".tmp").unwrap_or(&name);
        let setting = matches!(
            setting,
            "settings.json"
                | "known_hosts"
                | "folder_views.json"
                | "launcher_history.json"
                | "workspaces.json"
                | "search_history.json"
                | "shelf.json"
        ) || name
            .strip_prefix("settings.json.unreadable-")
            .is_some_and(|s| s.parse::<u64>().is_ok());
        if (setting && !keep)
            || matches!(
                name.as_ref(),
                "extensions"
                    | "plugins"
                    | "plugin-runtime-v1"
                    | "plugin-write-journal-v1"
                    | "plugin-sessions"
                    | "thumbs"
                    | "updates"
                    | "bin-usage"
                    | "iris.log"
                    | "menu-icons.bin"
                    | "index.bin"
                    | "index.alt.bin"
                    | "index.walked"
                    | "index.refreshed"
                    | "index.refreshed.tmp"
                    | "index.checkpoint"
                    | "index.checkpoint.tmp"
                    | "index.delta"
                    | "index.walked.tmp"
            )
        {
            remove(&entry.path())?;
        }
    }
    // Keep the portable identity until standalone self-deletion succeeds, including on retry.
    let standalone =
        crate::update::package_manager().is_none() && !crate::update::setup_install_at(exe);
    if standalone {
        fs::create_dir_all(data)?;
    } else {
        prune(data)?;
    }
    // Only the empty markers Iris documents are ours. A nonempty text file can hold user notes.
    for marker in ["portable", "portable.txt"] {
        let path = exe.with_file_name(marker);
        if fs::symlink_metadata(&path).is_ok_and(|m| m.is_file() && m.len() == 0) {
            fs::remove_file(path)?;
        }
    }
    Ok(())
}

pub(crate) fn plugin_profiles(sessions: &Path) -> io::Result<()> {
    use iris_platform::windows::{read_reg_string, try_reg_subkeys};
    use windows::Win32::System::Registry::HKEY_CURRENT_USER;
    let base = sessions
        .parent()
        .ok_or_else(|| io::Error::other("Missing plugin root"))?;
    children(base)?;
    let prefix = crate::plugins::profile_prefix(base).to_ascii_lowercase();
    let mappings = r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppContainer\Mappings";
    for sid in try_reg_subkeys(HKEY_CURRENT_USER, mappings)? {
        let key = format!(r"{mappings}\{sid}");
        let Some(name) = read_reg_string(HKEY_CURRENT_USER, &key, "Moniker") else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        let current = lower
            .strip_prefix(&prefix)
            .is_some_and(|suffix| random_suffix(suffix, "arkeplugin"));
        let legacy = lower
            .strip_prefix("iris.plugin.")
            .filter(|suffix| random_suffix(suffix, "arkeplugin"));
        if !(current || crate::paths::portable_dir().is_none() && legacy.is_some()) {
            continue;
        }
        if let Some(session) = legacy {
            let dir = std::env::temp_dir().join(session);
            if dir.try_exists()? {
                remove(&dir)?;
            }
        }
        iris_platform::windows::plugins::remove_profile(&name)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_moves_edited_files_without_overwriting_existing_content() {
        let dirs = tempfile::tempdir().unwrap();
        let source = dirs.path().join("edit-Abc123");
        let recovered = dirs.path().join("Documents").join("edit-Abc123");
        fs::create_dir_all(source.join("folder")).unwrap();
        fs::create_dir(recovered.parent().unwrap()).unwrap();
        fs::write(source.join("folder/edit.txt"), b"edited").unwrap();
        export_tree(&source, &recovered).unwrap();
        assert!(!source.exists());
        let file = recovered.join("folder/edit.txt");
        assert_eq!(fs::read(&file).unwrap(), b"edited");
        let other = dirs.path().join("another.txt");
        fs::write(&other, b"second").unwrap();
        assert!(export_tree(&other, &file).is_err());
        assert_eq!(fs::read(&other).unwrap(), b"second");
        assert_eq!(fs::read(&file).unwrap(), b"edited");
    }
}
