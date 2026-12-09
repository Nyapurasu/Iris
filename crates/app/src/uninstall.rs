//! Removing Iris from this PC: Settings > About > "Remove Iris from this PC", or
//! `arke --uninstall [--keep-settings] [--quiet] [--dry-run]` for package managers and scripts.
//!
//! Steps are reported in order. An error stops removal and keeps the executable available for retry.
//! 1. Quit the resident process (it holds the log and index files open).
//! 2. Remove the search service, if installed (administrator approval, `--indexd uninstall`).
//! 3. Hand folders back to File Explorer (`platform/windows/folder_handler.rs`); a kept settings
//!    file gets "Open folders in Iris" turned off.
//! 4. Delete the Start menu and "Start with Windows" shortcuts.
//! 5. Delete saved SFTP/WebDAV passwords (Credential Manager, `Iris:<host>`).
//! 6. Clear the taskbar jump list.
//! 7. Delete `%LOCALAPPDATA%\Iris` (index, log, downloaded updates) and, unless settings are
//!    kept, `%APPDATA%\Iris` (settings, workspaces, trusted host keys).
//! 8. Delete the exe once this process has exited (a hidden `cmd` that retries until the file is
//!    free), unless Scoop or winget installed it: then the package manager owns it. A copy the
//!    installer put in place is left to its uninstaller, which runs this with `--quiet` first and
//!    then removes the files, the Start menu shortcut and the entry in Settings > Apps; "Remove
//!    Iris from this PC" starts that uninstaller instead.
//!
//! - Another copy of Iris for this user (see [`other_copies`]) shares the search service, the folder
//!   handler, saved passwords, the jump list and both data folders. While one is left, only this
//!   copy's exe (and what points at it: the folder handler, the "Start with Windows" shortcut)
//!   goes, and only a resident process running this exe is asked to quit.
//! - Only Iris's own folders are deleted: a folder must be exactly `<base>\Iris` under the
//!   expected base and never a drive root or a profile folder, otherwise it is refused.
//! - The app doesn't remove itself in-process: it starts `arke --uninstall --wait-pid <pid>` and
//!   quits, so nothing of its own is open while the files go. That process shows the summary.
//! - Without `--quiet`, the command line asks first in a message box (a GUI program can't read
//!   the terminal reliably) and shows the summary the same way; `--quiet` asks nothing and only
//!   prints. The administrator prompt for the search service can't be skipped.
//! - `ARKE_UNINSTALL_SANDBOX` (automated checks with a temporary profile) leaves out the steps that
//!   reach beyond the profile folders: the search service, saved passwords and the jump list.

pub(crate) mod busy;

use std::path::{Path, PathBuf};

use rust_i18n::t;

use crate::platform::windows::uninstall_cleanup as cleanup;
use crate::update::PackageManager;
pub(super) use cleanup::pending_edits;

/// `iris.exe --uninstall ...`
pub(crate) const ARG: &str = "--uninstall";
const KEEP_SETTINGS: &str = "--keep-settings";
const QUIET: &str = "--quiet";
const DRY_RUN: &str = "--dry-run";
/// Internal: the app that started the uninstall; waited for before anything is removed.
const WAIT_PID: &str = "--wait-pid";
/// Test-only: leave out steps that reach beyond the (temporary) profile folders.
const SANDBOX_ENV: &str = "ARKE_UNINSTALL_SANDBOX";

/// Command line options of `--uninstall`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "models independent command-line options"
)]
pub(crate) struct Options {
    pub(crate) keep_settings: bool,
    discard_edits: bool,
    force: bool,
    keep_open_edits: bool,
    pub(crate) quiet: bool,
    pub(crate) dry_run: bool,
    /// Started by the app, which already asked: wait for it to exit first.
    pub(crate) wait_pid: Option<u32>,
}

impl Options {
    /// Parses the arguments after `--uninstall`.
    pub(crate) fn parse(args: &[String]) -> Self {
        let mut options = Self::default();
        let mut it = args.iter();
        while let Some(arg) = it.next() {
            match arg.as_str() {
                "--force-in-use" => options.force = true,
                "--keep-open-edits" => options.keep_open_edits = true,
                KEEP_SETTINGS => options.keep_settings = true,
                "--discard-edits" => options.discard_edits = true,
                QUIET => options.quiet = true,
                DRY_RUN => options.dry_run = true,
                WAIT_PID => options.wait_pid = it.next().and_then(|p| p.parse().ok()),
                _ => {}
            }
        }
        options
    }
}

/// What the plan depends on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Machine {
    pub(crate) exe: PathBuf,
    pub(crate) appdata: Option<PathBuf>,
    pub(crate) local_appdata: Option<PathBuf>,
    /// The package manager that owns the exe.
    pub(crate) manager: Option<PackageManager>,
    /// The installer put the exe here (`installer/arke.iss`); its uninstaller removes it.
    pub(crate) setup: bool,
    portable: Option<PathBuf>,
    temp: PathBuf,
    /// The search service is installed.
    pub(crate) service: bool,
    /// Only touch the profile folders and the exe (see `ARKE_UNINSTALL_SANDBOX`).
    pub(crate) sandbox: bool,
    /// Other copies of Iris this user keeps ([`other_copies`]).
    pub(crate) others: Vec<PathBuf>,
    /// What every copy shares but that points at this exe, so it goes with it.
    pub(crate) ours: Ours,
}

/// Shared things that start this copy's exe (and not another copy's).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Ours {
    /// The folder handler (folder verbs or Win+E).
    pub(crate) folder_handler: bool,
    /// The Start menu shortcut, or there is none.
    pub(crate) start_menu: bool,
    /// The "Start with Windows" shortcut, or there is none.
    pub(crate) startup: bool,
}

impl Machine {
    /// This PC, as seen from the environment. `service`: whether the search service is installed
    /// (the app already knows; the command line asks Windows).
    pub(crate) fn detect(service: bool) -> Option<Self> {
        let env = |name: &str| {
            std::env::var_os(name)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
        };
        let sandbox = std::env::var_os(SANDBOX_ENV).is_some();
        let exe = std::env::current_exe().ok()?;
        let appdata = env("APPDATA");
        // A shortcut that is missing or starts this exe is this copy's to remove.
        let ours = |link: PathBuf| {
            !link.exists()
                || crate::platform::windows::read_shortcut(&link)
                    .is_some_and(|(target, _)| crate::instance::same_file(&target, &exe))
        };
        let start_menu_ours = appdata
            .as_ref()
            .is_none_or(|a| ours(crate::platform::windows::start_menu_shortcut(a)));
        let startup_ours = appdata
            .as_ref()
            .is_none_or(|a| ours(crate::platform::windows::autostart_shortcut(a)));
        Some(Self {
            portable: crate::paths::portable_dir().map(Path::to_owned),
            temp: std::env::temp_dir(),
            others: if sandbox {
                Vec::new()
            } else {
                other_copies(&exe)
            },
            ours: Ours {
                folder_handler: crate::platform::windows::folder_handler::handled_by_this_exe(),
                start_menu: start_menu_ours,
                startup: startup_ours,
            },
            appdata,
            local_appdata: env("LOCALAPPDATA"),
            manager: crate::update::package_manager(),
            setup: crate::update::installed_by_setup(),
            service: service && !sandbox,
            sandbox,
            exe,
        })
    }
}

