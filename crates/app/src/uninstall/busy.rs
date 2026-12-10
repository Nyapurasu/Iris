//! Cooperative uninstall checks. Named events disappear when the last operation releases its handle.
use crate::shell::OpProgress;
use rust_i18n::t;
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::path::Path;
use std::sync::{Arc, OnceLock, Weak};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, HWND, LPARAM, S_FALSE, S_OK, WPARAM};
use windows::Win32::System::Threading::{CreateEventW, OpenEventW, SYNCHRONIZATION_SYNCHRONIZE};
use windows::Win32::UI::Controls::{
    TASKDIALOG_BUTTON, TASKDIALOG_NOTIFICATIONS, TASKDIALOGCONFIG, TD_WARNING_ICON,
    TDCBF_CANCEL_BUTTON, TDF_ALLOW_DIALOG_CANCELLATION, TDF_CALLBACK_TIMER, TDM_CLICK_BUTTON,
    TDN_BUTTON_CLICKED, TDN_TIMER, TaskDialogIndirect,
};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::{HRESULT, HSTRING, PCWSTR};

static ARCHIVE_WORK: parking_lot::Mutex<Vec<Weak<OpProgress>>> =
    parking_lot::Mutex::new(Vec::new());
pub(crate) fn track_archive_work(progress: &Arc<OpProgress>) {
    let mut active = ARCHIVE_WORK.lock();
    active.retain(|p| p.strong_count() != 0);
    active.push(Arc::downgrade(progress));
}
pub(crate) fn cancel_archive_work() {
    for progress in ARCHIVE_WORK.lock().drain(..).filter_map(|p| p.upgrade()) {
        progress
            .cancel
            .store(true, std::sync::atomic::Ordering::Release);
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Work {
    Files,
    Transfer,
    Editor,
}

impl Work {
    fn name(self) -> &'static [u16] {
        static NAMES: OnceLock<[Vec<u16>; 3]> = OnceLock::new();
        &NAMES.get_or_init(|| {
            let dir = crate::paths::local_dir().unwrap_or_default();
            let scope = iris_core::hash::fnv1a(dir.to_string_lossy().to_lowercase().as_bytes());
            // Tests must not observe work in other test processes or in a running Iris.
            #[cfg(test)]
            let scope = scope ^ u64::from(std::process::id());
            ["files", "transfer", "editor"]
                .map(|kind| iris_core::wide(format!(r"Local\Iris-Uninstall-{scope:016x}-{kind}")))
        })[self as usize]
    }
    pub(crate) fn hold(self) -> Option<OwnedHandle> {
        // SAFETY: the name is terminated and static; the returned reference is newly owned.
        unsafe { CreateEventW(None, true, false, PCWSTR(self.name().as_ptr())) }
            .map(|h| unsafe { OwnedHandle::from_raw_handle(h.0) })
            .map_err(|e| log::error!("Cannot register Iris activity: {e}"))
            .ok()
    }
    pub(super) fn active(self) -> bool {
        // SAFETY: the handle only tests existence and is closed immediately.
        match unsafe {
            OpenEventW(
                SYNCHRONIZATION_SYNCHRONIZE,
                false,
                PCWSTR(self.name().as_ptr()),
            )
        } {
            Ok(h) => {
                // SAFETY: OpenEventW returned a handle owned by this caller.
                drop(unsafe { OwnedHandle::from_raw_handle(h.0) });
                true
            }
            Err(e) => e.code() != ERROR_FILE_NOT_FOUND.to_hresult(),
        }
    }
}

pub(crate) fn work_active() -> bool {
    [Work::Files, Work::Editor, Work::Transfer]
        .into_iter()
        .any(Work::active)
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent kinds of activity can coexist"
)]
pub(crate) struct Busy {
    pub files: bool,
    pub transfer: bool,
    pub editor: bool,
    pub clipboard: bool,
    pub process: bool,
}
impl Busy {
    pub(crate) fn read(app: bool) -> Self {
        Self {
            files: app && Work::Files.active(),
            transfer: Work::Transfer.active(),
            editor: Work::Editor.active(),
            clipboard: clipboard_live(),
            process: false,
        }
    }
    fn description(self, app: bool) -> String {
        let mut lines = Vec::new();
        for (set, key) in [
            (self.files, "remove_busy.files"),
            (self.transfer, "remove_busy.transfer"),
            (self.clipboard, "remove_busy.clipboard"),
            (self.editor, "remove_busy.editor"),
            (self.process, "remove_busy.process"),
        ] {
            if set {
                lines.push(t!(key).into_owned());
            }
        }
        if app && self.editor {
            lines.push(
                t!(
                    "archive.copy_location",
                    path = crate::paths::scratch_dir().join("archive-open").display()
                )
                .into_owned(),
            );
        }
        lines.push(
            t!(if app {
                "remove_busy.app_force"
            } else {
                "remove_busy.extension_force"
            })
            .into_owned(),
        );
        lines.join("\n\n")
    }
}

