//! Startup-cached reader and executor for Windows Explorer's native "New" (`ShellNew`) menu.
//!
//! Reads the Windows registry (`PostSetup\ShellNew\Classes`, `HKCR\.<ext>\ShellNew`,
//! `HKCR\.<ext>\<ProgID>\ShellNew`, plus Windows 11 MSIX `.txt`/`.bmp` fallbacks), resolves
//! localized display names and icons **once per process launch**, and executes any entry against
//! any target directory without COM menu-open latency.

use std::collections::{HashMap, HashSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use iris_core::thumbs::Thumbnail;
use iris_core::wide;
use windows::Win32::Foundation::{ERROR_NO_MORE_ITEMS, ERROR_SUCCESS};
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL};
use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CLASSES_ROOT, HKEY_CURRENT_USER, KEY_READ, REG_BINARY, REG_EXPAND_SZ, REG_MULTI_SZ,
    REG_SZ, REG_VALUE_TYPE, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW,
};
use windows::Win32::UI::Shell::{
    ASSOCF_NONE, ASSOCSTR_FRIENDLYDOCNAME, AssocQueryStringW, SHDefExtractIconW, SHFILEINFOW,
    SHGFI_ICON, SHGFI_SMALLICON, SHGFI_USEFILEATTRIBUTES, SHGetFileInfoW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetIconInfo, GetSystemMetrics, HICON, ICONINFO, SM_CXSMICON,
};
use windows::core::{Owned, PCWSTR, PWSTR};

use crate::error::PlatformError;
use crate::types::{ShellNewAction, ShellNewItem};
use crate::windows::text::resolve_indirect;

/// Cached Windows Explorer "New" menu items, populated once per process launch.
static SHELL_NEW_CACHE: OnceLock<Vec<ShellNewItem>> = OnceLock::new();

/// Returns Windows Explorer's "New" menu items, reading the registry at most once per launch.
pub fn cached_items() -> &'static [ShellNewItem] {
    SHELL_NEW_CACHE.get_or_init(load_shell_new_items)
}

/// Populates the startup cache ahead of the first right-click.
pub fn prefetch() {
    let _ = cached_items();
}

/// Creates a new item from a cached [`ShellNewItem`] inside `dir`.
///
/// Returns `Ok(Some(path))` when a new file was created on disk directly (so the caller can
/// select and start inline rename), or `Ok(None)` when an external wizard/command was launched.
pub fn create_item(
    dir: &Path,
    item: &ShellNewItem,
    new_prefix: &str,
) -> Result<Option<crate::types::CreatedFile>, PlatformError> {
    match &item.action {
        ShellNewAction::Folder => Ok(None),
        ShellNewAction::Shortcut => {
            Command::new(system_rundll32())
                .arg("appwiz.cpl,NewLinkHere")
                .arg(dir)
                .current_dir(dir)
                .spawn()?;
            Ok(None)
        }
        ShellNewAction::NullFile => create_reserved(dir, item, new_prefix, |_| Ok(())).map(Some),
        ShellNewAction::Data(bytes) => {
            create_reserved(dir, item, new_prefix, |file| file.write_all(bytes)).map(Some)
        }
        ShellNewAction::Template(src) => {
            let mut source = std::fs::File::open(src)?;
            create_reserved(dir, item, new_prefix, |file| {
                std::io::copy(&mut source, file).map(|_| ())
            })
            .map(Some)
        }
        ShellNewAction::Command(template) => {
            // The external handler creates its own file. Never pre-create it.
            let mut slot = reserve_target(dir, item, new_prefix)?;
            while dir.join(slot.name()).try_exists()? {
                if !slot.advance() {
                    return Err(taken().into());
                }
            }
            run_shell_new_command(template, dir, &dir.join(slot.name()))?;
            Ok(None)
        }
    }
}

