//! Windows catalog and execution for targets already authorized by the host.

use crate::shell::ShellError;
use iris_plugin_api::popup::{Application, Target};
use std::path::{Path, PathBuf};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem, KF_FLAG_DEFAULT,
    SHGetKnownFolderItem, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING,
};

fn item_name(item: &IShellItem, kind: windows::Win32::UI::Shell::SIGDN) -> Option<String> {
    use windows::Win32::System::Com::CoTaskMemFree;
    // SAFETY: the shell returns a COM-allocated, NUL-terminated name.
    let name = unsafe { item.GetDisplayName(kind) }.ok()?;
    // SAFETY: the shell name stays valid until freed below.
    let text = unsafe { name.to_string() }.ok();
    // SAFETY: the returned buffer belongs to the caller.
    unsafe { CoTaskMemFree(Some(name.0.cast())) };
    text
}
fn apps() -> Result<Vec<Application>, ShellError> {
    let _com = iris_platform::windows::fileops::Com::init()?;
    // SAFETY: COM is initialized on this thread and the folder ID is a Windows constant.
    let folder: IShellItem =
        unsafe { SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None) }?;
    // SAFETY: the live Shell item is used on its COM thread.
    let items = unsafe { folder.BindToHandler::<_, IEnumShellItems>(None, &BHID_EnumItems) }?;
    let mut result = Vec::new();
    let mut seen = std::collections::HashSet::new();
    loop {
        let mut slot = [None];
        let mut count = 0;
        // SAFETY: the buffer and count out-parameter remain writable for the call.
        unsafe { items.Next(&mut slot, Some(&raw mut count)) }?;
        if count == 0 {
            break;
        }
        if let Some(item) = slot[0].take()
            && let Some(label) = item_name(&item, SIGDN_NORMALDISPLAY)
            && let Some(id) = item_name(&item, SIGDN_PARENTRELATIVEPARSING)
            && seen.insert(id.to_lowercase())
        {
            result.push(Application {
                label,
                id,
                path: None,
            });
        }
    }
    result.sort_by(|a, b| a.label.cmp(&b.label));
    Ok(result)
}

pub(crate) fn scan() -> Vec<Application> {
    let mut rows = apps().unwrap_or_else(|e| {
        log::warn!("AppsFolder: {e}");
        Vec::new()
    });
    let mut paths = std::collections::HashMap::new();

    add_start_menu_shortcuts(&mut rows, &mut paths);
    add_app_paths(&mut rows, &mut paths);
    rows.sort_by_key(|a| a.label.to_lowercase());
    let mut locations = std::collections::HashMap::new();
    let mut by_path: Vec<_> = paths.into_iter().collect();
    by_path.sort_by_key(|(path, _)| {
        let is_exe = Path::new(path)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"));
        (!is_exe, path.clone())
    });
    for (path, id) in by_path {
        locations.entry(id).or_insert_with(|| PathBuf::from(path));
    }
    for row in &mut rows {
        let path = Path::new(&row.id);
        row.path = if path.is_absolute()
            && path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
        {
            crate::platform::windows::read_shortcut(path)
                .filter(|(_, directory)| !directory)
                .map(|(target, _)| target)
        } else {
            locations
                .remove(&row.id)
                .or_else(|| path.is_absolute().then(|| path.to_owned()))
        };
    }
    rows.truncate(2048);
    rows
}

fn parse_exe_candidate(raw: &str) -> Option<PathBuf> {
    let expanded = crate::shell::Shell::expand_env(&crate::platform::SystemShell, raw.trim());
    let trimmed = expanded.trim();
    if trimmed.is_empty() {
        return None;
    }
    let candidate = if let Some(rest) = trimmed.strip_prefix('"') {
        rest.split('"').next()?
    } else if let Some(idx) = trimmed.to_ascii_lowercase().find(".exe") {
        &trimmed[..idx + 4]
    } else {
        trimmed.split(',').next()?.trim()
    };
    let path = PathBuf::from(candidate.trim());
    (path.is_absolute()
        && path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
        && path.is_file())
    .then_some(path)
}

fn matches_app_stem(row: &Application, stem: &str) -> bool {
    if row.label.eq_ignore_ascii_case(stem) {
        return true;
    }
    let id = &row.id;
    id.eq_ignore_ascii_case(stem)
        || Path::new(id)
            .file_stem()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.eq_ignore_ascii_case(stem))
        || id
            .split(|c: char| !c.is_alphanumeric())
            .any(|part| !part.is_empty() && part.eq_ignore_ascii_case(stem))
}