// The clipboard can change owners or restore an older file list from its history.
// Only inspect its actual paths during an uninstall, memoizing successful reads for the same sequence.
fn clipboard_live() -> bool {
    use iris_platform::windows::fileops::{clipboard_files, clipboard_seq};
    static LAST: parking_lot::Mutex<Option<(u32, bool)>> = parking_lot::Mutex::new(None);
    let root = crate::paths::scratch_dir().join("archive-open");
    if !root.is_dir() {
        return false;
    }
    let seq = clipboard_seq();
    let cached = (*LAST.lock()).filter(|(previous, _)| seq != 0 && *previous == seq);
    if let Some((_, active)) = cached {
        return active;
    }
    let Ok(files) = clipboard_files() else {
        // A busy clipboard can be read again on the next dialog tick.
        return true;
    };
    let active = files.is_some_and(|(items, _)| items.paths.iter().any(|p| staged_path(&root, p)));
    if seq != 0 && seq == clipboard_seq() {
        *LAST.lock() = Some((seq, active));
    }
    active
}

fn staged_path(root: &Path, path: &Path) -> bool {
    path.strip_prefix(root)
        .ok()
        .and_then(|p| p.components().next())
        .is_some_and(|part| {
            iris_core::session_cache::random_suffix(&part.as_os_str().to_string_lossy(), "member-")
        })
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Choice {
    Ready,
    Force,
    Cancel,
}

struct Timer<'a> {
    initial: Busy,
    probe: &'a mut dyn FnMut() -> Busy,
    last: Instant,
    changed: bool,
}
const WAIT: i32 = 101;
const FORCE: i32 = 102;
unsafe extern "system" fn callback(
    hwnd: HWND,
    msg: TASKDIALOG_NOTIFICATIONS,
    w: WPARAM,
    _: LPARAM,
    data: isize,
) -> HRESULT {
    // SAFETY: TaskDialogIndirect runs synchronously on this thread and owns no reference beyond the call.
    let timer = unsafe { &mut *(data as *mut Timer<'_>) };
    if msg == TDN_TIMER && !timer.changed && timer.last.elapsed() >= Duration::from_secs(1) {
        timer.last = Instant::now();
        if (timer.probe)() != timer.initial {
            timer.changed = true;
            // SAFETY: hwnd belongs to this dialog and the button message carries no pointers.
            let _ = unsafe {
                PostMessageW(
                    Some(hwnd),
                    TDM_CLICK_BUTTON.0 as u32,
                    WPARAM(WAIT as usize),
                    LPARAM(0),
                )
            };
        }
    }
    if msg == TDN_BUTTON_CLICKED && w.0 == WAIT as usize && !timer.changed {
        S_FALSE
    } else {
        S_OK
    }
}

/// Keep the force choice available while waiting; refresh the consequences when the blockers change.
pub(crate) fn decide(app: bool, interactive: bool, mut probe: impl FnMut() -> Busy) -> Choice {
    loop {
        let initial = probe();
        if initial == Busy::default() {
            return Choice::Ready;
        }
        if !interactive {
            return Choice::Cancel;
        }
        let title = HSTRING::from(t!("remove_busy.title").as_ref());
        let message = HSTRING::from(initial.description(app));
        let wait = HSTRING::from(t!("remove_busy.wait").as_ref());
        let force = HSTRING::from(t!("remove_busy.force").as_ref());
        let buttons = [
            TASKDIALOG_BUTTON {
                nButtonID: WAIT,
                pszButtonText: PCWSTR(wait.as_ptr()),
            },
            TASKDIALOG_BUTTON {
                nButtonID: FORCE,
                pszButtonText: PCWSTR(force.as_ptr()),
            },
        ];
        let mut timer = Timer {
            initial,
            probe: &mut probe,
            last: Instant::now(),
            changed: false,
        };
        let mut config = TASKDIALOGCONFIG {
            cbSize: std::mem::size_of::<TASKDIALOGCONFIG>() as u32,
            dwFlags: TDF_CALLBACK_TIMER | TDF_ALLOW_DIALOG_CANCELLATION,
            dwCommonButtons: TDCBF_CANCEL_BUTTON,
            pszWindowTitle: windows::core::w!("Iris"),
            pszMainInstruction: PCWSTR(title.as_ptr()),
            pszContent: PCWSTR(message.as_ptr()),
            pButtons: buttons.as_ptr(),
            cButtons: 2,
            nDefaultButton: WAIT,
            pfCallback: Some(callback),
            lpCallbackData: std::ptr::from_mut(&mut timer) as isize,
            ..Default::default()
        };
        config.Anonymous1.pszMainIcon = TD_WARNING_ICON;
        let mut answer = 0;
        // SAFETY: config, strings, buttons, callback state and output outlive the native modal loop.
        if unsafe { TaskDialogIndirect(&raw const config, Some(&raw mut answer), None, None) }
            .is_err()
        {
            return Choice::Cancel;
        }
        match answer {
            FORCE if probe() == initial => return Choice::Force,
            WAIT | FORCE => {}
            _ => return Choice::Cancel,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipboard_paths_distinguish_staged_files_from_other_copies() {
        let root = Path::new(r"C:\Iris\archive-open");
        assert!(staged_path(root, &root.join("member-aBc123/report.xlsx")));
        assert!(!staged_path(root, &root.join("edit-aBc123/report.xlsx")));
        assert!(!staged_path(root, Path::new(r"C:\Documents\report.xlsx")));
    }

    #[test]
    #[ignore = "opens the native Windows uninstall prompt briefly on an interactive desktop"]
    fn native_wait_continues_when_the_last_operation_finishes() {
        let begin = Instant::now();
        assert_eq!(
            decide(true, true, || Busy {
                files: begin.elapsed() < Duration::from_millis(750),
                ..Default::default()
            }),
            Choice::Ready
        );
    }

    #[test]
    fn operations_hold_their_signal_until_the_last_reference_closes() {
        let first = Work::Editor.hold().unwrap();
        let second = Work::Editor.hold().unwrap();
        assert!(Work::Editor.active());
        drop(first);
        assert!(Work::Editor.active());
        drop(second);
        assert!(!Work::Editor.active());
    }

    #[test]
    fn unattended_removal_requires_idle_and_force_cancels_archive_worker() {
        assert_eq!(decide(true, false, Busy::default), Choice::Ready);
        assert_eq!(
            decide(false, false, || Busy {
                clipboard: true,
                ..Default::default()
            }),
            Choice::Cancel
        );
        let transfer = Arc::new(OpProgress::default());
        let unrelated = OpProgress::default();
        track_archive_work(&transfer);
        cancel_archive_work();
        assert!(transfer.cancel.load(std::sync::atomic::Ordering::Acquire));
        assert!(!unrelated.cancel.load(std::sync::atomic::Ordering::Acquire));
    }
}