/// Computes a non-colliding filename inside `dir` (e.g. `新建 文本文档.txt`, `新建 文本文档 (2).txt`).
pub fn reserve_target(
    dir: &Path,
    item: &ShellNewItem,
    new_prefix: &str,
) -> std::io::Result<iris_core::new_name::Reservation> {
    let raw_stem = if item.default_stem.trim().is_empty() {
        let prefix = new_prefix.trim();
        if prefix.is_empty() {
            item.label.clone()
        } else {
            format!("{prefix} {}", item.label)
        }
    } else {
        item.default_stem.clone()
    };
    let stem = sanitize_filename(&raw_stem);
    let stem = if stem.is_empty() { "New File" } else { &stem };
    iris_core::new_name::Reservation::acquire(dir, stem, &item.extension, &[]).ok_or_else(taken)
}

fn taken() -> std::io::Error {
    std::io::ErrorKind::AlreadyExists.into()
}

fn create_reserved(
    dir: &Path,
    item: &ShellNewItem,
    new_prefix: &str,
    mut write: impl FnMut(&mut std::fs::File) -> std::io::Result<()>,
) -> Result<crate::types::CreatedFile, PlatformError> {
    let mut slot = reserve_target(dir, item, new_prefix)?;
    loop {
        let dst = dir.join(slot.name());
        match super::creation::write_new(&dst, &mut write) {
            Ok(created) => return Ok(created),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && slot.advance() => {}
            Err(error) => return Err(error.into()),
        }
    }
}

fn sanitize_filename(raw: &str) -> String {
    raw.trim()
        .chars()
        .filter(|&c| !matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') && c >= ' ')
        .collect::<String>()
        .trim_end_matches(['.', ' '])
        .to_owned()
}

fn system_rundll32() -> PathBuf {
    let root = std::env::var_os("SystemRoot")
        .filter(|value| !value.is_empty())
        .map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
    root.join("System32").join("rundll32.exe")
}

fn run_shell_new_command(template: &str, dir: &Path, target: &Path) -> Result<(), PlatformError> {
    let (exe, args) = expand_shell_new_command(template, dir, target);
    if exe.is_empty() {
        return Err(PlatformError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "empty ShellNew command",
        )));
    }
    let mut cmd = Command::new(&exe);
    cmd.current_dir(dir);
    for arg in args {
        cmd.arg(arg);
    }
    let mut child = cmd.spawn()?;
    // This runs on the ShellNew worker. Keep the caller's reservation during
    // startup without waiting indefinitely for a long-lived editor to exit.
    for _ in 0..100 {
        if target.try_exists().unwrap_or(true) || !matches!(child.try_wait(), Ok(None)) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    Ok(())
}

fn expand_shell_new_command(template: &str, dir: &Path, target: &Path) -> (String, Vec<String>) {
    let target_str = target.to_string_lossy();
    let dir_str = dir.to_string_lossy();
    let expanded_env = expand_env(template);
    let (exe, raw_args) = split_command_line(&expanded_env);
    let exe = substitute_placeholders(&exe, &target_str, &dir_str);
    let args = raw_args
        .into_iter()
        .map(|arg| substitute_placeholders(&arg, &target_str, &dir_str))
        .collect();
    (exe, args)
}

fn substitute_placeholders(token: &str, target: &str, dir: &str) -> String {
    let mut out = String::with_capacity(token.len());
    let mut rest = token;
    while let Some(pct) = rest.find('%') {
        out.push_str(&rest[..pct]);
        rest = &rest[pct + 1..];
        if let Some(tail) = rest.strip_prefix('1').or_else(|| rest.strip_prefix('L')) {
            out.push_str(target);
            rest = tail;
        } else if let Some(tail) = rest.strip_prefix('2') {
            out.push_str(dir);
            rest = tail;
        } else {
            out.push('%');
        }
    }
    out.push_str(rest);
    out
}

/// Splits a Windows command line into `(executable, args)`, handling double-quoted segments.
fn split_command_line(line: &str) -> (String, Vec<String>) {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut has_token = false;
    for c in line.chars() {
        match c {
            '"' => {
                in_quotes = !in_quotes;
                has_token = true;
            }
            c if c.is_whitespace() && !in_quotes => {
                if has_token {
                    parts.push(std::mem::take(&mut cur));
                    has_token = false;
                }
            }
            _ => {
                cur.push(c);
                has_token = true;
            }
        }
    }
    if has_token {
        parts.push(cur);
    }
    let mut iter = parts.into_iter();
    let exe = iter.next().unwrap_or_default();
    (exe, iter.collect())
}