/// The installer's entry in Settings > Apps (`AppId` in `installer/arke.iss`).
const SETUP_UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{6F95819B-AF2A-4EB9-BDAB-659372B310D4}_is1";

/// Other copies of Iris this user has: installed by the installer (for this user or for all
/// users), by winget or by Scoop, in the usual per-user folder, or running now in this session
/// (a portable copy). They share the search service, the folder handler, saved passwords, the
/// jump list and the data folders with this one. Only reads.
pub(crate) fn other_copies(exe: &Path) -> Vec<PathBuf> {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    let env = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let mut candidates: Vec<PathBuf> = [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE]
        .into_iter()
        .filter_map(|root| {
            crate::platform::windows::read_reg_string(root, SETUP_UNINSTALL_KEY, "InstallLocation")
        })
        .map(|dir| PathBuf::from(dir).join("iris.exe"))
        .collect();
    if let Some(local) = env("LOCALAPPDATA") {
        candidates.push(local.join(r"Programs\Iris\iris.exe"));
        // winget's portable install: Packages\IrisExplorer.Iris_<source>\iris.exe
        if let Ok(dirs) = std::fs::read_dir(local.join(r"Microsoft\WinGet\Packages")) {
            candidates.extend(
                dirs.flatten()
                    .filter(|d| {
                        d.file_name()
                            .to_string_lossy()
                            .starts_with("IrisExplorer.Iris_")
                    })
                    .map(|d| d.path().join("iris.exe")),
            );
        }
    }
    let scoop_roots = [
        env("SCOOP"),
        env("SCOOP_GLOBAL"),
        env("USERPROFILE").map(|p| p.join("scoop")),
        env("ProgramData").map(|p| p.join("scoop")),
    ];
    candidates.extend(
        scoop_roots
            .into_iter()
            .flatten()
            .map(|root| root.join(r"apps\iris\current\iris.exe")),
    );
    candidates.extend(running_copies());
    distinct_others(exe, candidates)
}

/// `candidates` that are files, aren't `exe` and aren't listed twice.
fn distinct_others(exe: &Path, candidates: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    use crate::instance::same_file;
    let mut out: Vec<PathBuf> = Vec::new();
    for path in candidates {
        if path.is_file() && !same_file(&path, exe) && !out.iter().any(|o| same_file(o, &path)) {
            out.push(path);
        }
    }
    out
}

/// The exes of Iris processes in this session (`arke*.exe`, not the search service, which runs
/// in session 0 as `iris-indexd.exe`).
fn running_copies() -> Vec<PathBuf> {
    use windows::Win32::System::ProcessStatus::EnumProcesses;
    use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
    let mut pids = vec![0u32; 4096];
    let mut used = 0u32;
    let bytes = u32::try_from(pids.len() * 4).unwrap_or(u32::MAX);
    // SAFETY: `pids` is writable for `bytes` bytes; `used` is a valid out pointer.
    if unsafe { EnumProcesses(pids.as_mut_ptr(), bytes, &raw mut used) }.is_err() {
        return Vec::new();
    }
    pids.truncate(used as usize / 4);
    let session = |pid: u32| {
        let mut id = 0u32;
        // SAFETY: valid out pointer.
        unsafe { ProcessIdToSessionId(pid, &raw mut id) }
            .is_ok()
            .then_some(id)
    };
    let mine = session(std::process::id());
    pids.into_iter()
        .filter(|&pid| pid != 0 && session(pid) == mine)
        .filter_map(crate::instance::process_exe)
        .filter(|path| {
            let is_exe = path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("exe"));
            let stem = path
                .file_stem()
                .map_or_default(|n| n.to_string_lossy().to_lowercase());
            is_exe && (stem == "iris" || stem.starts_with("iris-")) && stem != "iris-indexd"
        })
        .collect()
}

/// Which shortcut a step deletes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Shortcut {
    StartMenu,
    Startup,
}

/// One thing the uninstall does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    QuitArke,
    RemoveService,
    /// Hand folders back to File Explorer; with kept settings, also turn the setting off in this
    /// file.
    RestoreFolderHandler {
        settings: Option<PathBuf>,
    },
    DeleteShortcut(Shortcut, PathBuf),
    ForgetPasswords,
    ClearJumpList,
    /// `%LOCALAPPDATA%\Iris`: rebuilt by Iris, nothing of the user's.
    DeleteData(PathBuf),
    Scratch(PathBuf),
    Portable(PathBuf, bool),
    PluginProfiles(PathBuf),
    /// `%APPDATA%\Iris`: settings, workspaces, trusted host keys.
    DeleteSettings(PathBuf),
    KeepSettings(PathBuf),
    DeleteExe(PathBuf),
    KeepExe(PackageManager),
    /// The installer's uninstaller removes the files and the Start menu shortcut.
    LeaveToSetup,
    /// Another copy of Iris stays, with everything it shares with this one.
    KeepShared(PathBuf),
}

