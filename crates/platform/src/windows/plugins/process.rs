//! Run a verified executable with an AppContainer token and three explicit std handles.

use std::ffi::c_void;
use std::fs::File;
use std::io;
use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle};
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::{Arc, Weak};

use parking_lot::Mutex;

use windows::Win32::Foundation::{
    HANDLE, HANDLE_FLAG_INHERIT, HANDLE_FLAGS, HLOCAL, LocalFree, SetHandleInformation,
};
use windows::Win32::Security::Authorization::{
    ACCESS_MODE, ConvertSidToStringSidW, EXPLICIT_ACCESS_W, GRANT_ACCESS, GetNamedSecurityInfoW,
    REVOKE_ACCESS, SE_FILE_OBJECT, SetEntriesInAclW, SetNamedSecurityInfoW, TRUSTEE_IS_SID,
    TRUSTEE_W,
};
use windows::Win32::Security::Isolation::{
    CreateAppContainerProfile, DeleteAppContainerProfile, GetAppContainerFolderPath,
};
use windows::Win32::Security::{
    ACL, DACL_SECURITY_INFORMATION, FreeSid, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES,
    SECURITY_CAPABILITIES,
};
use windows::Win32::Storage::FileSystem::{FILE_GENERIC_EXECUTE, FILE_GENERIC_READ};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_CPU_RATE_CONTROL_ENABLE,
    JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_PROCESS_MEMORY,
    JOBOBJECT_CPU_RATE_CONTROL_INFORMATION, JOBOBJECT_CPU_RATE_CONTROL_INFORMATION_0,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectCpuRateControlInformation,
    JobObjectExtendedLimitInformation, SetInformationJobObject,
};
use windows::Win32::System::Pipes::CreatePipe;
use windows::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;
use windows::Win32::System::Threading::{
    BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT,
    CreateProcessW, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT,
    InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
    PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
    PROCESS_INFORMATION, ResumeThread, STARTF_USESTDHANDLES, STARTUPINFOEXW, TerminateProcess,
    UpdateProcThreadAttribute, WaitForSingleObject,
};
use windows::core::{PCWSTR, PWSTR};

/// Owns the job and the sandbox profile. Drop on a worker after closing the protocol.
pub struct PluginProcess {
    process: OwnedHandle,
    job: Option<PluginJob>,
    _access: ImageAccess,
}

impl Drop for PluginProcess {
    fn drop(&mut self) {
        // Closing the last job handle terminates its child even when the protocol stalled.
        self.job.take();
        // SAFETY: the process handle is valid while self is being dropped.
        let _ = unsafe { WaitForSingleObject(handle(&self.process), 2000) };
    }
}

struct Profile {
    sid: PSID,
    name: Vec<u16>,
}

impl Profile {
    fn new(name: &str) -> io::Result<Self> {
        let name = iris_core::wide(name);
        let pcw = PCWSTR(name.as_ptr());
        // SAFETY: all strings are NUL-terminated; the profile has no extra capabilities.
        let sid = unsafe { CreateAppContainerProfile(pcw, pcw, pcw, None) }?;
        Ok(Self { sid, name })
    }
}

/// Removes a recorded Iris plugin profile during uninstallation.
pub fn remove_profile(name: &str) -> io::Result<()> {
    let name = iris_core::wide(name);
    // SAFETY: name is terminated and remains live throughout the synchronous API call.
    unsafe { DeleteAppContainerProfile(PCWSTR(name.as_ptr())) }?;
    Ok(())
}

impl Drop for Profile {
    fn drop(&mut self) {
        // SAFETY: this is the SID returned by CreateAppContainerProfile.
        let _ = unsafe { FreeSid(self.sid) };
        // SAFETY: the profile name is NUL-terminated and belongs to this launch.
        if let Err(error) = unsafe { DeleteAppContainerProfile(PCWSTR(self.name.as_ptr())) } {
            log::debug!("Cannot remove the plugin AppContainer profile: {error}");
        }
    }
}

struct Attributes {
    _buffer: Vec<usize>,
    list: LPPROC_THREAD_ATTRIBUTE_LIST,
}

impl Attributes {
    fn new() -> io::Result<Self> {
        let mut size = 0;
        // SAFETY: the documented size query uses a null list and a writable size.
        let _ = unsafe { InitializeProcThreadAttributeList(None, 2, None, &raw mut size) };
        if size == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut buffer = vec![0_usize; size.div_ceil(size_of::<usize>())];
        let list = LPPROC_THREAD_ATTRIBUTE_LIST(buffer.as_mut_ptr().cast());
        // SAFETY: list points to aligned, writable storage of the requested size.
        unsafe { InitializeProcThreadAttributeList(Some(list), 2, None, &raw mut size) }?;
        Ok(Self {
            _buffer: buffer,
            list,
        })
    }