// ───────────────────────── Registry discovery (runs once at startup) ─────────────────────────

fn load_shell_new_items() -> Vec<ShellNewItem> {
    let mut out = Vec::new();
    // 1. Folder (always first, matching Windows Explorer).
    let folder_label = clean_menu_label(&resolve_indirect("@shell32.dll,-30317"));
    let folder_label = if folder_label.is_empty() {
        "Folder".to_owned()
    } else {
        folder_label
    };
    let folder_stem = clean_menu_label(&resolve_indirect("@shell32.dll,-30396"));
    out.push(ShellNewItem {
        label: folder_label,
        default_stem: folder_stem,
        extension: String::new(),
        action: ShellNewAction::Folder,
        icon: sh_file_icon("folder", true),
    });

    // 2. Shortcut (`.lnk`, always second above the separator, matching Windows Explorer).
    if let Some(shortcut) = load_shortcut_item() {
        out.push(shortcut);
    }

    // 3. Collect all candidate extensions from PostSetup cache + HKCR scan + Win11 MSIX defaults.
    let mut candidates = read_postsetup_classes();
    let mut seen_ext: HashSet<String> = candidates.iter().map(|e| e.to_ascii_lowercase()).collect();
    for ext in scan_hkcr_extensions() {
        let lower = ext.to_ascii_lowercase();
        if seen_ext.insert(lower) {
            candidates.push(ext);
        }
    }
    for builtin in [".txt", ".bmp", ".zip"] {
        if seen_ext.insert(builtin.to_owned()) {
            candidates.push(builtin.to_owned());
        }
    }

    // 4. Resolve each extension's ShellNew key, deduplicating by localized display name.
    let mut by_label: HashMap<String, ShellNewItem> = HashMap::new();
    for ext in candidates {
        if !ext.starts_with('.') {
            continue;
        }
        let lower = ext.to_ascii_lowercase();
        if matches!(lower.as_str(), ".lnk" | ".library-ms" | ".contact" | ".jnt") {
            continue;
        }
        let item = read_extension_shell_new(&ext).or_else(|| {
            matches!(lower.as_str(), ".txt" | ".bmp")
                .then(|| builtin_msix_shell_new(&ext))
                .flatten()
        });
        let Some(item) = item else {
            continue;
        };
        let key = item.label.to_lowercase();
        match by_label.get(&key) {
            Some(existing)
                if action_priority(&existing.action) >= action_priority(&item.action) => {}
            _ => {
                by_label.insert(key, item);
            }
        }
    }

    let mut file_items: Vec<ShellNewItem> = by_label.into_values().collect();
    file_items.sort_by_key(|a| a.label.to_lowercase());
    out.extend(file_items);
    out
}

const fn action_priority(action: &ShellNewAction) -> u8 {
    match action {
        ShellNewAction::Template(_) => 4,
        ShellNewAction::Data(_) => 3,
        ShellNewAction::NullFile => 2,
        ShellNewAction::Command(_) => 1,
        ShellNewAction::Folder | ShellNewAction::Shortcut => 5,
    }
}

fn load_shortcut_item() -> Option<ShellNewItem> {
    let key = open_key(HKEY_CLASSES_ROOT, r".lnk\ShellNew")?;
    let label = read_reg_string(*key, "MenuText")
        .map(|s| clean_menu_label(&resolve_indirect(&s)))
        .filter(|s| !s.is_empty())
        .or_else(|| {
            let s = clean_menu_label(&resolve_indirect("@shell32.dll,-30318"));
            (!s.is_empty()).then_some(s)
        })
        .unwrap_or_else(|| "Shortcut".to_owned());
    let default_stem = read_reg_string(*key, "ItemName")
        .map_or_default(|s| clean_menu_label(&resolve_indirect(&s)));
    let icon = read_reg_string(*key, "IconPath")
        .and_then(|spec| icon_from_spec(&spec))
        .or_else(|| sh_file_icon(".lnk", false));
    Some(ShellNewItem {
        label,
        default_stem,
        extension: ".lnk".to_owned(),
        action: ShellNewAction::Shortcut,
        icon,
    })
}