/// The steps for this PC, in order.
pub(crate) fn plan(m: &Machine, keep_settings: bool) -> Vec<Step> {
    if let Some(data) = &m.portable {
        let mut steps = vec![Step::QuitArke, Step::Scratch(data.join("scratch"))];
        if !m.sandbox {
            steps.push(Step::PluginProfiles(data.join("plugin-sessions")));
        }
        steps.push(Step::Portable(data.clone(), keep_settings));
        steps.push(match m.manager {
            Some(manager) => Step::KeepExe(manager),
            None if m.setup => Step::LeaveToSetup,
            None => Step::DeleteExe(m.exe.clone()),
        });
        return steps;
    }
    if let Some(other) = m.others.first() {
        return plan_with_other_copy(m, other);
    }
    let arke = |base: &PathBuf| base.join(crate::paths::APP_DIR);
    let mut steps = vec![Step::QuitArke];
    if !m.sandbox {
        steps.push(Step::RestoreFolderHandler {
            settings: m
                .appdata
                .as_ref()
                .filter(|_| keep_settings)
                .map(|a| arke(a).join("settings.json")),
        });
    }
    if m.service {
        steps.push(Step::RemoveService);
    }
    if let Some(appdata) = &m.appdata {
        // The installer's own Start menu shortcut goes with its uninstaller.
        if !m.setup && m.ours.start_menu {
            steps.push(Step::DeleteShortcut(
                Shortcut::StartMenu,
                crate::platform::windows::start_menu_shortcut(appdata),
            ));
        }
        if m.ours.startup {
            steps.push(Step::DeleteShortcut(
                Shortcut::Startup,
                crate::platform::windows::autostart_shortcut(appdata),
            ));
        }
    }
    if !m.sandbox {
        steps.push(Step::ForgetPasswords);
        steps.push(Step::ClearJumpList);
    }
    steps.push(Step::Scratch(m.temp.join(crate::paths::APP_DIR)));
    if let Some(local) = &m.local_appdata {
        if !m.sandbox {
            steps.push(Step::PluginProfiles(arke(local).join("plugin-sessions")));
        }
        steps.push(Step::DeleteData(arke(local)));
    }
    if let Some(appdata) = &m.appdata {
        steps.push(if keep_settings {
            Step::KeepSettings(arke(appdata))
        } else {
            Step::DeleteSettings(arke(appdata))
        });
    }
    steps.push(match m.manager {
        Some(manager) => Step::KeepExe(manager),
        None if m.setup => Step::LeaveToSetup,
        None => Step::DeleteExe(m.exe.clone()),
    });
    steps
}

/// [`plan`] while `other` (another copy of Iris) stays: only this copy and what points at it go.
fn plan_with_other_copy(m: &Machine, other: &Path) -> Vec<Step> {
    let mut steps = vec![Step::QuitArke, Step::KeepShared(other.to_path_buf())];
    if m.ours.folder_handler {
        // Folders go back to File Explorer, so the shared setting reads off; the other copy can
        // turn it on again for itself.
        steps.push(Step::RestoreFolderHandler {
            settings: m
                .appdata
                .as_ref()
                .map(|a| a.join(crate::paths::APP_DIR).join("settings.json")),
        });
    }
    if let Some(appdata) = &m.appdata {
        // Every copy uses the same shortcut names: only the ones that start this exe go.
        if !m.setup && m.ours.start_menu {
            steps.push(Step::DeleteShortcut(
                Shortcut::StartMenu,
                crate::platform::windows::start_menu_shortcut(appdata),
            ));
        }
        if m.ours.startup {
            steps.push(Step::DeleteShortcut(
                Shortcut::Startup,
                crate::platform::windows::autostart_shortcut(appdata),
            ));
        }
    }
    steps.push(match m.manager {
        Some(manager) => Step::KeepExe(manager),
        None if m.setup => Step::LeaveToSetup,
        None => Step::DeleteExe(m.exe.clone()),
    });
    steps
}

/// Why a path was not deleted.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum Refused {
    /// Not Iris's own folder (or file), so it is never deleted.
    #[error("{}", t!("uninstall.refused", path = .0.display().to_string()))]
    NotArke(PathBuf),
}

/// Checks that `folder` is Iris's own: `<base>\Iris`, where `base` is an absolute folder below a
/// drive root and not the folder holding user profiles (`C:\Users`).
pub(crate) fn check_folder(folder: &Path) -> Result<(), Refused> {
    let refuse = || Refused::NotArke(folder.to_path_buf());
    let named_arke = folder
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case(crate::paths::APP_DIR));
    let base = folder.parent().ok_or_else(refuse)?;
    let base_is_root = base.parent().is_none();
    let base_holds_profiles = base
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("Users"));
    let is_profile = std::env::var_os("USERPROFILE")
        .is_some_and(|p| iris_core::path::same(Path::new(&p), folder));
    if !folder.is_absolute() || !named_arke || base_is_root || base_holds_profiles || is_profile {
        return Err(refuse());
    }
    Ok(())
}

/// Checks that `exe` can go: an absolute `.exe` path the hidden `cmd` can quote safely.
fn check_exe(exe: &Path) -> Result<(), Refused> {
    let text = exe.to_string_lossy();
    let is_exe = exe
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("exe"));
    if !exe.is_absolute() || !is_exe || exe.parent().is_none() || text.contains(['%', '"']) {
        return Err(Refused::NotArke(exe.to_path_buf()));
    }
    Ok(())
}

/// The `cmd` command line that deletes `exe` (and `exe.old`, left by an update) once nothing runs
/// it: a running exe can't be deleted, so it retries every second for a minute.
fn delete_exe_command(exe: &Path) -> String {
    let exe = exe.display();
    format!(
        "/d /q /c for /l %i in (1,1,60) do @(del /f /q \"{exe}.old\" 2>nul & \
         if exist \"{exe}\" (del /f /q \"{exe}\" 2>nul & \
         if exist \"{exe}\" ping -n 2 127.0.0.1 >nul))"
    )
}

/// Starts the hidden `cmd` that deletes the exe after this process exits.
fn schedule_exe_deletion(exe: &Path) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt as _;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    let system =
        std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
    let mut command = delete_exe_command(exe);
    if let Some(data) = crate::paths::portable_dir() {
        // The directory survives a failed self-delete. rd only removes an empty directory.
        use std::fmt::Write as _;
        let _ = write!(
            command,
            " & if not exist \"{}\" rd \"{}\" 2>nul",
            exe.display(),
            data.display()
        );
    }
    std::process::Command::new(system.join("System32").join("cmd.exe"))
        .raw_arg(command)
        .current_dir(std::env::temp_dir())
        .creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(drop)
}

/// How a step went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// Done, with an optional note (how many passwords, when the exe goes).
    Done(Option<String>),
    /// Nothing to do, and why.
    Skipped(String),
    Failed(String),
}

