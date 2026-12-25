//! Iris's folder-open COM class (#340): the folder verbs' `DelegateExecute` once it was checked to
//! work (`iris_core::folder_handler::ARKE_CLSID`).
//!
//! With an empty `DelegateExecute` the shell starts `"iris.exe" "%1"` from the calling program's
//! process. Programs that block their own child processes (an "Open file location" command in
//! some office suites) then fail. With Iris's class id the shell asks COM for the class instead:
//! the resident Iris has registered it ([`serve`]), so the call reaches it over RPC and no process
//! is started; with no Iris running, COM starts `iris.exe -Embedding`, which becomes the resident
//! Iris.
//!
//! `Execute` runs on an MTA thread of COM's and only queues the folders; a worker thread routes
//! them the way `lib.rs` routes a folder argument and hands them to the resident Iris through
//! its pipe, so the caller never waits for Iris's UI.
//!
//! Whether COM accepts the class is checked before the verbs rely on it ([`works`]). On some
//! per-machine installs (the exe under Program Files, a per-user `HKCU` class) DCOM was seen to
//! refuse it: the server starts and registers, but callers wait about a minute and get
//! `CO_E_SERVER_EXEC_FAILURE`. That is why the check exists; it does not happen on every such
//! install (a test machine passed the check in about 0.1 s, and started `-Embedding` cold, for an
//! exe both in a user's folder and in a Program Files folder owned by Administrators). When the
//! check fails the verbs keep running the command (`folder_handler::verbs_without_com` decides
//! what they get instead). Only the class goes in before the check; the verbs are written after
//! it, straight in the mode it found (#540).
#![expect(
    clippy::inline_always,
    clippy::ref_as_ptr,
    reason = "The code `windows::core::implement` generates trips these pedantic lints"
)]

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use windows::Win32::Foundation::{CLASS_E_NOAGGREGATION, E_FAIL, POINT};
use windows::Win32::System::Com::StructuredStorage::IPropertyBag;
use windows::Win32::System::Com::{
    CLSCTX_LOCAL_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
    CoRegisterClassObject, CoTaskMemFree, IClassFactory, IClassFactory_Impl, REGCLS_MULTIPLEUSE,
};
use windows::Win32::UI::Shell::{
    IExecuteCommand, IExecuteCommand_Impl, IInitializeCommand, IInitializeCommand_Impl,
    IObjectWithSelection, IObjectWithSelection_Impl, IShellItemArray, SIGDN_DESKTOPABSOLUTEPARSING,
};
use windows::core::{BOOL, GUID, IUnknown, Interface, PCWSTR, Ref, implement};

use iris_core::takeover::{Route, Target};

use crate::instance::{self, OpenRequest, Page, Request, SendOutcome};

/// `iris.exe --com-check`: asks COM for Iris's class and exits 0 when it got it ([`works`]).
pub(crate) const CHECK_ARG: &str = "--com-check";

/// The class id; the same as `iris_core::folder_handler::ARKE_CLSID`.
const CLSID: GUID = GUID::from_u128(0xA864_50A1_6770_479B_A6AF_6E7A_3ECA_9553);

/// How long [`works`] waits for the check: a working class answers in milliseconds; a refused one
/// makes the caller wait about a minute.
const CHECK_TIMEOUT: Duration = Duration::from_secs(5);

/// How long a forwarding server ([`forward_until_idle`]) stays after its last call.
const IDLE_EXIT: Duration = Duration::from_secs(10);

/// How long a folder waits for the resident Iris's pipe (COM started Iris a moment ago).
const PIPE_WAIT: Duration = Duration::from_secs(15);

/// When COM last created or called an object here, in ms since [`START`].
static LAST_CALL_MS: AtomicU64 = AtomicU64::new(0);
static START: std::sync::LazyLock<Instant> = std::sync::LazyLock::new(Instant::now);

fn touch() {
    let ms = u64::try_from(START.elapsed().as_millis()).unwrap_or(u64::MAX);
    LAST_CALL_MS.store(ms, Ordering::Relaxed);
}

/// The worker that routes queued folders; started with the first [`serve`].
static QUEUE: std::sync::OnceLock<flume::Sender<(Vec<String>, bool)>> = std::sync::OnceLock::new();

