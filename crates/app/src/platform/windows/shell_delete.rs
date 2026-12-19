//! Interactive deletion in a Cloud Files sync root. Let the selection's
//! own Shell menu handle it, keeping extensions inside Iris's menu host.

use std::path::{Component, Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use iris_platform::error::PlatformError;
use iris_platform::windows::creation::shell_identity;
use rust_i18n::t;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    IDYES, MB_DEFBUTTON2, MB_ICONWARNING, MB_YESNO, MessageBoxW,
};
use windows::core::{HSTRING, w};

use crate::shell::{OpOutcome, OpProgress, ShellMenuEntry, WindowRef};
use crate::shell_host;

/// Never use translated menu labels, disabled commands or a submenu's verb.
fn delete_id(entries: &[ShellMenuEntry]) -> Option<u32> {
    let mut ids = entries.iter().filter_map(|entry| match entry {
        ShellMenuEntry::Item {
            id,
            verb: Some(verb),
            enabled: true,
            ..
        } if verb.eq_ignore_ascii_case("delete") && (1..=0x7fff).contains(id) => Some(*id),
        _ => None,
    });
    let id = ids.next()?;
    ids.next().is_none().then_some(id)
}

fn safe_name(path: &Path) -> bool {
    path.is_absolute()
        && path.file_name().is_some()
        && path.components().all(|part| match part {
            Component::Normal(name) => name
                .to_str()
                .is_some_and(|s| iris_core::path::validate_file_name(s).is_ok()),
            Component::Prefix(_) | Component::RootDir => true,
            _ => false,
        })
}

fn confirm(paths: &[PathBuf], owner: WindowRef) -> bool {
    let message = t!("confirm.shell_delete", count = paths.len());
    let mut text = message.into_owned();
    for path in paths.iter().take(3) {
        text.push_str("\n\n");
        text.push_str(&path.display().to_string());
    }
    if paths.len() > 3 {
        text.push_str("\n…");
    }
    let text = HSTRING::from(text);
    // SAFETY: owner is the originating Iris window and text lives through the dialog.
    let answer = unsafe {
        MessageBoxW(
            Some(HWND(owner.raw() as *mut _)),
            &text,
            w!("Iris"),
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
        )
    };
    answer == IDYES
}

/// None is strictly pre-dispatch: the standard recycle engine may still run.
/// Once invoked, even a host error may mean some items have already gone.
pub(super) fn run(
    paths: &[PathBuf],
    owner: WindowRef,
    progress: &OpProgress,
) -> Option<Result<OpOutcome, PlatformError>> {
    if paths.is_empty()
        || !paths.iter().all(|p| safe_name(p))
        || !super::fileops::can_shell_delete(paths)
    {
        return None;
    }
    let ids: Vec<_> = paths
        .iter()
        .map(|path| shell_identity(path))
        .collect::<Option<_>>()?;
    let menu = shell_host::query(paths, false, false)
        .map_err(|error| {
            log::warn!("recycle: Shell command unavailable: {error}");
        })
        .ok()?;
    let Some(id) = delete_id(&menu.entries) else {
        shell_host::release(menu.session);
        return None;
    };
    if progress.cancel.load(Ordering::Acquire)
        || !confirm(paths, owner)
        || paths.iter().zip(ids).any(|(path, expected)| {
            progress.cancel.load(Ordering::Acquire) || shell_identity(path) != Some(expected)
        })
        || progress.cancel.load(Ordering::Acquire)
    {
        shell_host::release(menu.session);
        return Some(Ok(OpOutcome::Cancelled));
    }
    log::info!(
        "recycle: invoking the Shell delete command for {} synced items",
        paths.len()
    );
    progress.shell_delete_sent.store(true, Ordering::Release);
    let result = shell_host::invoke(menu.session, id, (0, 0), Some(owner));
    Some(match result {
        Err(error) => Err(PlatformError::Host(error.to_string())),
        Ok(()) => verify(paths, progress, Duration::from_secs(2)),
    })
}