/// Fallback for Windows 11 MSIX Notepad (`.txt`) and Paint (`.bmp`), whose `ShellNew` lives in
/// StateRepository rather than classic `HKCR\.txt\ShellNew`.
fn builtin_msix_shell_new(ext: &str) -> Option<ShellNewItem> {
    let _ = open_key(HKEY_CLASSES_ROOT, ext)?;
    let label = assoc_friendly_doc_name(ext)?;
    let icon = sh_file_icon(ext, false);
    Some(ShellNewItem {
        label,
        default_stem: String::new(),
        extension: ext.to_owned(),
        action: ShellNewAction::NullFile,
        icon,
    })
}

/// Reads Windows Explorer's own cached `PostSetup\ShellNew\Classes` list (`REG_MULTI_SZ`).
fn read_postsetup_classes() -> Vec<String> {
    const PATH: &str =
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\Discardable\PostSetup\ShellNew";
    let Some(key) = open_key(HKEY_CURRENT_USER, PATH) else {
        return Vec::new();
    };
    read_reg_multi_sz(*key, "Classes")
}

/// Enumerates `.ext` subkeys under `HKEY_CLASSES_ROOT` that have a `ShellNew` subkey.
fn scan_hkcr_extensions() -> Vec<String> {
    let mut found = Vec::new();
    let mut index = 0u32;
    let mut buf = [0u16; 256];
    loop {
        let mut len = buf.len() as u32;
        // SAFETY: HKEY_CLASSES_ROOT is a predefined valid handle; buf/len are valid out buffers.
        let code = unsafe {
            RegEnumKeyExW(
                HKEY_CLASSES_ROOT,
                index,
                Some(PWSTR(buf.as_mut_ptr())),
                &raw mut len,
                None,
                None,
                None,
                None,
            )
        };
        if code == ERROR_NO_MORE_ITEMS {
            break;
        }
        index += 1;
        if code != ERROR_SUCCESS || len == 0 {
            continue;
        }
        if buf[0] != u16::from(b'.') {
            continue;
        }
        let ext = String::from_utf16_lossy(&buf[..len as usize]);
        if ext.len() > 1 && ext.len() <= 24 {
            found.push(ext);
        }
    }
    found
}

/// Finds and parses the effective `ShellNew` subkey for `ext` (`HKCR\.ext\ShellNew`,
/// `HKCR\.ext\<DefaultProgID>\ShellNew`, or `HKCR\.ext\<Subkey>\ShellNew` like `.zip\CompressedFolder`).
fn read_extension_shell_new(ext: &str) -> Option<ShellNewItem> {
    let ext_key = open_key(HKEY_CLASSES_ROOT, ext)?;
    let default_progid = read_reg_string(*ext_key, "").unwrap_or_default();

    let mut search_paths: Vec<(String, String)> = Vec::new();
    if !default_progid.is_empty() {
        search_paths.push((
            format!(r"{ext}\{default_progid}\ShellNew"),
            default_progid.clone(),
        ));
    }
    search_paths.push((format!(r"{ext}\ShellNew"), default_progid.clone()));
    for sub in enum_subkeys(*ext_key) {
        if sub.eq_ignore_ascii_case("ShellNew")
            || sub.eq_ignore_ascii_case("OpenWithProgids")
            || sub.eq_ignore_ascii_case("OpenWithList")
            || sub.eq_ignore_ascii_case("PersistentHandler")
            || sub.eq_ignore_ascii_case("shellex")
            || sub.eq_ignore_ascii_case(&default_progid)
        {
            continue;
        }
        search_paths.push((format!(r"{ext}\{sub}\ShellNew"), sub));
    }

    for (path, progid) in search_paths {
        let Some(sn_key) = open_key(HKEY_CLASSES_ROOT, &path) else {
            continue;
        };
        let Some(action) = parse_shell_new_action(*sn_key) else {
            continue;
        };
        let Some((label, default_stem)) = resolve_shell_new_label(*sn_key, ext, &progid) else {
            continue;
        };
        let icon = read_reg_string(*sn_key, "IconPath")
            .and_then(|spec| icon_from_spec(&spec))
            .or_else(|| progid_default_icon(&progid))
            .or_else(|| sh_file_icon(ext, false));
        return Some(ShellNewItem {
            label,
            default_stem,
            extension: ext.to_owned(),
            action,
            icon,
        });
    }
    None
}