    fn set<T>(&self, key: u32, value: &T) -> io::Result<()> {
        // SAFETY: the initialized list owns its buffer; value remains live until CreateProcessW.
        unsafe {
            UpdateProcThreadAttribute(
                self.list,
                0,
                key as usize,
                Some(std::ptr::from_ref(value).cast()),
                size_of::<T>(),
                None,
                None,
            )
        }?;
        Ok(())
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: list was initialized and still points to its original storage.
        unsafe { DeleteProcThreadAttributeList(self.list) };
    }
}

struct LocalAllocation(*mut c_void);

impl Drop for LocalAllocation {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: Windows returned this allocation for an ACL or security descriptor.
            let _ = unsafe { LocalFree(Some(HLOCAL(self.0))) };
        }
    }
}

struct ImageAccess {
    path: PathBuf,
    profile: Profile,
}

impl ImageAccess {
    fn new(path: &Path, profile: Profile) -> io::Result<Self> {
        image_access(path, profile.sid, GRANT_ACCESS)?;
        Ok(Self {
            path: path.into(),
            profile,
        })
    }
}

impl Drop for ImageAccess {
    fn drop(&mut self) {
        if let Err(error) = image_access(&self.path, self.profile.sid, REVOKE_ACCESS) {
            log::warn!("Cannot revoke access to the cached plugin image: {error}");
        }
    }
}

fn image_access(path: &Path, sid: PSID, mode: ACCESS_MODE) -> io::Result<()> {
    // A different Iris instance can grant access to the same revision concurrently.
    let _lock = super::lock_cache(&path.with_extension("acl-lock"))?;
    let path = iris_core::wide(path);
    let name = PCWSTR(path.as_ptr());
    let mut old = std::ptr::null_mut::<ACL>();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: the name is NUL-terminated and both outputs are writable.
    unsafe {
        GetNamedSecurityInfoW(
            name,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(&raw mut old),
            None,
            &raw mut descriptor,
        )
    }
    .ok()?;
    let _owner = LocalAllocation(descriptor.0);
    let entry = EXPLICIT_ACCESS_W {
        grfAccessPermissions: (FILE_GENERIC_READ | FILE_GENERIC_EXECUTE).0,
        grfAccessMode: mode,
        Trustee: TRUSTEE_W {
            TrusteeForm: TRUSTEE_IS_SID,
            ptstrName: PWSTR(sid.0.cast()),
            ..TRUSTEE_W::default()
        },
        ..EXPLICIT_ACCESS_W::default()
    };
    let mut acl = std::ptr::null_mut::<ACL>();
    // SAFETY: entry uses the live AppContainer SID and old is owned by the descriptor above.
    unsafe { SetEntriesInAclW(Some(&[entry]), Some(old), &raw mut acl) }.ok()?;
    let _acl = LocalAllocation(acl.cast());
    // SAFETY: the file name and the new ACL are valid for the call.
    unsafe {
        SetNamedSecurityInfoW(
            name,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(acl),
            None,
        )
    }
    .ok()?;
    Ok(())
}

fn handle(handle: &OwnedHandle) -> HANDLE {
    HANDLE(handle.as_raw_handle())
}

fn pipe(parent_reads: bool) -> io::Result<(File, OwnedHandle)> {
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        bInheritHandle: true.into(),
        ..SECURITY_ATTRIBUTES::default()
    };
    let (mut read, mut write) = (HANDLE::default(), HANDLE::default());
    // SAFETY: outputs are writable; attributes asks for two inheritable pipe handles.
    unsafe {
        CreatePipe(
            &raw mut read,
            &raw mut write,
            Some(&raw const attributes),
            0,
        )
    }?;
    // SAFETY: CreatePipe transferred ownership of both new handles.
    let read = unsafe { OwnedHandle::from_raw_handle(read.0) };
    // SAFETY: CreatePipe transferred ownership of both new handles.
    let write = unsafe { OwnedHandle::from_raw_handle(write.0) };
    let (parent, child) = if parent_reads {
        (read, write)
    } else {
        (write, read)
    };
    // SAFETY: the parent owns the handle and removes only its inheritance flag.
    unsafe {
        SetHandleInformation(
            handle(&parent),
            HANDLE_FLAG_INHERIT.0,
            HANDLE_FLAGS::default(),
        )
    }?;
    Ok((File::from(parent), child))
}