/// Ends every other process running `exe` (this one excepted) and returns how many: what is
/// left once the resident Iris has quit is context menu helpers finishing a command.
fn same_exe_processes(exe: &Path, terminate: bool) -> usize {
    use windows::Win32::System::ProcessStatus::EnumProcesses;
    use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
        PROCESS_TERMINATE, QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
    };
    use windows::core::Owned;
    let mut pids = vec![0u32; 4096];
    let mut used = 0u32;
    let bytes = u32::try_from(pids.len() * 4).unwrap_or(u32::MAX);
    // SAFETY: `pids` is writable for `bytes` bytes; `used` is a valid out pointer.
    if unsafe { EnumProcesses(pids.as_mut_ptr(), bytes, &raw mut used) }.is_err() {
        return 0;
    }
    pids.truncate(used as usize / 4);
    let me = std::process::id();
    let session = |pid| {
        let mut id = 0;
        // SAFETY: Windows writes the session ID into this valid out parameter.
        unsafe { ProcessIdToSessionId(pid, &raw mut id) }
            .ok()
            .map(|()| id)
    };
    let Some(ours) = session(me) else { return 0 };
    let mut matches = 0;
    for pid in pids
        .into_iter()
        .filter(|&p| p != 0 && p != me && session(p) == Some(ours))
    {
        // SAFETY: plain Win32 call; no pointers.
        let Ok(process) = (unsafe {
            OpenProcess(
                if terminate {
                    PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | PROCESS_SYNCHRONIZE
                } else {
                    PROCESS_QUERY_LIMITED_INFORMATION
                },
                false,
                pid,
            )
        }) else {
            continue;
        };
        // SAFETY: OpenProcess returned a new handle that only this loop pass holds.
        let process = unsafe { Owned::new(process) };
        let mut buf = [0u16; 1024];
        let mut len = u32::try_from(buf.len()).unwrap_or(0);
        // SAFETY: `buf` is writable for `len` characters; the handle has query access.
        let named = unsafe {
            QueryFullProcessImageNameW(
                *process,
                PROCESS_NAME_WIN32,
                windows::core::PWSTR(buf.as_mut_ptr()),
                &raw mut len,
            )
        }
        .is_ok();
        let path = PathBuf::from(String::from_utf16_lossy(&buf[..len as usize]));
        if named && crate::instance::same_file(&path, exe) {
            matches += 1;
            if !terminate {
                continue;
            }
            // SAFETY: the handle has terminate access.
            let terminated = unsafe { TerminateProcess(*process, 1) };
            if terminated.is_ok() {
                // Ignored: the process is ending either way; this only gives it a moment to.
                // SAFETY: the handle has synchronize access.
                let _ = unsafe { WaitForSingleObject(*process, 3000) };
            }
        }
    }
    matches
}

/// Short description of a step, for the confirmation list and the summary.
pub(crate) fn label(step: &Step) -> String {
    let path = |p: &Path| p.display().to_string();
    match step {
        Step::QuitArke => t!("uninstall.step_quit"),
        Step::RemoveService => t!("uninstall.step_service"),
        Step::RestoreFolderHandler { .. } => t!("uninstall.step_takeover"),
        Step::DeleteShortcut(Shortcut::StartMenu, _) => t!("uninstall.step_start_menu"),
        Step::DeleteShortcut(Shortcut::Startup, _) => t!("uninstall.step_startup"),
        Step::ForgetPasswords => t!("uninstall.step_passwords"),
        Step::ClearJumpList => t!("uninstall.step_jump_list"),
        Step::Scratch(p) => t!("uninstall.scratch", path = path(p)),
        Step::Portable(p, _) => t!("uninstall.portable", path = path(p)),
        Step::PluginProfiles(_) => t!("uninstall.profiles"),
        Step::DeleteData(p) => t!("uninstall.step_data", path = path(p)),
        Step::DeleteSettings(p) => t!("uninstall.step_settings", path = path(p)),
        Step::KeepSettings(p) => t!("uninstall.step_keep_settings", path = path(p)),
        Step::DeleteExe(p) => t!("uninstall.step_exe", path = path(p)),
        Step::KeepExe(m) => t!(
            "uninstall.step_keep_exe",
            manager = m.name(),
            command = m.uninstall_command()
        ),
        Step::LeaveToSetup => t!("uninstall.step_leave_to_setup"),
        Step::KeepShared(other) => t!("uninstall.step_keep_shared", path = path(other)),
    }
    .into_owned()
}

fn io_error(err: &std::io::Error) -> Outcome {
    Outcome::Failed(err.to_string())
}

/// Runs one step. Blocking.
#[expect(
    clippy::too_many_lines,
    reason = "keeps uninstall step dispatch together"
)]
fn run_step(
    step: &Step,
    exe: &Path,
    discard_edits: bool,
    force: &mut bool,
    keep_open_edits: &mut bool,
    interactive: bool,
) -> Outcome {
    match step {
        Step::QuitArke => {
            if !*force {
                match busy::decide(true, interactive, || busy::Busy::read(true)) {
                    busy::Choice::Ready => {}
                    busy::Choice::Force => {
                        *keep_open_edits |= busy::Work::Editor.active();
                        *force = true;
                    }
                    busy::Choice::Cancel => {
                        return Outcome::Failed(t!("remove_busy.declined").into_owned());
                    }
                }
            }
            loop {
                if *force {
                    *keep_open_edits |= busy::Work::Editor.active();
                }
                let quit = crate::platform::windows::quit_for_uninstall(exe, *force);
                if same_exe_processes(exe, false) == 0 {
                    return match quit {
                        crate::instance::Quit::OtherCopy(other) => Outcome::Skipped(
                            t!(
                                "uninstall.other_running",
                                path = other.display().to_string()
                            )
                            .into_owned(),
                        ),
                        crate::instance::Quit::StillRunning => {
                            Outcome::Failed(t!("uninstall.still_running").into_owned())
                        }
                        crate::instance::Quit::Gone => Outcome::Done(None),
                    };
                }
                if !*force && busy::Busy::read(true) != busy::Busy::default() {
                    // A new operation raced the conditional quit. Wait for it, then ask the
                    // resident to exit again while idle.
                    match busy::decide(true, interactive, || busy::Busy::read(true)) {
                        busy::Choice::Cancel => {
                            return Outcome::Failed(t!("remove_busy.declined").into_owned());
                        }
                        busy::Choice::Force => *force = true,
                        busy::Choice::Ready => {}
                    }
                    continue;
                }
                // A standalone window or helper may not own the resident pipe. Only an explicit
                // force choice here may terminate another process from this session and executable.
                match busy::decide(true, interactive, || busy::Busy {
                    process: same_exe_processes(exe, false) > 0,
                    ..busy::Busy::read(true)
                }) {
                    busy::Choice::Ready => {}
                    busy::Choice::Cancel => {
                        return Outcome::Failed(t!("remove_busy.declined").into_owned());
                    }
                    busy::Choice::Force => {
                        *force = true;
                        *keep_open_edits |= busy::Work::Editor.active();
                        same_exe_processes(exe, true);
                        return if same_exe_processes(exe, false) == 0 {
                            Outcome::Done(None)
                        } else {
                            Outcome::Failed(t!("uninstall.still_running").into_owned())
                        };
                    }
                }
            }
        }
        Step::RemoveService => {
            let Some(sid) = crate::platform::sys::current_user_sid() else {
                return Outcome::Failed("Cannot identify the Windows user".into());
            };
            match crate::platform::windows::run_elevated(
                exe,
                &format!("--indexd uninstall --user {sid}"),
            ) {
                Ok(0) => Outcome::Done(None),
                Ok(code) => Outcome::Failed(t!("uninstall.exit_code", code = code).into_owned()),
                Err(err) => Outcome::Failed(err.to_string()),
            }
        }
        Step::RestoreFolderHandler { settings } => {
            if let Err(err) = crate::platform::windows::folder_handler::restore_folder_handler() {
                return Outcome::Failed(err.to_string());
            }
            if settings
                .as_deref()
                .is_some_and(|path| !crate::settings::turn_off_takeover(path))
            {
                return Outcome::Failed(t!("uninstall.settings_unreadable").into_owned());
            }
            Outcome::Done(None)
        }
        Step::DeleteShortcut(_, path) => {
            if !path.exists() {
                return Outcome::Skipped(t!("uninstall.none").into_owned());
            }
            crate::platform::windows::remove_shortcut(path)
                .map_or_else(|e| io_error(&e), |()| Outcome::Done(None))
        }
        Step::ForgetPasswords => match iris_remote::creds::forget_all() {
            Ok(0) => Outcome::Skipped(t!("uninstall.none").into_owned()),
            Ok(n) => Outcome::Done(Some(tn!("uninstall.passwords_removed", n).into_owned())),
            Err(err) => Outcome::Failed(err.to_string()),
        },
        Step::ClearJumpList => {
            crate::platform::windows::jumplist::clear(crate::platform::windows::taskbar_app_id())
                .map_or_else(|e| Outcome::Failed(e.to_string()), |()| Outcome::Done(None))
        }
        Step::Scratch(root) => cleanup::scratch(root, discard_edits, *keep_open_edits)
            .map_or_else(|e| io_error(&e), Outcome::Done),
        Step::Portable(data, keep) => cleanup::portable(exe, data, *keep)
            .map_or_else(|e| io_error(&e), |()| Outcome::Done(None)),
        Step::PluginProfiles(sessions) => cleanup::plugin_profiles(sessions)
            .map_or_else(|e| io_error(&e), |()| Outcome::Done(None)),
        Step::DeleteData(folder) | Step::DeleteSettings(folder) => delete_folder(folder),
        Step::KeepSettings(_) | Step::KeepExe(_) | Step::LeaveToSetup | Step::KeepShared(_) => {
            Outcome::Done(None)
        }
        Step::DeleteExe(path) => match check_exe(path) {
            Err(refused) => Outcome::Failed(refused.to_string()),
            Ok(()) => schedule_exe_deletion(path).map_or_else(
                |e| io_error(&e),
                |()| Outcome::Done(Some(t!("uninstall.exe_later").into_owned())),
            ),
        },
    }
}