fn parse_shell_new_action(sn_key: HKEY) -> Option<ShellNewAction> {
    if let Some(file_name) = read_reg_string(sn_key, "FileName")
        && !file_name.trim().is_empty()
        && let Some(resolved) = resolve_template_file(&file_name)
    {
        return Some(ShellNewAction::Template(resolved));
    }
    if let Some(bytes) = read_reg_bytes(sn_key, "Data") {
        return Some(ShellNewAction::Data(bytes));
    }
    if value_exists(sn_key, "NullFile") {
        return Some(ShellNewAction::NullFile);
    }
    if let Some(cmd) = read_reg_string(sn_key, "Command")
        && !cmd.trim().is_empty()
    {
        return Some(ShellNewAction::Command(cmd));
    }
    None
}

fn resolve_template_file(raw: &str) -> Option<PathBuf> {
    let expanded = expand_env(raw.trim().trim_matches('"'));
    let direct = PathBuf::from(&expanded);
    if direct.is_absolute() && direct.is_file() {
        return Some(direct);
    }
    let mut dirs = Vec::new();
    if let Ok(appdata) = std::env::var("APPDATA") {
        dirs.push(PathBuf::from(appdata).join(r"Microsoft\Windows\Templates"));
    }
    if let Ok(progdata) = std::env::var("PROGRAMDATA") {
        dirs.push(PathBuf::from(progdata).join(r"Microsoft\Windows\Templates"));
    }
    if let Ok(windir) = std::env::var("WINDIR") {
        dirs.push(PathBuf::from(windir).join("ShellNew"));
    }
    for dir in dirs {
        let candidate = dir.join(&expanded);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn resolve_shell_new_label(sn_key: HKEY, ext: &str, progid: &str) -> Option<(String, String)> {
    let menu_text = read_reg_string(sn_key, "MenuText")
        .map(|s| clean_menu_label(&resolve_indirect(&s)))
        .filter(|s| !s.is_empty());
    let item_name = read_reg_string(sn_key, "ItemName")
        .map(|s| clean_menu_label(&resolve_indirect(&s)))
        .filter(|s| !s.is_empty());
    let progid_friendly = (!progid.is_empty())
        .then(|| open_key(HKEY_CLASSES_ROOT, progid))
        .flatten()
        .and_then(|pk| {
            read_reg_string(*pk, "FriendlyTypeName")
                .map(|s| clean_menu_label(&resolve_indirect(&s)))
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    read_reg_string(*pk, "")
                        .map(|s| clean_menu_label(&s))
                        .filter(|s| !s.is_empty())
                })
        });
    let label = menu_text
        .or(progid_friendly)
        .or_else(|| assoc_friendly_doc_name(ext))
        .or_else(|| item_name.clone())?;
    if label.is_empty() {
        return None;
    }
    let default_stem = item_name.unwrap_or_default();
    Some((label, default_stem))
}

/// Strips Win32 menu accelerator markers (`&Shortcut` -> `Shortcut`, `快捷方式(&S)` -> `快捷方式`).
fn clean_menu_label(raw: &str) -> String {
    let s = raw.trim();
    // Strip trailing CJK-style `(&X)` mnemonic first.
    let s = if let Some(idx) = s.rfind("(&")
        && s.ends_with(')')
        && s[idx + 2..s.len() - 1].chars().count() == 1
    {
        s[..idx].trim_end()
    } else {
        s
    };
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '&' {
            if let Some(next) = chars.next() {
                out.push(next);
            }
        } else {
            out.push(c);
        }
    }
    out.trim().to_owned()
}

