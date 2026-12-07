//! Windows entry points used by the launcher.
use super::{Row, Target};
use crate::platform::hotkey::{Chord, Registration, register};
pub(crate) use crate::platform::windows::popup_window::{
    center_window, display, display_identity, frame, initial_bounds, show_error,
};
#[cfg(test)]
pub(super) use crate::platform::windows::popup_window::{monitor, window_rect};
use crate::shell::ShellError;
use gpui::{Pixels, Point, Window, point, px};
use rust_i18n::t;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem, KF_FLAG_DEFAULT,
    SHGetKnownFolderItem, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING,
};

/// Use the physical cursor position: moving or resizing the popup can produce a mouse
/// notification with different client coordinates even when the pointer stayed still.
pub(super) fn cursor_on_screen(window: &Window, local: Point<Pixels>) -> Option<Point<Pixels>> {
    use windows::Win32::{Foundation::POINT, UI::WindowsAndMessaging::GetCursorPos};

    if crate::explorer::Explorer::owner_from(window).is_none() {
        return Some(window.bounds().origin + local);
    }
    let mut cursor = POINT::default();
    // SAFETY: the call writes to this live POINT on the current desktop.
    unsafe { GetCursorPos(&raw mut cursor) }
        .ok()
        .map(|()| point(px(cursor.x as f32), px(cursor.y as f32)))
}

static FAILED: AtomicBool = AtomicBool::new(false);
pub(super) fn failed() -> bool {
    FAILED.load(Ordering::Relaxed)
}

pub(super) fn binding(chord: &str) -> Option<Chord> {
    let key = gpui::Keystroke::parse_with_os(chord, gpui::OperatingSystem::Windows).ok()?;
    if !crate::commands::assignable(&key) {
        return None;
    }
    Chord::parse(&crate::commands::chord_of(&key)?)
}

pub(super) fn register_hotkey(chord: &str, events: flume::Sender<()>) -> Option<Registration> {
    FAILED.store(false, Ordering::Relaxed);
    let chord = binding(chord)?;
    match register(&chord, events) {
        Ok(registration) => Some(registration),
        Err(error) => {
            log::warn!("Launcher hotkey unavailable: {error}");
            FAILED.store(true, Ordering::Relaxed);
            None
        }
    }
}

pub(super) fn apps() -> Result<Vec<Row>, ShellError> {
    let _com = crate::platform::windows::fileops::Com::init()?;
    // SAFETY: COM is initialized on this thread and the folder ID is a Windows constant.
    let folder: IShellItem =
        unsafe { SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None) }?;
    // SAFETY: the Shell item is used on the COM thread that obtained it.
    let items = unsafe { folder.BindToHandler::<_, IEnumShellItems>(None, &BHID_EnumItems) }?;
    let name = |item: &IShellItem, kind| {
        // SAFETY: each item is live and belongs to this COM thread.
        unsafe { crate::platform::windows::recycle::name(item, kind) }
    };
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
            && let Some(label) = name(&item, SIGDN_NORMALDISPLAY)
            && let Some(id) = name(&item, SIGDN_PARENTRELATIVEPARSING)
            && seen.insert(id.to_lowercase())
        {
            result.push(Row {
                label,
                detail: t!("launcher.app").into_owned(),
                file: None,
                target: Target::App(id),
            });
        }
    }
    result.sort_by(|a, b| a.label.cmp(&b.label));
    Ok(result)
}

pub(super) fn catalog() -> (Vec<Row>, std::collections::HashMap<String, String>) {
    let mut rows = apps().unwrap_or_else(|e| {
        log::warn!("AppsFolder: {e}");
        Vec::new()
    });
    let mut paths = std::collections::HashMap::new();

    add_start_menu_shortcuts(&mut rows, &mut paths);
    add_app_paths(&mut rows, &mut paths);
    rows.sort_by_key(|a| a.label.to_lowercase());
    (rows, paths)
}

pub(super) fn parse_exe_candidate(raw: &str) -> Option<PathBuf> {
    let expanded = crate::platform::windows::expand_env(raw.trim());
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

pub(super) fn matches_app_stem(row: &Row, stem: &str) -> bool {
    if row.label.eq_ignore_ascii_case(stem) {
        return true;
    }
    let Target::App(id) = &row.target else {
        return false;
    };
    id.eq_ignore_ascii_case(stem)
        || Path::new(id)
            .file_stem()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.eq_ignore_ascii_case(stem))
        || id
            .split(|c: char| !c.is_alphanumeric())
            .any(|part| !part.is_empty() && part.eq_ignore_ascii_case(stem))
}

fn add_app_paths(rows: &mut Vec<Row>, paths: &mut std::collections::HashMap<String, String>) {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    const KEYS: [&str; 2] = [
        r"Software\Microsoft\Windows\CurrentVersion\App Paths",
        r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\App Paths",
    ];

    for key in KEYS {
        for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
            for exe in crate::platform::windows::reg_subkeys(hive, key) {
                let Some(value) =
                    crate::platform::windows::read_reg_string(hive, &format!(r"{key}\{exe}"), "")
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
                let id = if let Some(Row {
                    target: Target::App(id),
                    ..
                }) = existing
                {
                    id.clone()
                } else {
                    let id = path.to_string_lossy().into_owned();
                    rows.push(Row {
                        label: stem.to_string(),
                        target: Target::App(id.clone()),
                        detail: t!("launcher.app").into_owned(),
                        file: None,
                    });
                    id
                };
                paths.insert(path_key, id);
            }
        }
    }
}

fn add_start_menu_shortcuts(
    rows: &mut Vec<Row>,
    paths: &mut std::collections::HashMap<String, String>,
) {
    // Start-menu shortcuts cover installations with no App Paths registration. Reuse an
    // AppsFolder result when the shortcut has the same display name.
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
            if lower_name.starts_with("uninstall ") || lower_name.starts_with("卸载") {
                continue;
            }
            let shortcut = crate::platform::windows::read_shortcut(&path);
            let id = if let Some(Row {
                target: Target::App(id),
                ..
            }) = rows.iter().find(|r| r.label.eq_ignore_ascii_case(name))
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
                    rows.push(Row {
                        label: name.to_string(),
                        target: Target::App(id.clone()),
                        detail: t!("launcher.app").into_owned(),
                        file: None,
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

pub(super) use crate::platform::windows::launch_target::run_as_admin;

pub(super) fn execute(target: Target, shell: &dyn crate::shell::Shell) -> Result<(), String> {
    use crate::platform::windows::launch_target::{open_app, system_action};
    match target {
        Target::File(path) => shell.open(&path, None).map_err(|error| error.to_string()),
        Target::App(id) => open_app(&id, shell),
        Target::System(key) => system_action(key, shell),
        Target::Enable => Ok(()),
    }
}