/// Deletes one of Iris's folders after [`check_folder`].
fn delete_folder(folder: &Path) -> Outcome {
    if let Err(refused) = check_folder(folder) {
        return Outcome::Failed(refused.to_string());
    }
    match std::fs::symlink_metadata(folder) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Outcome::Skipped(t!("uninstall.none").into_owned())
        }
        Err(e) => io_error(&e),
        // A link (junction) is removed itself; what it points to stays.
        Ok(meta) if meta.file_type().is_symlink() => std::fs::remove_dir(folder)
            .or_else(|_| std::fs::remove_file(folder))
            .map_or_else(|e| io_error(&e), |()| Outcome::Done(None)),
        Ok(_) => {
            std::fs::remove_dir_all(folder).map_or_else(|e| io_error(&e), |()| Outcome::Done(None))
        }
    }
}

/// One line of the summary.
pub(crate) fn report_line(step: &Step, outcome: &Outcome) -> String {
    let label = label(step);
    match outcome {
        Outcome::Done(None) => format!("✓ {label}"),
        Outcome::Done(Some(note)) => format!("✓ {label} ({note})"),
        Outcome::Skipped(why) => format!("– {label} ({why})"),
        Outcome::Failed(err) => format!("✗ {label}: {err}"),
    }
}

/// The whole summary, and whether everything went through.
fn summary(results: &[(Step, Outcome)]) -> (String, bool) {
    let ok = results
        .iter()
        .all(|(_, o)| !matches!(o, Outcome::Failed(_)));
    let head = if ok {
        t!("uninstall.summary_ok")
    } else {
        t!("uninstall.summary_failed")
    };
    let lines: Vec<String> = results.iter().map(|(s, o)| report_line(s, o)).collect();
    (format!("{head}\n\n{}", lines.join("\n")), ok)
}

/// Waits up to 30 s for the app that started the uninstall to exit.
fn wait_for_exit(pid: u32) {
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };
    use windows::core::Owned;
    // SAFETY: only requests wait access; no pointers.
    if let Ok(handle) = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) } {
        // SAFETY: OpenProcess returned a new handle that only this function holds.
        let handle = unsafe { Owned::new(handle) };
        // Ignored: the uninstall goes on the same way whether the app exited or the wait timed
        // out.
        // SAFETY: the handle has synchronize access.
        let _ = unsafe { WaitForSingleObject(*handle, 30_000) };
    }
}

/// A message box from this windowless process. Returns whether the user chose Yes (or OK).
fn message_box(text: &str, ask: bool, warning: bool) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        IDOK, IDYES, MB_DEFBUTTON2, MB_ICONINFORMATION, MB_ICONWARNING, MB_OK, MB_SETFOREGROUND,
        MB_YESNO, MessageBoxW,
    };
    use windows::core::PCWSTR;
    let text = iris_core::wide(text);
    let title = iris_core::wide("Iris");
    let mut style = MB_SETFOREGROUND;
    style |= if ask { MB_YESNO | MB_DEFBUTTON2 } else { MB_OK };
    style |= if ask || warning {
        MB_ICONWARNING
    } else {
        MB_ICONINFORMATION
    };
    // SAFETY: both strings are NUL-terminated and outlive the call.
    let answer = unsafe { MessageBoxW(None, PCWSTR(text.as_ptr()), PCWSTR(title.as_ptr()), style) };
    answer == IDYES || answer == IDOK
}