#[implement(IExecuteCommand, IObjectWithSelection, IInitializeCommand)]
struct FolderOpen {
    selection: Mutex<Option<IShellItemArray>>,
    /// The verb is `NEW_WINDOW_VERB`; every folder verb has this one class.
    new_window: AtomicBool,
}

impl IInitializeCommand_Impl for FolderOpen_Impl {
    /// Which verb the object is for; called before `Execute`.
    fn Initialize(&self, verb: &PCWSTR, _: Ref<IPropertyBag>) -> windows::core::Result<()> {
        if !verb.is_null() {
            // SAFETY: a NUL-terminated string that lives for the call.
            let verb = unsafe { verb.to_string() }.unwrap_or_default();
            let new_window = verb.eq_ignore_ascii_case(iris_core::folder_handler::NEW_WINDOW_VERB);
            self.new_window.store(new_window, Ordering::Relaxed);
        }
        Ok(())
    }
}

impl IExecuteCommand_Impl for FolderOpen_Impl {
    fn SetKeyState(&self, _: u32) -> windows::core::Result<()> {
        Ok(())
    }
    fn SetParameters(&self, _: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }
    fn SetPosition(&self, _: &POINT) -> windows::core::Result<()> {
        Ok(())
    }
    fn SetShowWindow(&self, _: i32) -> windows::core::Result<()> {
        Ok(())
    }
    fn SetNoShowUI(&self, _: BOOL) -> windows::core::Result<()> {
        Ok(())
    }
    fn SetDirectory(&self, _: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }
    fn Execute(&self) -> windows::core::Result<()> {
        touch();
        let Some(items) = self.selection.lock().clone() else {
            return Err(E_FAIL.into());
        };
        let names = parsing_names(&items);
        log::info!("folder COM: execute for {} items", names.len());
        if names.is_empty() {
            return Err(E_FAIL.into());
        }
        match QUEUE.get() {
            Some(queue)
                if queue
                    .send((names, self.new_window.load(Ordering::Relaxed)))
                    .is_ok() =>
            {
                Ok(())
            }
            _ => Err(E_FAIL.into()),
        }
    }
}

impl IObjectWithSelection_Impl for FolderOpen_Impl {
    fn SetSelection(&self, items: Ref<IShellItemArray>) -> windows::core::Result<()> {
        *self.selection.lock() = items.cloned();
        Ok(())
    }
    fn GetSelection(
        &self,
        riid: *const GUID,
        ppv: *mut *mut core::ffi::c_void,
    ) -> windows::core::Result<()> {
        let items = self.selection.lock().clone();
        match items {
            // SAFETY: riid and ppv come from the caller as QueryInterface takes them.
            Some(items) => unsafe { items.query(riid, ppv) }.ok(),
            None => Err(E_FAIL.into()),
        }
    }
}

/// Each item's desktop parsing name: the path of a file-system folder, `::{CLSID}` for This PC,
/// the Recycle Bin and other virtual folders; what the shell passes as `%1`.
fn parsing_names(items: &IShellItemArray) -> Vec<String> {
    let mut out = Vec::new();
    // SAFETY: a plain call on a live item array.
    let count = unsafe { items.GetCount() }.unwrap_or(0);
    for i in 0..count {
        // SAFETY: a plain call on a live item array; `i` is below its count.
        let Ok(item) = (unsafe { items.GetItemAt(i) }) else {
            continue;
        };
        // SAFETY: a plain call on a live item.
        let Ok(name) = (unsafe { item.GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING) }) else {
            continue;
        };
        // SAFETY: a NUL-terminated string the call allocated.
        if let Ok(text) = unsafe { name.to_string() } {
            out.push(text);
        }
        // SAFETY: the name was allocated with CoTaskMemAlloc for this caller and is not used
        // after this.
        unsafe { CoTaskMemFree(Some(name.0.cast_const().cast())) };
    }
    out
}