fn assoc_friendly_doc_name(ext: &str) -> Option<String> {
    let ext_w = wide(ext);
    let mut len = 0u32;
    // SAFETY: first call queries the required buffer length.
    let _ = unsafe {
        AssocQueryStringW(
            ASSOCF_NONE,
            ASSOCSTR_FRIENDLYDOCNAME,
            PCWSTR(ext_w.as_ptr()),
            None,
            None,
            &raw mut len,
        )
    };
    if len <= 1 || len > 512 {
        return None;
    }
    let mut buf = vec![0u16; len as usize];
    // SAFETY: buf has `len` elements and ext_w is NUL-terminated.
    let hr = unsafe {
        AssocQueryStringW(
            ASSOCF_NONE,
            ASSOCSTR_FRIENDLYDOCNAME,
            PCWSTR(ext_w.as_ptr()),
            None,
            Some(PWSTR(buf.as_mut_ptr())),
            &raw mut len,
        )
    };
    if hr.is_err() {
        return None;
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let text = String::from_utf16_lossy(&buf[..end]).trim().to_owned();
    (!text.is_empty()).then_some(text)
}

fn progid_default_icon(progid: &str) -> Option<Thumbnail> {
    if progid.is_empty() {
        return None;
    }
    let key = open_key(HKEY_CLASSES_ROOT, &format!(r"{progid}\DefaultIcon"))?;
    let spec = read_reg_string(*key, "")?;
    if spec.starts_with('@') {
        return None;
    }
    icon_from_spec(&spec)
}

fn sh_file_icon(name: &str, is_dir: bool) -> Option<Thumbnail> {
    let name_w = wide(name);
    let attrs = if is_dir {
        FILE_ATTRIBUTE_DIRECTORY
    } else {
        FILE_ATTRIBUTE_NORMAL
    };
    let mut info = SHFILEINFOW::default();
    // SAFETY: name_w is NUL-terminated; info is a valid out struct; hIcon is destroyed below.
    let ok = unsafe {
        SHGetFileInfoW(
            PCWSTR(name_w.as_ptr()),
            attrs,
            Some(&raw mut info),
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_USEFILEATTRIBUTES | SHGFI_ICON | SHGFI_SMALLICON,
        )
    };
    if ok == 0 || info.hIcon.is_invalid() {
        return None;
    }
    icon_pixels_of(info.hIcon)
}

fn icon_from_spec(spec: &str) -> Option<Thumbnail> {
    let (path, index) = split_icon_spec(spec)?;
    let path = expand_env(&path);
    let path_w = wide(&path);
    // SAFETY: plain system metric query.
    let side = u32::try_from(unsafe { GetSystemMetrics(SM_CXSMICON) })
        .unwrap_or(16)
        .max(16);
    let mut icon = HICON::default();
    // SAFETY: path_w is NUL-terminated; icon is a valid out pointer, owned and destroyed below.
    unsafe {
        SHDefExtractIconW(
            PCWSTR(path_w.as_ptr()),
            index,
            0,
            Some(&raw mut icon),
            None,
            side,
        )
    }
    .ok()
    .ok()?;
    icon_pixels_of(icon)
}

fn icon_pixels_of(icon: HICON) -> Option<Thumbnail> {
    // SAFETY: caller transfers ownership of icon; Owned calls DestroyIcon on drop.
    let icon = unsafe { Owned::new(icon) };
    let mut parts = ICONINFO::default();
    // SAFETY: icon is valid; parts is a valid out pointer.
    unsafe { GetIconInfo(*icon, &raw mut parts) }.ok()?;
    // SAFETY: GetIconInfo allocated hbmColor; Owned deletes it on drop.
    let color = unsafe { Owned::new(parts.hbmColor) };
    // SAFETY: GetIconInfo allocated hbmMask; Owned deletes it on drop.
    let mask = unsafe { Owned::new(parts.hbmMask) };
    crate::windows::icons::icon_pixels(*color, *mask)
}

fn split_icon_spec(spec: &str) -> Option<(String, i32)> {
    let spec = spec.trim();
    let (path, index) = match spec.rsplit_once(',') {
        Some((p, i)) if i.trim().parse::<i32>().is_ok() => (p, i.trim().parse().ok()?),
        _ => (spec, 0),
    };
    let path = path.trim().trim_matches('"').trim();
    (!path.is_empty()).then(|| (path.to_owned(), index))
}

fn expand_env(text: &str) -> String {
    if !text.contains('%') {
        return text.to_owned();
    }
    let src = wide(text);
    let mut buf = vec![0u16; 1024];
    // SAFETY: src is NUL-terminated; buf is writable.
    let len = unsafe { ExpandEnvironmentStringsW(PCWSTR(src.as_ptr()), Some(&mut buf)) } as usize;
    if len == 0 || len > buf.len() {
        return text.to_owned();
    }
    String::from_utf16_lossy(&buf[..len.saturating_sub(1)])
}

// ───────────────────────── Win32 Registry Helpers ─────────────────────────

fn open_key(root: HKEY, path: &str) -> Option<Owned<HKEY>> {
    let path_w = wide(path);
    let mut handle = HKEY::default();
    // SAFETY: path_w is NUL-terminated; handle is a valid out pointer.
    let code = unsafe {
        RegOpenKeyExW(
            root,
            PCWSTR(path_w.as_ptr()),
            None,
            KEY_READ,
            &raw mut handle,
        )
    };
    if code != ERROR_SUCCESS {
        return None;
    }
    // SAFETY: RegOpenKeyExW opened this handle; Owned closes it on drop.
    Some(unsafe { Owned::new(handle) })
}

fn enum_subkeys(key: HKEY) -> Vec<String> {
    let mut out = Vec::new();
    let mut index = 0u32;
    let mut buf = [0u16; 256];
    loop {
        let mut len = buf.len() as u32;
        // SAFETY: key is valid; buf/len are valid out buffers.
        let code = unsafe {
            RegEnumKeyExW(
                key,
                index,
                Some(PWSTR(buf.as_mut_ptr())),
                &raw mut len,
                None,
                None,
                None,
                None,
            )
        };
        if code == ERROR_NO_MORE_ITEMS {
            break;
        }
        index += 1;
        if code == ERROR_SUCCESS && len > 0 {
            out.push(String::from_utf16_lossy(&buf[..len as usize]));
        }
    }
    out
}

fn value_exists(key: HKEY, name: &str) -> bool {
    let name_w = wide(name);
    let mut kind = REG_VALUE_TYPE(0);
    let mut size = 0u32;
    // SAFETY: key is valid and name_w is NUL-terminated.
    let code = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(name_w.as_ptr()),
            None,
            Some(&raw mut kind),
            None,
            Some(&raw mut size),
        )
    };
    code == ERROR_SUCCESS
}