/// `arke --uninstall ...`: runs everything and returns the exit code (1 if a step failed).
pub(crate) fn run_cli(args: &[String]) -> std::process::ExitCode {
    use crate::bench_index::console;
    let options = Options::parse(args);
    let attached = console::attach();
    let lead = if attached { "\n" } else { "" };
    if let Some(pid) = options.wait_pid {
        wait_for_exit(pid);
    }
    // Asks the service manager only; nothing is changed.
    let Some(machine) = Machine::detect(iris_indexd::client::needs_uninstall()) else {
        console::stderr("iris: cannot find its own exe\n");
        return std::process::ExitCode::FAILURE;
    };
    let steps = plan(&machine, options.keep_settings);
    if steps.iter().any(|step| matches!(step, Step::DeleteExe(_)))
        && let Err(error) = check_exe(&machine.exe)
    {
        console::stderr(&format!("{error}\n"));
        return std::process::ExitCode::FAILURE;
    }
    let list: Vec<String> = steps
        .iter()
        .filter(|s| !matches!(s, Step::QuitArke))
        .map(|s| format!("• {}", label(s)))
        .collect();
    let list = list.join("\n");
    if options.dry_run {
        console::stdout(&format!("{lead}{}\n{list}\n", t!("uninstall.intro")));
        return std::process::ExitCode::SUCCESS;
    }
    // From the app the user already confirmed; from a terminal, ask (unless quiet).
    let ask = options.wait_pid.is_none() && !options.quiet;
    if ask
        && !message_box(
            &format!(
                "{}\n\n{}\n{list}",
                t!("uninstall.confirm_title"),
                t!("uninstall.intro")
            ),
            true,
            true,
        )
    {
        return std::process::ExitCode::FAILURE;
    }
    console::stdout(lead);
    let interactive = !options.quiet || args.iter().any(|a| a == "--report-failure");
    let mut force = options.force;
    let mut keep_open_edits = options.force && options.keep_open_edits;
    let results = execute(steps, |step| {
        run_step(
            step,
            &machine.exe,
            options.discard_edits,
            &mut force,
            &mut keep_open_edits,
            interactive,
        )
    });
    let (text, ok) = summary(&results);
    if !options.quiet || (!ok && args.iter().any(|arg| arg == "--report-failure")) {
        message_box(&text, false, !ok);
    }
    if ok {
        std::process::ExitCode::SUCCESS
    } else {
        std::process::ExitCode::FAILURE
    }
}

fn execute(steps: Vec<Step>, mut run: impl FnMut(&Step) -> Outcome) -> Vec<(Step, Outcome)> {
    let mut results = Vec::new();
    for step in steps {
        let outcome = run(&step);
        let failed = matches!(outcome, Outcome::Failed(_));
        crate::bench_index::console::stdout(&format!("{}\n", report_line(&step, &outcome)));
        results.push((step, outcome));
        if failed {
            break;
        }
    }
    results
}