#[implement(IClassFactory)]
struct Factory;

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(
        &self,
        outer: Ref<IUnknown>,
        riid: *const GUID,
        object: *mut *mut core::ffi::c_void,
    ) -> windows::core::Result<()> {
        touch();
        if outer.is_some() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let unknown: IUnknown = FolderOpen {
            selection: Mutex::new(None),
            new_window: AtomicBool::new(false),
        }
        .into();
        // SAFETY: riid and object come from COM as QueryInterface takes them.
        unsafe { unknown.query(riid, object) }.ok()
    }
    fn LockServer(&self, _: BOOL) -> windows::core::Result<()> {
        touch();
        Ok(())
    }
}

/// Registers the class for this process's life, from a thread of COM's multithreaded apartment
/// that stays for that long. Doesn't wait: the receiver says whether it worked.
pub(crate) fn serve() -> flume::Receiver<bool> {
    let (done_tx, done) = flume::bounded::<bool>(1);
    let (queue, folders) = flume::unbounded::<(Vec<String>, bool)>();
    if QUEUE.set(queue).is_err() {
        let _ = done_tx.send(true);
        return done;
    }
    crate::platform::spawn_thread("folder-com-open", move || {
        while let Ok((names, new_window)) = folders.recv() {
            for name in names {
                open(&name, new_window);
            }
        }
    });
    crate::platform::spawn_thread("folder-com", move || {
        // SAFETY: first COM call on this thread, which stays in the MTA until the process ends.
        let joined = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if let Err(err) = joined.ok() {
            log::warn!("folder COM: cannot join the MTA: {err}");
            let _ = done_tx.send(false);
            return;
        }
        let factory: IClassFactory = Factory.into();
        // SAFETY: the factory lives as long as the registration (until the process ends).
        let registered = unsafe {
            CoRegisterClassObject(&CLSID, &factory, CLSCTX_LOCAL_SERVER, REGCLS_MULTIPLEUSE)
        };
        match registered {
            Ok(_) => {
                log::info!("folder COM: class registered");
                let _ = done_tx.send(true);
                // Keeps the apartment, and with it the registration, alive.
                loop {
                    std::thread::park();
                }
            }
            Err(err) => {
                log::warn!("folder COM: cannot register the class: {err}");
                let _ = done_tx.send(false);
            }
        }
    });
    done
}

/// COM started this Iris (`-Embedding`) though another one is resident (it had not registered the
/// class yet, or an older Iris is running): passes each call on to it, then returns once nothing
/// called for a while.
pub(crate) fn forward_until_idle() {
    if !serve().recv().unwrap_or(false) {
        return;
    }
    touch();
    loop {
        std::thread::sleep(Duration::from_millis(500));
        let last = Duration::from_millis(LAST_CALL_MS.load(Ordering::Relaxed));
        if START.elapsed().saturating_sub(last) >= IDLE_EXIT {
            log::info!("folder COM: idle, the forwarding Iris exits");
            return;
        }
    }
}

/// Routes one folder from `Execute` like a folder argument (`lib.rs`) and hands it to the
/// resident Iris.
fn open(name: &str, new_window: bool) {
    let (path, page) = match iris_core::takeover::route_argument(name) {
        Route::Explorer(target) => {
            log::info!("folder COM: Windows handles this Shell location");
            crate::platform::windows::open_in_explorer(&target);
            return;
        }
        Route::Arke(Target::Home) if !crate::settings::home_opens_arke() => {
            log::info!("folder COM: the Win+E and File Explorer icon override is off");
            crate::platform::windows::open_in_explorer(name);
            return;
        }
        Route::Arke(Target::Home) => (None, None),
        Route::Arke(Target::RecycleBin) => (None, Some(Page::RecycleBin)),
        // A drive Iris handed to File Explorer (a blank disc it burns, #470) stays there.
        Route::Arke(Target::Folder(path))
            if crate::platform::windows::takeover::handed_to_explorer(&path) =>
        {
            log::info!("folder COM: {name} is on a drive handed to Explorer, opening it there");
            crate::platform::windows::open_in_explorer(name);
            return;
        }
        Route::Arke(Target::Folder(path)) => (Some(path), None),
    };
    // "Show in folder" looks the folder's window up next: the stand-in collects what it selects.
    // Nobody selects anything after "Open in new window".
    if let Some(folder) = path.clone().filter(|p| p.is_absolute() && !new_window) {
        let _ = crate::platform::windows::openinfolder::start(folder, |folder, items| {
            let count = items.len();
            let outcome =
                instance::send(&Request::Select { folder, items }, instance::CLIENT_TIMEOUT);
            log::info!("shell window: {count} selected items forwarded: {outcome:?}");
        });
    }
    let request = Request::Open(OpenRequest {
        path,
        bench: None,
        bench_out: None,
        launched_unix_ms: crate::open_request::unix_ms_now(),
        page,
        new_window,
        from_handler: new_window,
    });
    let deadline = Instant::now() + PIPE_WAIT;
    loop {
        touch();
        match instance::send(&request, instance::CLIENT_TIMEOUT) {
            SendOutcome::NoServer if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(100));
            }
            outcome => {
                log::info!("folder COM: open handed over: {outcome:?}");
                return;
            }
        }
    }
}