fn read_reg_raw(key: HKEY, name: &str) -> Option<(REG_VALUE_TYPE, Vec<u8>)> {
    let name_w = wide(name);
    let mut kind = REG_VALUE_TYPE(0);
    let mut size = 0u32;
    // SAFETY: first query gets required size.
    let code = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(name_w.as_ptr()),
            None,
            Some(&raw mut kind),
            None,
            Some(&raw mut size),
        )
    };
    if code != ERROR_SUCCESS {
        return None;
    }
    let mut data = vec![0u8; size as usize];
    // SAFETY: data has `size` writable bytes.
    let code = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(name_w.as_ptr()),
            None,
            Some(&raw mut kind),
            Some(data.as_mut_ptr()),
            Some(&raw mut size),
        )
    };
    if code != ERROR_SUCCESS {
        return None;
    }
    data.truncate(size as usize);
    Some((kind, data))
}

fn bytes_to_u16s(data: &[u8]) -> Vec<u16> {
    data.as_chunks::<2>()
        .0
        .iter()
        .map(|&c| u16::from_le_bytes(c))
        .collect()
}

fn read_reg_string(key: HKEY, name: &str) -> Option<String> {
    let (kind, data) = read_reg_raw(key, name)?;
    if kind != REG_SZ && kind != REG_EXPAND_SZ {
        return None;
    }
    let u16s = bytes_to_u16s(&data);
    let end = u16s.iter().position(|&c| c == 0).unwrap_or(u16s.len());
    Some(String::from_utf16_lossy(&u16s[..end]))
}