/// The inner job can be closed independently, while the outer one caps total CPU use.
pub struct PluginJob {
    process: OwnedHandle,
    aggregate: Arc<OwnedHandle>,
}

fn new_job() -> io::Result<OwnedHandle> {
    // SAFETY: an unnamed job starts without inheritable handles.
    let job = unsafe { CreateJobObjectW(None, None) }?;
    // SAFETY: CreateJobObjectW transferred ownership of the new handle.
    Ok(unsafe { OwnedHandle::from_raw_handle(job.0) })
}

fn set_base_limits(job: &OwnedHandle, single_process: bool) -> io::Result<()> {
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    if single_process {
        limits.BasicLimitInformation.LimitFlags |=
            JOB_OBJECT_LIMIT_ACTIVE_PROCESS | JOB_OBJECT_LIMIT_PROCESS_MEMORY;
        limits.BasicLimitInformation.ActiveProcessLimit = 1;
        limits.ProcessMemoryLimit = 128 * 1024 * 1024;
    }
    // SAFETY: job exists and the typed limits and size match the information class.
    unsafe {
        SetInformationJobObject(
            handle(job),
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    }?;
    Ok(())
}

fn set_cpu_rate(job: &OwnedHandle, rate: u32) -> io::Result<()> {
    let cpu = JOBOBJECT_CPU_RATE_CONTROL_INFORMATION {
        ControlFlags: JOB_OBJECT_CPU_RATE_CONTROL_ENABLE | JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP,
        Anonymous: JOBOBJECT_CPU_RATE_CONTROL_INFORMATION_0 { CpuRate: rate },
    };
    // SAFETY: job exists and cpu matches the information class and size.
    unsafe {
        SetInformationJobObject(
            handle(job),
            JobObjectCpuRateControlInformation,
            (&raw const cpu).cast(),
            size_of::<JOBOBJECT_CPU_RATE_CONTROL_INFORMATION>() as u32,
        )
    }?;
    Ok(())
}

impl PluginJob {
    fn new() -> io::Result<Self> {
        static AGGREGATE: Mutex<Weak<OwnedHandle>> = Mutex::new(Weak::new());
        let mut shared = AGGREGATE.lock();
        let aggregate = if let Some(job) = shared.upgrade() {
            job
        } else {
            let job = Arc::new(new_job()?);
            set_base_limits(&job, false)?;
            set_cpu_rate(&job, 4000)?;
            *shared = Arc::downgrade(&job);
            job
        };
        drop(shared);
        let process = new_job()?;
        set_base_limits(&process, true)?;
        // This is half of the aggregate job's 40% quota.
        set_cpu_rate(&process, 5000)?;
        Ok(Self { process, aggregate })
    }

    fn assign(&self, process: HANDLE) -> io::Result<()> {
        // SAFETY: the aggregate job and process handle exist.
        unsafe { AssignProcessToJobObject(handle(&self.aggregate), process) }?;
        // SAFETY: both handles exist. Windows nests the second job under the first.
        unsafe { AssignProcessToJobObject(handle(&self.process), process) }?;
        Ok(())
    }
}

/// Limits a trusted helper before the caller sends it a plugin's request.
pub fn constrain_helper(child: &Child) -> io::Result<PluginJob> {
    let job = PluginJob::new()?;
    job.assign(HANDLE(child.as_raw_handle()))?;
    Ok(job)
}

fn process_environment(profile: &Profile) -> io::Result<Vec<u16>> {
    let mut directory = [0; 260];
    // SAFETY: directory is writable and the binding supplies its length.
    let used = unsafe { GetSystemWindowsDirectoryW(Some(&mut directory)) } as usize;
    if used == 0 || used >= directory.len() {
        return Err(io::Error::last_os_error());
    }
    let mut sid = PWSTR::null();
    // SAFETY: profile owns the SID and sid is a writable pointer output.
    unsafe { ConvertSidToStringSidW(profile.sid, &raw mut sid) }?;
    let _sid = LocalAllocation(sid.0.cast());
    // SAFETY: sid is the NUL-terminated string returned by Windows above.
    let path = unsafe { GetAppContainerFolderPath(PCWSTR(sid.0)) }?;
    // SAFETY: Windows returned a live NUL-terminated wide path.
    let local = unsafe { path.as_wide() }.to_vec();
    // SAFETY: GetAppContainerFolderPath transfers a COM-task allocation to the caller.
    unsafe { CoTaskMemFree(Some(path.0.cast())) };
    let mut temp = local.clone();
    temp.extend("\\Temp".encode_utf16());
    // Keep the environment sorted and use the sandbox's directories, never the parent's.
    let mut environment = Vec::new();
    for (key, value) in [
        ("LOCALAPPDATA=", local.as_slice()),
        ("SystemRoot=", &directory[..used]),
        ("TEMP=", temp.as_slice()),
        ("TMP=", temp.as_slice()),
    ] {
        environment.extend(key.encode_utf16());
        environment.extend_from_slice(value);
        environment.push(0);
    }
    environment.push(0);
    Ok(environment)
}

/// Launch a guarded, verified image with a private working directory.
pub fn spawn_plugin(
    image: &super::ImageGuard,
    directory: &Path,
    profile_name: &str,
) -> io::Result<(PluginProcess, File, File)> {
    let path = &image.path;
    if super::super::elevation::current_process_elevation() != Some(false)
        || !path.is_absolute()
        || !directory.is_absolute()
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "plugin host must be non-elevated",
        ));
    }
    let profile = Profile::new(profile_name)
        .map_err(|error| io::Error::other(format!("create AppContainer profile: {error}")))?;
    let access = ImageAccess::new(path, profile)
        .map_err(|error| io::Error::other(format!("grant executable access: {error}")))?;
    let (parent_in, child_in) = pipe(false)?;
    let (parent_out, child_out) = pipe(true)?;
    let null: OwnedHandle = File::options().write(true).open("NUL")?.into();
    // SAFETY: the NUL handle is ours and will be inherited only through the explicit handle list.
    unsafe { SetHandleInformation(handle(&null), HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT) }?;
    let handles = [handle(&child_in), handle(&child_out), handle(&null)];
    let capabilities = SECURITY_CAPABILITIES {
        AppContainerSid: access.profile.sid,
        ..SECURITY_CAPABILITIES::default()
    };
    let attributes = Attributes::new()?;
    attributes.set(PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, &capabilities)?;
    attributes.set(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, &handles)?;
    let mut startup = STARTUPINFOEXW::default();
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    [
        startup.StartupInfo.hStdInput,
        startup.StartupInfo.hStdOutput,
        startup.StartupInfo.hStdError,
    ] = handles;
    startup.lpAttributeList = attributes.list;
    let job = PluginJob::new()
        .map_err(|error| io::Error::other(format!("create plugin resource limits: {error}")))?;
    let exe = iris_core::wide(path);
    let directory = iris_core::wide(directory);
    let env = process_environment(&access.profile)?;
    let mut child = PROCESS_INFORMATION::default();
    // SAFETY: the attributes, explicit handles, strings and empty environment all remain live.
    // The new thread cannot execute before it is assigned to the job.
    unsafe {
        CreateProcessW(
            PCWSTR(exe.as_ptr()),
            None,
            None,
            None,
            true,
            EXTENDED_STARTUPINFO_PRESENT
                | CREATE_SUSPENDED
                | CREATE_NO_WINDOW
                | CREATE_UNICODE_ENVIRONMENT
                | BELOW_NORMAL_PRIORITY_CLASS,
            Some(env.as_ptr().cast()),
            PCWSTR(directory.as_ptr()),
            &raw const startup.StartupInfo,
            &raw mut child,
        )
    }
    .map_err(|error| io::Error::other(format!("create sandboxed plugin process: {error}")))?;
    // SAFETY: CreateProcessW transferred ownership of the new process handle.
    let process = unsafe { OwnedHandle::from_raw_handle(child.hProcess.0) };
    // SAFETY: CreateProcessW transferred ownership of the new primary thread handle.
    let thread = unsafe { OwnedHandle::from_raw_handle(child.hThread.0) };
    if let Err(error) = job.assign(handle(&process)) {
        // SAFETY: the child is still suspended and ours to terminate.
        let _ = unsafe { TerminateProcess(handle(&process), 1) };
        return Err(error);
    }
    let child = PluginProcess {
        process,
        job: Some(job),
        _access: access,
    };
    // SAFETY: the suspended thread exists and the job is already attached.
    if unsafe { ResumeThread(handle(&thread)) } == u32::MAX {
        return Err(io::Error::last_os_error());
    }
    Ok((child, parent_in, parent_out))
}