fn add_app_paths(
    rows: &mut Vec<Application>,
    paths: &mut std::collections::HashMap<String, String>,
) {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    const KEYS: [&str; 2] = [
        r"Software\Microsoft\Windows\CurrentVersion\App Paths",
        r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\App Paths",
    ];

    for key in KEYS {
        for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
            for exe in iris_platform::windows::reg_subkeys(hive, key) {
                let Some(value) =
                    iris_platform::windows::read_reg_string(hive, &format!(r"{key}\{exe}"), "")
                else {
                    continue;
                };
                let Some(path) = parse_exe_candidate(&value) else {
                    continue;
                };
                let Some(stem) = Path::new(&exe).file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                let path_key = iris_core::path::key(&path);
                if paths.contains_key(&path_key) {
                    continue;
                }
                let existing = rows.iter().find(|r| matches_app_stem(r, stem));
                let id = if let Some(Application { id, .. }) = existing {
                    id.clone()
                } else {
                    let id = path.to_string_lossy().into_owned();
                    rows.push(Application {
                        label: stem.to_string(),
                        id: id.clone(),
                        path: None,
                    });
                    id
                };
                paths.insert(path_key, id);
            }
        }
    }
}

fn add_start_menu_shortcuts(
    rows: &mut Vec<Application>,
    paths: &mut std::collections::HashMap<String, String>,
) {
    // Start-menu shortcuts cover installations with no App Paths registration. Reuse an
    // AppsFolder result when the shortcut has the same display name.
    let uninstall_name = rust_i18n::t!("plugins.uninstall", locale = "zh-CN");
    let mut folders = Vec::new();
    let mut visited = std::collections::HashSet::new();
    for var in ["APPDATA", "PROGRAMDATA"] {
        if let Some(base) = std::env::var_os(var) {
            folders.push(PathBuf::from(base).join(r"Microsoft\Windows\Start Menu"));
        }
    }
    while let Some(folder) = folders.pop() {
        if !visited.insert(iris_core::path::key(&folder)) {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(folder) else {
            continue;
        };
        for entry in entries.flatten() {
            use std::os::windows::fs::MetadataExt as _;
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            let path = entry.path();
            if meta.is_dir() {
                if meta.file_attributes() & 0x400 == 0 {
                    folders.push(path);
                }
                continue;
            }
            if !path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
            {
                continue;
            }
            let Some(name) = path.file_stem().and_then(|n| n.to_str()) else {
                continue;
            };
            let lower_name = name.to_lowercase();
            if lower_name.starts_with("uninstall ")
                || lower_name.starts_with(uninstall_name.as_ref())
            {
                continue;
            }
            let shortcut = crate::platform::windows::read_shortcut(&path);
            let id = if let Some(Application { id, .. }) =
                rows.iter().find(|r| r.label.eq_ignore_ascii_case(name))
            {
                let id = id.clone();
                if let Some((target, false)) = shortcut
                    && target
                        .extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
                {
                    paths
                        .entry(iris_core::path::key(&target))
                        .or_insert_with(|| id.clone());
                }
                id
            } else if let Some((target, false)) = shortcut {
                if !target
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
                {
                    continue;
                }
                let exe_name = target
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                if exe_name.starts_with("unins") {
                    continue;
                }
                let target_key = iris_core::path::key(&target);
                if let Some(id) = paths.get(&target_key) {
                    id.clone()
                } else {
                    let id = path.to_string_lossy().into_owned();
                    rows.push(Application {
                        label: name.to_string(),
                        id: id.clone(),
                        path: None,
                    });
                    paths.insert(target_key, id.clone());
                    id
                }
            } else {
                continue;
            };
            paths.insert(iris_core::path::key(&path), id);
        }
    }
}

pub(crate) use super::launch_target::run_as_admin;

pub(crate) fn execute(target: Target, shell: &dyn crate::shell::Shell) -> Result<(), String> {
    use super::launch_target::{open_app, system_action};
    match target {
        Target::File(path) => shell.open(&path, None).map_err(|error| error.to_string()),
        Target::App(id) => open_app(&id, shell),
        Target::System(key) => system_action(&key, shell),
        Target::Callback => Ok(()),
    }
}