fn read_reg_multi_sz(key: HKEY, name: &str) -> Vec<String> {
    let Some((kind, data)) = read_reg_raw(key, name) else {
        return Vec::new();
    };
    if kind != REG_MULTI_SZ {
        return Vec::new();
    }
    let u16s = bytes_to_u16s(&data);
    u16s.split(|&c| c == 0)
        .filter(|slice| !slice.is_empty())
        .map(String::from_utf16_lossy)
        .collect()
}

fn read_reg_bytes(key: HKEY, name: &str) -> Option<Vec<u8>> {
    let (kind, data) = read_reg_raw(key, name)?;
    if kind == REG_BINARY {
        return Some(data);
    }
    if kind == REG_SZ || kind == REG_EXPAND_SZ {
        let u16s = bytes_to_u16s(&data);
        let end = u16s.iter().position(|&c| c == 0).unwrap_or(u16s.len());
        return Some(String::from_utf16_lossy(&u16s[..end]).into_bytes());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_real_windows_shell_new_items_once() {
        let items = cached_items();
        assert!(!items.is_empty(), "should load Folder and ShellNew items");
        assert_eq!(items[0].action, ShellNewAction::Folder);
        assert!(!items[0].label.contains('&'));
        if items.len() > 1 {
            assert!(!items[1].label.contains('&'));
        }
        assert!(
            items.len() >= 3,
            "expected Folder + Shortcut + file types, got: {:?}",
            items
                .iter()
                .map(|i| (&i.label, &i.extension))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn cleans_win32_menu_mnemonics() {
        assert_eq!(clean_menu_label("&Shortcut"), "Shortcut");
        assert_eq!(clean_menu_label("快捷方式(&S)"), "快捷方式");
        assert_eq!(clean_menu_label("A && B"), "A & B");
    }

    #[test]
    fn splits_quoted_command_lines() {
        let (exe, args) = split_command_line(
            r#""C:\Program Files\AutoHotkey\UX\AutoHotkeyUX.exe" "C:\Program Files\AutoHotkey\UX\ui-newscript.ahk" "C:\My Docs\New.ahk""#,
        );
        assert_eq!(exe, r"C:\Program Files\AutoHotkey\UX\AutoHotkeyUX.exe");
        assert_eq!(
            args,
            [
                r"C:\Program Files\AutoHotkey\UX\ui-newscript.ahk",
                r"C:\My Docs\New.ahk",
            ]
        );
    }

    #[test]
    fn command_substitution_keeps_paths_single_arg_and_avoids_double_expansion() {
        let dir = Path::new(r"C:\work --injected\folder");
        let target = Path::new(r"C:\work --injected\folder\file%2name%L.ahk");
        let (exe, args) =
            expand_shell_new_command(r#""C:\Tools\script.exe" %1 %2 /dir=%L"#, dir, target);
        assert_eq!(exe, r"C:\Tools\script.exe");
        assert_eq!(
            args,
            [
                r"C:\work --injected\folder\file%2name%L.ahk",
                r"C:\work --injected\folder",
                r"/dir=C:\work --injected\folder\file%2name%L.ahk",
            ]
        );
    }

    #[test]
    fn template_copy_refuses_to_overwrite_existing_file() {
        let root = std::env::temp_dir().join(format!("iris-shell-new-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let src = root.join("src.txt");
        let existing = root.join("NewDoc.txt");
        std::fs::write(&src, b"template").unwrap();
        std::fs::write(&existing, b"original").unwrap();
        let item = ShellNewItem {
            label: "NewDoc".into(),
            default_stem: "NewDoc".into(),
            extension: ".txt".into(),
            action: ShellNewAction::Template(src),
            icon: None,
        };
        let created = create_item(&root, &item, "New").unwrap().unwrap();
        assert!(created.stamp.is_some());
        let created = created.path;
        assert_ne!(created, existing);
        assert_eq!(std::fs::read(&existing).unwrap(), b"original");
        assert_eq!(std::fs::read(&created).unwrap(), b"template");
        let _ = std::fs::remove_dir_all(&root);
    }
}