/// Whether the shell would reach Iris through COM: runs `iris.exe --com-check` and waits for it
/// for a few seconds at most. Blocking; call from a background thread.
pub(crate) fn works() -> bool {
    use std::os::windows::process::CommandExt as _;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let started = Instant::now();
    let mut child = match std::process::Command::new(exe)
        .arg(CHECK_ARG)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
    {
        Ok(child) => child,
        Err(err) => {
            log::warn!("folder COM: cannot start the check: {err}");
            return false;
        }
    };
    let passed = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) if started.elapsed() < CHECK_TIMEOUT => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                log::info!("folder COM: the check timed out (COM does not accept the class here)");
                break false;
            }
            Err(err) => {
                log::warn!("folder COM: cannot wait for the check: {err}");
                break false;
            }
        }
    };
    log::info!(
        "folder COM: check {} in {} ms",
        if passed { "passed" } else { "failed" },
        started.elapsed().as_millis()
    );
    passed
}

/// `iris.exe --com-check`: what the shell does, short of calling `Execute`.
pub(crate) fn check_cli() -> std::process::ExitCode {
    // Ignored: without COM the activation below fails, and the check says so.
    // SAFETY: first COM call of this short-lived process.
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    // SAFETY: plain activation; the object is released when dropped.
    let made: windows::core::Result<IExecuteCommand> =
        unsafe { CoCreateInstance(&CLSID, None, CLSCTX_LOCAL_SERVER) };
    if made.is_ok() {
        std::process::ExitCode::SUCCESS
    } else {
        std::process::ExitCode::FAILURE
    }
}

/// `-Embedding`: how COM starts a local server.
pub(crate) const fn is_embedding_arg(arg: &str) -> bool {
    arg.eq_ignore_ascii_case("-Embedding") || arg.eq_ignore_ascii_case("/Embedding")
}

/// [`CLSID`] as the registry spells it.
#[cfg(test)]
fn clsid_text() -> String {
    format!("{{{CLSID:?}}}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_class_id_is_the_one_the_folder_verbs_name() {
        assert!(
            clsid_text().eq_ignore_ascii_case(iris_core::folder_handler::ARKE_CLSID),
            "{} vs {}",
            clsid_text(),
            iris_core::folder_handler::ARKE_CLSID
        );
    }

    /// The shell names the verb before `Execute`: only "Open in new window" asks for a window of
    /// its own (#1528).
    #[test]
    fn the_verb_says_whether_a_new_window_is_wanted() {
        use windows::core::{ComObject, w};
        let command = ComObject::new(FolderOpen {
            selection: Mutex::new(None),
            new_window: AtomicBool::new(false),
        });
        let shell: IInitializeCommand = command.to_interface();
        for (verb, want) in [
            (w!("opennewwindow"), true),
            (w!("open"), false),
            (w!("OpenNewWindow"), true),
            (w!("explore"), false),
        ] {
            // SAFETY: a NUL-terminated literal, and an object of this test's own.
            unsafe { shell.Initialize(verb, None) }.unwrap();
            assert_eq!(command.new_window.load(Ordering::Relaxed), want);
        }
    }

    #[test]
    fn com_starts_a_server_with_either_embedding_flag() {
        assert!(is_embedding_arg("-Embedding"));
        assert!(is_embedding_arg("/Embedding"));
        assert!(is_embedding_arg("-embedding"));
        assert!(!is_embedding_arg("--embedding"));
    }
}