/// InvokeCommand can return before a provider updates the directory, or after
/// its confirmation was dismissed. Only count a disappearance from a live folder.
fn verify(
    paths: &[PathBuf],
    progress: &OpProgress,
    wait: Duration,
) -> Result<OpOutcome, PlatformError> {
    let started = Instant::now();
    let mut remaining: Vec<_> = paths.iter().collect();
    loop {
        if progress.cancel.load(Ordering::Acquire) {
            return Ok(OpOutcome::Cancelled);
        }
        remaining.retain(|path| {
            !std::fs::symlink_metadata(iris_core::path::verbatim(path))
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
                || !path.parent().is_some_and(Path::is_dir)
        });
        if remaining.is_empty() {
            return Ok(OpOutcome::Done);
        }
        if started.elapsed() >= wait {
            log::warn!(
                "recycle: Shell delete unconfirmed for {} of {} items",
                remaining.len(),
                paths.len()
            );
            let failed = remaining
                .into_iter()
                .map(|path| {
                    crate::shell::ItemFailure::new(
                        path.clone(),
                        iris_core::failure::FailReason::Other,
                        t!("error.shell_delete_unconfirmed").into_owned(),
                    )
                })
                .collect();
            // Local items may still be waiting. The app treats an Items error
            // as success for every path absent from that error's list.
            return Err(PlatformError::Stopped {
                partial: None,
                failed,
            });
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: u32, verb: &str, enabled: bool) -> ShellMenuEntry {
        ShellMenuEntry::Item {
            id,
            verb: Some(verb.into()),
            label: "删除".into(),
            access: None,
            enabled,
            checked: false,
            default: false,
            icon: None,
        }
    }

    #[test]
    fn requires_one_enabled_canonical_delete_verb() {
        assert_eq!(
            delete_id(&[item(1, "open", true), item(2, "DELETE", true)]),
            Some(2)
        );
        assert_eq!(delete_id(&[item(1, "delete", false)]), None);
        assert_eq!(delete_id(&[item(1, "open", true)]), None);
        assert_eq!(delete_id(&[item(0, "delete", true)]), None);
        assert_eq!(
            delete_id(&[item(1, "delete", true), item(2, "delete", true)]),
            None
        );
    }

    #[test]
    fn shell_names_must_round_trip() {
        assert!(safe_name(Path::new(r"C:\folder\照片 1.jpg")));
        for path in [r"C:\", r"..\a", r"C:\a\..\b", r"C:\a.\b", r"C:\x "] {
            assert!(!safe_name(Path::new(path)), "{path}");
        }
    }

    #[test]
    fn same_name_after_replacement_has_a_different_identity() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("selected");
        std::fs::write(&path, b"original").unwrap();
        let before = shell_identity(&path).unwrap();
        std::fs::rename(&path, temp.path().join("moved")).unwrap();
        std::fs::write(&path, b"replacement").unwrap();
        assert_ne!(shell_identity(&path), Some(before));
    }

    #[test]
    fn shell_dispatch_alone_is_not_success() {
        let dir = tempfile::tempdir().unwrap();
        let paths = [dir.path().join("gone"), dir.path().join("present")];
        std::fs::write(&paths[1], b"test").unwrap();
        let progress = OpProgress::default();
        assert!(matches!(
            verify(&paths[..1], &progress, Duration::ZERO),
            Ok(OpOutcome::Done)
        ));
        let Err(PlatformError::Stopped { failed, .. }) = verify(&paths, &progress, Duration::ZERO)
        else {
            panic!("partial completion must report the remaining file")
        };
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].path, paths[1]);
        assert!(verify(&[paths[0].join("offline")], &progress, Duration::ZERO).is_err());
        progress.cancel.store(true, Ordering::Release);
        assert!(matches!(
            verify(&paths, &progress, Duration::ZERO),
            Ok(OpOutcome::Cancelled)
        ));
    }

    #[test]
    #[ignore = "reads the installed Windows menu for temporary files without invoking it"]
    fn windows_offers_delete_for_an_ordinary_selection() {
        let dir = crate::platform::windows::long_tempdir("iris-shell-query-");
        let files = [dir.path().join("照片 1.txt"), dir.path().join("two.txt")];
        for file in &files {
            std::fs::write(file, b"test").unwrap();
        }
        assert!(super::super::fileops::can_shell_delete(&files));
        let menu = super::super::menu::query(&files, false, false).unwrap();
        let id = delete_id(&menu.entries);
        super::super::menu::release(menu.session);
        assert!(id.is_some(), "no enabled delete verb");
        assert!(files.iter().all(|path| path.exists()));
    }
}