/// From the app: starts `arke --uninstall --wait-pid <this> [--keep-settings]`, which finishes
/// after the app has quit. The caller quits right after this returns `Ok`.
pub(crate) fn start_from_app(
    keep_settings: bool,
    discard_edits: bool,
    force: bool,
) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt as _;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    // A test pressing "Remove Iris" (the keyboard reach tests press every button) would start
    // the test binary as the uninstaller and quit the app under the test: it gets the error
    // instead, which the dialog shows.
    if cfg!(test) {
        return Err(std::io::Error::other("tests never remove Iris"));
    }
    let keep_open_edits = force && busy::Work::Editor.active();
    let exe = std::env::current_exe()?;
    if crate::update::installed_by_setup()
        && let Some(dir) = exe.parent()
    {
        // The installer's uninstaller: it runs `--uninstall --quiet` for Iris's own changes, then
        // removes the files and the entry in Settings > Apps. The user already confirmed here.
        return std::process::Command::new(dir.join(crate::update::SETUP_UNINSTALLER))
            .arg("/SILENT")
            .arg("/FROMIRIS")
            .args(force.then_some("/FORCEINUSE"))
            .args(keep_open_edits.then_some("/KEEPOPENEDITS"))
            .args(discard_edits.then_some("/DISCARDEDITS"))
            .arg(if keep_settings {
                "/KEEPSETTINGS"
            } else {
                "/REMOVESETTINGS"
            })
            .current_dir(std::env::temp_dir())
            .spawn()
            .map(drop);
    }
    let mut command = std::process::Command::new(exe);
    command
        .arg(ARG)
        .arg(WAIT_PID)
        .arg(std::process::id().to_string())
        // The summary in the language the app shows now (the settings may be gone by then).
        .env("ARKE_LANG", &*rust_i18n::locale())
        .current_dir(std::env::temp_dir())
        .creation_flags(CREATE_NO_WINDOW);
    if force {
        command.arg("--force-in-use");
    }
    if keep_open_edits {
        command.arg("--keep-open-edits");
    }
    if discard_edits {
        command.arg("--discard-edits");
    }
    if keep_settings {
        command.arg(KEEP_SETTINGS);
    }
    command.spawn().map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn machine(root: &Path) -> Machine {
        Machine {
            exe: root.join("Tools").join("iris.exe"),
            appdata: Some(root.join("Roaming")),
            local_appdata: Some(root.join("Local")),
            manager: None,
            setup: false,
            portable: None,
            temp: root.join("Temp"),
            service: false,
            sandbox: false,
            others: Vec::new(),
            ours: Ours {
                folder_handler: true,
                start_menu: true,
                startup: true,
            },
        }
    }

    #[test]
    fn parses_the_command_line() {
        let args = |a: &[&str]| a.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(Options::parse(&[]), Options::default());
        let all = Options::parse(&args(&[
            "--keep-settings",
            "--quiet",
            "--dry-run",
            "--force-in-use",
            "--keep-open-edits",
            "--wait-pid",
            "42",
        ]));
        assert!(all.keep_settings && all.quiet && all.dry_run);
        assert!(all.force && all.keep_open_edits);
        assert_eq!(all.wait_pid, Some(42));
        assert_eq!(Options::parse(&args(&["--wait-pid", "x"])).wait_pid, None);
    }

    #[test]
    fn plans_every_step_in_order() {
        let root = Path::new(r"C:\Users\me\AppData");
        let mut m = machine(root);
        m.service = true;
        let steps = plan(&m, false);
        assert_eq!(
            steps,
            vec![
                Step::QuitArke,
                Step::RestoreFolderHandler { settings: None },
                Step::RemoveService,
                Step::DeleteShortcut(
                    Shortcut::StartMenu,
                    PathBuf::from(
                        r"C:\Users\me\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Iris.lnk"
                    )
                ),
                Step::DeleteShortcut(
                    Shortcut::Startup,
                    PathBuf::from(
                        r"C:\Users\me\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Startup\Iris.lnk"
                    )
                ),
                Step::ForgetPasswords,
                Step::ClearJumpList,
                Step::Scratch(root.join("Temp").join("Iris")),
                Step::PluginProfiles(root.join("Local/Iris/plugin-sessions")),
                Step::DeleteData(PathBuf::from(r"C:\Users\me\AppData\Local\Iris")),
                Step::DeleteSettings(PathBuf::from(r"C:\Users\me\AppData\Roaming\Iris")),
                Step::DeleteExe(PathBuf::from(r"C:\Users\me\AppData\Tools\iris.exe")),
            ]
        );
    }

    /// With another copy installed (say a per-user one next to an all-users test install), only
    /// this copy goes: the service, passwords, jump list and data folders stay for the other.
    #[test]
    fn another_copy_keeps_what_is_shared() {
        let root = Path::new(r"C:\Users\me\AppData");
        let other = PathBuf::from(r"C:\Users\me\AppData\Local\Programs\Iris\iris.exe");
        let mut m = machine(root);
        m.service = true;
        m.others = vec![other.clone()];
        // Settings would go without the other copy; with it they stay either way.
        for keep in [false, true] {
            assert_eq!(
                plan(&m, keep),
                vec![
                    Step::QuitArke,
                    Step::KeepShared(other.clone()),
                    Step::RestoreFolderHandler {
                        settings: Some(PathBuf::from(
                            r"C:\Users\me\AppData\Roaming\Iris\settings.json"
                        )),
                    },
                    Step::DeleteShortcut(
                        Shortcut::StartMenu,
                        PathBuf::from(
                            r"C:\Users\me\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Iris.lnk"
                        )
                    ),
                    Step::DeleteShortcut(
                        Shortcut::Startup,
                        PathBuf::from(
                            r"C:\Users\me\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Startup\Iris.lnk"
                        )
                    ),
                    Step::DeleteExe(PathBuf::from(r"C:\Users\me\AppData\Tools\iris.exe")),
                ]
            );
        }
        // The folder handler and shortcuts that start the other copy are left alone too; an
        // installed copy leaves its files to the installer.
        m.ours = Ours {
            folder_handler: false,
            start_menu: false,
            startup: false,
        };
        m.setup = true;
        assert_eq!(
            plan(&m, false),
            vec![Step::QuitArke, Step::KeepShared(other), Step::LeaveToSetup]
        );
    }

    #[test]
    fn other_copies_are_existing_files_listed_once() {
        let tmp_dir = tempfile::tempdir().unwrap();
        let dir = tmp_dir.path().to_path_buf();
        let (me, other, missing) = (
            dir.join("a").join("iris.exe"),
            dir.join("b").join("iris.exe"),
            dir.join("c").join("iris.exe"),
        );
        for exe in [&me, &other] {
            std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
            std::fs::write(exe, b"").unwrap();
        }
        let upper = PathBuf::from(other.to_string_lossy().to_uppercase());
        let found = distinct_others(&me, [me.clone(), other.clone(), upper, missing]);
        assert_eq!(found, [other]);
    }

    #[test]
    fn matches_its_own_exe_only() {
        let exe = Path::new(r"C:\Users\me\AppData\Local\Programs\Iris\iris.exe");
        assert!(crate::instance::same_file(
            Path::new(r"c:\users\ME\appdata\local\programs\iris\iris.exe"),
            exe
        ));
        assert!(!crate::instance::same_file(
            Path::new(r"D:\Iris\iris.exe"),
            exe
        ));
        assert!(!crate::instance::same_file(
            Path::new(r"C:\Users\me\AppData\Local\Programs\Iris\iris.exe.old"),
            exe
        ));
    }

    #[test]
    fn leaves_an_installed_copy_to_its_uninstaller() {
        let root = Path::new(r"C:\Users\me\AppData");
        let mut m = machine(root);
        m.exe = PathBuf::from(r"C:\Users\me\AppData\Local\Programs\Iris\iris.exe");
        m.setup = true;
        let steps = plan(&m, false);
        assert_eq!(steps.last(), Some(&Step::LeaveToSetup));
        assert!(
            !steps
                .iter()
                .any(|s| matches!(s, Step::DeleteShortcut(Shortcut::StartMenu, _))),
            "the installer's shortcut goes with its uninstaller"
        );
        assert!(steps.contains(&Step::DeleteSettings(root.join("Roaming").join("Iris"))));
        assert!(
            steps
                .iter()
                .any(|s| matches!(s, Step::DeleteShortcut(Shortcut::Startup, _)))
        );
    }

    #[test]
    fn keeps_settings_and_package_managed_exes() {
        let root = Path::new(r"C:\Users\me\AppData");
        let mut m = machine(root);
        m.exe = PathBuf::from(r"C:\Users\me\scoop\apps\iris\current\iris.exe");
        m.manager = crate::update::package_manager_for(&m.exe, &[]);
        let steps = plan(&m, true);
        assert!(
            !steps.contains(&Step::RemoveService),
            "no service installed"
        );
        assert!(steps.contains(&Step::RestoreFolderHandler {
            settings: Some(PathBuf::from(
                r"C:\Users\me\AppData\Roaming\Iris\settings.json"
            ))
        }));
        assert!(steps.contains(&Step::KeepSettings(PathBuf::from(
            r"C:\Users\me\AppData\Roaming\Iris"
        ))));
        assert!(
            !steps.iter().any(|s| matches!(s, Step::DeleteSettings(_))),
            "{steps:?}"
        );
        // Passwords go even when settings stay.
        assert!(steps.contains(&Step::ForgetPasswords));
        assert_eq!(steps.last(), Some(&Step::KeepExe(PackageManager::Scoop)));
        // winget's portable folder too; a plain folder is Iris's to delete.
        let winget = PathBuf::from(
            r"C:\Users\me\AppData\Local\Microsoft\WinGet\Packages\IrisExplorer.Iris_x\iris.exe",
        );
        m.manager = crate::update::package_manager_for(&winget, &[]);
        assert_eq!(
            plan(&m, false).last(),
            Some(&Step::KeepExe(PackageManager::Winget))
        );
        m.exe = PathBuf::from(r"D:\Apps\Iris\iris.exe");
        m.manager = crate::update::package_manager_for(&m.exe, &[]);
        assert_eq!(
            plan(&m, false).last(),
            Some(&Step::DeleteExe(m.exe.clone()))
        );
    }

    #[test]
    fn sandbox_and_missing_folders_leave_steps_out() {
        let mut m = machine(Path::new(r"C:\Temp\arke-test"));
        m.sandbox = true;
        m.appdata = None;
        let steps = plan(&m, false);
        assert!(!steps.contains(&Step::ForgetPasswords));
        assert!(!steps.contains(&Step::ClearJumpList));
        assert!(
            !steps
                .iter()
                .any(|s| matches!(s, Step::DeleteShortcut(..) | Step::DeleteSettings(_)))
        );
        assert!(steps.contains(&Step::DeleteData(PathBuf::from(
            r"C:\Temp\arke-test\Local\Iris"
        ))));
    }

    #[test]
    fn refuses_folders_that_are_not_arkes_own() {
        assert!(check_folder(Path::new(r"C:\Users\me\AppData\Roaming\Iris")).is_ok());
        assert!(check_folder(Path::new(r"C:\Users\me\AppData\Local\iris")).is_ok());
        for bad in [
            r"C:\Iris",
            r"C:\",
            r"C:\Users\me\AppData\Roaming",
            r"C:\Users\Iris",
            r"Iris",
            r"AppData\Iris",
            r"C:\Users\me\AppData\Roaming\Iris\..",
            r"C:\Users\me\AppData\Roaming\Irisy",
        ] {
            assert!(check_folder(Path::new(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn deletes_only_the_arke_folder_in_a_temp_profile() {
        let tmp_dir = tempfile::tempdir().unwrap();
        let root = tmp_dir.path().to_path_buf();
        let roaming = root.join("Roaming");
        let arke = roaming.join("Iris");
        std::fs::create_dir_all(arke.join("sub")).unwrap();
        std::fs::write(arke.join("settings.json"), b"{}").unwrap();
        std::fs::write(arke.join("sub").join("x.json"), b"{}").unwrap();
        let neighbour = roaming.join("Other");
        std::fs::create_dir_all(&neighbour).unwrap();
        std::fs::write(neighbour.join("keep.txt"), b"mine").unwrap();

        assert_eq!(delete_folder(&arke), Outcome::Done(None));
        assert!(!arke.exists());
        assert!(neighbour.join("keep.txt").exists(), "neighbours stay");
        assert!(roaming.exists(), "the parent stays");
        assert!(matches!(delete_folder(&arke), Outcome::Skipped(_)));
        assert!(matches!(delete_folder(&neighbour), Outcome::Failed(_)));
        assert!(neighbour.exists());
    }

    #[test]
    fn exe_deletion_quotes_the_path_and_retries() {
        let exe = Path::new(r"C:\Program Files (x86)\My Tools & Co\iris.exe");
        assert!(check_exe(exe).is_ok());
        let command = delete_exe_command(exe);
        assert!(command.contains(r#"del /f /q "C:\Program Files (x86)\My Tools & Co\iris.exe""#));
        assert!(command.contains(r#""C:\Program Files (x86)\My Tools & Co\iris.exe.old""#));
        assert!(command.contains("for /l %i in (1,1,60)"));
        assert!(check_exe(Path::new(r"C:\x\100%\iris.exe")).is_err());
        assert!(check_exe(Path::new(r"C:\x\arke.dll")).is_err());
        assert!(check_exe(Path::new(r"iris.exe")).is_err());
    }

    #[test]
    fn summary_lists_each_step() {
        let results = vec![
            (Step::ClearJumpList, Outcome::Done(None)),
            (
                Step::ForgetPasswords,
                Outcome::Skipped("nothing to remove".into()),
            ),
            (Step::RemoveService, Outcome::Failed("declined".into())),
        ];
        let (text, ok) = summary(&results);
        assert!(!ok);
        assert!(text.contains(&format!("✓ {}", label(&Step::ClearJumpList))));
        assert!(text.contains(&format!(
            "– {} (nothing to remove)",
            label(&Step::ForgetPasswords)
        )));
        assert!(text.contains(&format!("✗ {}: declined", label(&Step::RemoveService))));
        assert!(summary(&results[..2]).1);
    }

    #[test]
    fn a_failed_step_preserves_the_executable_and_recovery_data_for_retry() {
        let steps = plan(&machine(Path::new(r"C:/Users/me/AppData")), false);
        let reached = execute(steps, |step| {
            if matches!(step, Step::RestoreFolderHandler { .. }) {
                Outcome::Failed("restore".into())
            } else {
                Outcome::Done(None)
            }
        });
        assert_eq!(reached.len(), 2);
        assert!(matches!(
            reached.last(),
            Some((Step::RestoreFolderHandler { .. }, Outcome::Failed(_)))
        ));
    }

    #[test]
    fn installed_cleanup_removes_video_runtime_with_settings_retained() {
        let root = tempfile::tempdir().unwrap();
        let m = machine(root.path());
        let local_profile = m
            .local_appdata
            .as_ref()
            .unwrap()
            .join(crate::paths::APP_DIR);
        let settings = m.appdata.as_ref().unwrap().join(crate::paths::APP_DIR);
        let video = put_video_runtime(&local_profile);
        std::fs::create_dir_all(&settings).unwrap();
        let config = settings.join("settings.json");
        std::fs::write(&config, b"{}").unwrap();
        let output = root.path().join("converted.mp4");
        std::fs::write(&output, b"user output").unwrap();

        let steps = plan(&m, true);
        assert!(steps.contains(&Step::DeleteData(local_profile.clone())));
        assert!(steps.contains(&Step::KeepSettings(settings)));
        assert_eq!(delete_folder(&local_profile), Outcome::Done(None));
        assert!(!video.exists());
        assert!(config.exists());
        assert!(output.exists());
    }

    fn put_video_runtime(profile: &Path) -> PathBuf {
        let cache = crate::extensions::video_tools::cache_dir(profile);
        let tools = cache.join("ffmpeg-x64");
        std::fs::create_dir_all(&tools).unwrap();
        for path in [
            tools.join("ffmpeg.exe"),
            tools.join("ffprobe.exe"),
            cache.join("operation.lock"),
        ] {
            std::fs::write(path, b"fixture").unwrap();
        }
        cache
    }

    #[test]
    fn portable_cleanup_never_targets_installed_profile_or_shared_service() {
        let root = tempfile::tempdir().unwrap();
        let mut m = machine(root.path());
        let data = m.exe.with_file_name("data");
        m.portable = Some(data.clone());
        m.service = true;
        m.others.push(root.path().join("Installed/iris.exe"));
        let steps = plan(&m, false);
        assert!(steps.contains(&Step::Portable(data.clone(), false)));
        assert!(!steps.iter().any(|s| matches!(
            s,
            Step::DeleteData(_)
                | Step::DeleteSettings(_)
                | Step::RemoveService
                | Step::RestoreFolderHandler { .. }
        )));
        let video = put_video_runtime(&data);
        std::fs::write(data.join("settings.json"), b"{}").unwrap();
        std::fs::write(data.join("my-notes.txt"), b"mine").unwrap();
        cleanup::portable(&m.exe, &data, true).unwrap();
        assert!(!video.exists());
        assert!(!data.join("extensions").exists());
        assert!(data.join("settings.json").exists());
        cleanup::portable(&m.exe, &data, false).unwrap();
        assert!(!data.join("settings.json").exists());
        assert!(data.join("my-notes.txt").exists());
    }
}
