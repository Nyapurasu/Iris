//! Ejects removable drives, same as "Safely Remove Hardware" in the taskbar.
//!
//! Drive letter -> disk device (matched by `IOCTL_STORAGE_GET_DEVICE_NUMBER` against the
//! devices SetupAPI lists) -> its parent (the USB mass storage device) ->
//! `CM_Request_Device_EjectW`. If a program still has files open, Windows vetoes and names
//! it; Iris reports that and never forces the eject.
//!
//! Optical drives (`DRIVE_CDROM`) and file-backed virtual disks (mounted VHD/VHDX images,
//! including Windows Dev Drives) are different, as in File Explorer: Eject opens the tray or
//! detaches the virtual disk rather than asking Plug and Play to remove the shared SCSI/VHDMP
//! adapter (which Windows vetoes, #637). Optical drives try media eject first and fall back to the
//! shell's `eject` verb; VHD/VHDX drives run the shell's `eject` verb directly in the menu host
//! (`eject_with_shell_verb`), since the drive's context menu loads third-party extensions and
//! detaches the virtual disk even for a standard user. Only when the host isn't there does it fall
//! back to the device request on the disk devinst itself.

use crate::error::EjectError;
use std::path::Path;

use iris_core::wide;
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Get_Parent, CM_Request_Device_EjectW, CR_SUCCESS, DIGCF_DEVICEINTERFACE, DIGCF_PRESENT,
    PNP_VETO_TYPE, PNP_VetoTypeUnknown, SP_DEVICE_INTERFACE_DATA,
    SP_DEVICE_INTERFACE_DETAIL_DATA_W, SP_DEVINFO_DATA, SetupDiEnumDeviceInterfaces,
    SetupDiGetClassDevsW, SetupDiGetDeviceInterfaceDetailW,
};
use windows::Win32::Foundation::{GENERIC_READ, HANDLE, HWND};
use windows::Win32::Storage::FileSystem::{
    BusType1394, BusTypeFileBackedVirtual, BusTypeMmc, BusTypeSd, BusTypeUsb, BusTypeVirtual,
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, GetDriveTypeW,
    OPEN_EXISTING, STORAGE_BUS_TYPE,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::{
    DEVICE_SEEK_PENALTY_DESCRIPTOR, FSCTL_DISMOUNT_VOLUME, FSCTL_LOCK_VOLUME,
    GUID_DEVINTERFACE_CDROM, GUID_DEVINTERFACE_DISK, IOCTL_STORAGE_EJECT_MEDIA,
    IOCTL_STORAGE_GET_DEVICE_NUMBER, IOCTL_STORAGE_MEDIA_REMOVAL, IOCTL_STORAGE_QUERY_PROPERTY,
    PREVENT_MEDIA_REMOVAL, PropertyStandardQuery, STORAGE_DEVICE_DESCRIPTOR, STORAGE_DEVICE_NUMBER,
    STORAGE_PROPERTY_QUERY, StorageDeviceProperty, StorageDeviceSeekPenaltyProperty,
};
use windows::Win32::System::Ole::OleInitialize;
use windows::Win32::UI::Shell::{CMF_NORMAL, CMINVOKECOMMANDINFO, GCS_VERBW, IContextMenu};
use windows::Win32::UI::WindowsAndMessaging::{
    CreatePopupMenu, DestroyMenu, GetMenuItemCount, GetMenuItemID, SW_SHOWNORMAL,
};
use windows::core::{Owned, PCSTR, PCWSTR};

use crate::error::PlatformError;
use crate::windows::shell_drop::{pump_forever, ui_object_of};

const DRIVE_REMOVABLE: u32 = 2;
const DRIVE_FIXED: u32 = 3;
const DRIVE_CDROM: u32 = 5;
/// `STORAGE_DEVICE_NUMBER::DeviceType` for optical drives.
const FILE_DEVICE_CD_ROM: u32 = 2;

/// Query-only handle, closed on drop. Without read/write access it needs no admin rights and
/// doesn't block the eject.
pub(crate) struct Handle(pub(crate) Owned<HANDLE>);

pub(crate) fn open(path: &str) -> Option<Handle> {
    let name = wide(path);
    // SAFETY: name is NUL-terminated and outlives the call.
    let handle = unsafe {
        CreateFileW(
            PCWSTR(name.as_ptr()),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
    }
    .ok()?;
    // SAFETY: CreateFileW returned a new handle that only the returned Handle holds.
    Some(Handle(unsafe { Owned::new(handle) }))
}

/// `E:\` → `E`
pub(crate) fn letter(root: &Path) -> Option<char> {
    let s = root.to_str()?;
    let mut chars = s.chars();
    let c = chars.next()?.to_ascii_uppercase();
    (c.is_ascii_uppercase() && matches!(chars.as_str(), ":" | ":\\")).then_some(c)
}

fn device_number(handle: &Handle) -> Option<STORAGE_DEVICE_NUMBER> {
    let mut number = STORAGE_DEVICE_NUMBER::default();
    let mut returned = 0u32;
    // SAFETY: the output is a correctly sized STORAGE_DEVICE_NUMBER; synchronous call.
    unsafe {
        DeviceIoControl(
            *handle.0,
            IOCTL_STORAGE_GET_DEVICE_NUMBER,
            None,
            0,
            Some((&raw mut number).cast()),
            size_of::<STORAGE_DEVICE_NUMBER>() as u32,
            Some(&raw mut returned),
            None,
        )
    }
    .ok()?;
    Some(number)
}

/// Storage bus reported by `IOCTL_STORAGE_QUERY_PROPERTY` (`StorageDeviceProperty`).
fn bus_type(handle: &Handle) -> Option<STORAGE_BUS_TYPE> {
    let query = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceProperty,
        QueryType: PropertyStandardQuery,
        ..STORAGE_PROPERTY_QUERY::default()
    };
    // Vendor strings follow the descriptor, so the buffer is oversized; only the fixed
    // header is read.
    let mut buf = [0u64; 128];
    let mut returned = 0u32;
    // SAFETY: input and output buffers are valid for the call with correct sizes; synchronous.
    let ok = unsafe {
        DeviceIoControl(
            *handle.0,
            IOCTL_STORAGE_QUERY_PROPERTY,
            Some((&raw const query).cast()),
            size_of::<STORAGE_PROPERTY_QUERY>() as u32,
            Some(buf.as_mut_ptr().cast()),
            size_of_val(&buf) as u32,
            Some(&raw mut returned),
            None,
        )
    }
    .is_ok();
    if !ok || (returned as usize) < size_of::<STORAGE_DEVICE_DESCRIPTOR>() - 1 {
        return None;
    }
    // SAFETY: the buffer is 8-aligned and holds a full STORAGE_DEVICE_DESCRIPTOR (length
    // checked above).
    let desc = unsafe { &*buf.as_ptr().cast::<STORAGE_DEVICE_DESCRIPTOR>() };
    Some(desc.BusType)
}

/// External bus (USB, 1394, SD/MMC). Explorer offers Eject for fixed disks on these too.
fn is_external_bus(bus: STORAGE_BUS_TYPE) -> bool {
    [BusTypeUsb, BusType1394, BusTypeSd, BusTypeMmc].contains(&bus)
}

/// File-backed virtual disk bus (mounted VHD/VHDX images, including Windows Dev Drives).
fn is_virtual_disk_bus(bus: STORAGE_BUS_TYPE) -> bool {
    [BusTypeFileBackedVirtual, BusTypeVirtual].contains(&bus)
}

/// Whether a `DRIVE_FIXED` volume on `bus` can be ejected (external bus or mounted VHD/VHDX).
fn is_ejectable_fixed_bus(bus: STORAGE_BUS_TYPE) -> bool {
    is_external_bus(bus) || is_virtual_disk_bus(bus)
}

fn is_system_drive_letter(c: char) -> bool {
    let system = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
    letter(Path::new(&system)).is_some_and(|sys| sys == c.to_ascii_uppercase())
}

/// Whether the drive is a spinning disk (reading two places at once makes it seek back and forth).
/// Unknown counts as not. Needs no admin rights; a query of a few microseconds.
pub fn seeks(root: &Path) -> bool {
    let Some(handle) = letter(root).and_then(|c| open(&format!(r"\\.\{c}:"))) else {
        return false;
    };
    let query = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceSeekPenaltyProperty,
        QueryType: PropertyStandardQuery,
        ..STORAGE_PROPERTY_QUERY::default()
    };
    let mut desc = DEVICE_SEEK_PENALTY_DESCRIPTOR::default();
    let mut returned = 0u32;
    // SAFETY: input and output buffers are valid for the call with correct sizes; synchronous.
    let ok = unsafe {
        DeviceIoControl(
            *handle.0,
            IOCTL_STORAGE_QUERY_PROPERTY,
            Some((&raw const query).cast()),
            size_of::<STORAGE_PROPERTY_QUERY>() as u32,
            Some((&raw mut desc).cast()),
            size_of::<DEVICE_SEEK_PENALTY_DESCRIPTOR>() as u32,
            Some(&raw mut returned),
            None,
        )
    }
    .is_ok();
    ok && returned as usize >= size_of::<DEVICE_SEEK_PENALTY_DESCRIPTOR>() && desc.IncursSeekPenalty
}

/// Whether the drive can be ejected: removable, optical, a fixed disk on an external bus, or a
/// mounted VHD/VHDX virtual disk (including Windows Dev Drives). Never the system drive.
/// Cheap enough to call while opening a menu.
pub fn is_ejectable(root: &Path) -> bool {
    let Some(c) = letter(root) else {
        return false;
    };
    if is_system_drive_letter(c) {
        return false;
    }
    let path = wide(format!("{c}:\\"));
    // SAFETY: path is NUL-terminated; only queries the drive type.
    match unsafe { GetDriveTypeW(PCWSTR(path.as_ptr())) } {
        DRIVE_REMOVABLE | DRIVE_CDROM => true,
        DRIVE_FIXED => open(&format!(r"\\.\{c}:"))
            .and_then(|h| bus_type(&h))
            .is_some_and(is_ejectable_fixed_bus),
        _ => false,
    }
}

/// The mount identity is independent of the letter. Never use a device number as a cache key.
pub fn index_volume(root: &Path) -> Option<(String, bool, bool)> {
    use windows::Win32::Storage::FileSystem::{
        GetVolumeInformationW, GetVolumeNameForVolumeMountPointW,
    };
    use windows::Win32::System::Diagnostics::Debug::{
        SEM_FAILCRITICALERRORS, SetThreadErrorMode, THREAD_ERROR_MODE,
    };
    let c = letter(root)?;
    let path = wide(format!("{c}:\\"));
    // SAFETY: valid terminated drive root.
    let kind = unsafe { GetDriveTypeW(PCWSTR(path.as_ptr())) };
    if !matches!(kind, DRIVE_FIXED | DRIVE_REMOVABLE) {
        return None;
    }
    let mut name = [0u16; 64];
    let mut fs = [0u16; 32];
    let mut serial = 0;
    let mut previous = THREAD_ERROR_MODE::default();
    // SAFETY: all buffers live through the synchronous calls. Suppress missing-media prompts.
    let changed =
        unsafe { SetThreadErrorMode(SEM_FAILCRITICALERRORS, Some(&raw mut previous)) }.is_ok();
    // SAFETY: path is terminated and name is a writable UTF-16 buffer.
    let result = unsafe { GetVolumeNameForVolumeMountPointW(PCWSTR(path.as_ptr()), &mut name) }
        .and_then(|()| {
            // SAFETY: serial and file system buffers are valid for the call.
            unsafe {
                GetVolumeInformationW(
                    PCWSTR(path.as_ptr()),
                    None,
                    Some(&raw mut serial),
                    None,
                    None,
                    Some(&mut fs),
                )
            }
        });
    if changed {
        // SAFETY: restore the thread mode returned by the successful call above.
        let _ = unsafe { SetThreadErrorMode(previous, None) };
    }
    result.ok()?;
    let guid = String::from_utf16(&name[..name.iter().position(|&n| n == 0)?]).ok()?;
    let guid = guid.strip_prefix(r"\\?\Volume{")?.strip_suffix("}\\")?;
    if guid.len() != 36 || !guid.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
        return None;
    }
    let fs = String::from_utf16(&fs[..fs.iter().position(|&n| n == 0)?]).ok()?;
    if fs.is_empty() || !fs.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    Some((
        format!("{guid}-{serial:08x}-{fs}").to_ascii_lowercase(),
        is_ejectable(root),
        kind == DRIVE_REMOVABLE,
    ))
}

/// Cumulative busy-time inputs. Never keep a drive handle open between samples.
pub fn index_disk_times(disk: &str, root: &Path) -> Option<(i64, i64)> {
    use windows::Win32::System::Ioctl::{DISK_PERFORMANCE, IOCTL_DISK_PERFORMANCE};
    let physical = disk
        .strip_prefix("disk")
        .and_then(|n| n.parse::<u32>().ok());
    let handle = physical
        .and_then(|n| open(&format!(r"\\.\PhysicalDrive{n}")))
        .or_else(|| open(&format!(r"\\.\{}:", letter(root)?)))?;
    let mut times = DISK_PERFORMANCE::default();
    let mut n = 0;
    // SAFETY: writable aligned structure, synchronous query with its exact size.
    unsafe {
        DeviceIoControl(
            *handle.0,
            IOCTL_DISK_PERFORMANCE,
            None,
            0,
            Some((&raw mut times).cast()),
            size_of::<DISK_PERFORMANCE>() as u32,
            Some(&raw mut n),
            None,
        )
    }
    .ok()?;
    (n as usize >= size_of::<DISK_PERFORMANCE>()).then_some((times.QueryTime, times.IdleTime))
}

/// Which physical device holds the drive letter (`disk2`, `cdrom0`), so jobs on two partitions of
/// one disk count as the same drive. `None` when Windows doesn't say (spanned or virtual volumes).
/// Query-only, no admin rights; background thread.
pub fn physical_device(letter: char) -> Option<String> {
    let number =
        open(&format!(r"\\.\{}:", letter.to_ascii_uppercase())).and_then(|h| device_number(&h))?;
    let kind = if number.DeviceType == FILE_DEVICE_CD_ROM {
        "cdrom"
    } else {
        "disk"
    };
    Some(format!("{kind}{}", number.DeviceNumber))
}

/// Finds the disk device with the same device number and returns its devinst.
fn disk_devinst(number: &STORAGE_DEVICE_NUMBER) -> Option<u32> {
    let class = if number.DeviceType == FILE_DEVICE_CD_ROM {
        GUID_DEVINTERFACE_CDROM
    } else {
        GUID_DEVINTERFACE_DISK
    };
    // SAFETY: class outlives the call.
    let set = unsafe {
        SetupDiGetClassDevsW(
            Some(&raw const class),
            PCWSTR::null(),
            None,
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        )
    }
    .ok()?;
    // SAFETY: a new device information set that only this function holds; destroyed on drop.
    let set = unsafe { Owned::new(set) };
    let mut found = None;
    for index in 0.. {
        let mut iface = SP_DEVICE_INTERFACE_DATA {
            cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
            ..SP_DEVICE_INTERFACE_DATA::default()
        };
        // SAFETY: set is valid; iface.cbSize is set.
        if unsafe {
            SetupDiEnumDeviceInterfaces(*set, None, &raw const class, index, &raw mut iface)
        }
        .is_err()
        {
            break;
        }
        // Detail data: a 4-byte cbSize (always the struct size) followed by the UTF-16
        // device path.
        let mut buf = [0u64; 256];
        let detail = buf.as_mut_ptr().cast::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
        // SAFETY: buf is large enough and aligned; the API requires cbSize to be the struct size.
        unsafe { (*detail).cbSize = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32 };
        let mut info = SP_DEVINFO_DATA {
            cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
            ..SP_DEVINFO_DATA::default()
        };
        // SAFETY: all pointers are valid for the call; the buffer size is accurate.
        let ok = unsafe {
            SetupDiGetDeviceInterfaceDetailW(
                *set,
                &raw const iface,
                Some(detail),
                size_of_val(&buf) as u32,
                None,
                Some(&raw mut info),
            )
        }
        .is_ok();
        if !ok {
            continue;
        }
        // SAFETY: detail points into buf; only the field's address is taken.
        let start = unsafe { &raw const (*detail).DevicePath }.cast::<u16>();
        let max = (size_of_val(&buf) - 4) / 2;
        // SAFETY: on success DevicePath is a NUL-terminated string entirely inside buf, and the
        // `max` units from `start` are the rest of buf.
        let units = unsafe { std::slice::from_raw_parts(start, max) };
        let end = units.iter().position(|&u| u == 0).unwrap_or(max);
        let path = String::from_utf16_lossy(&units[..end]);
        let same = open(&path)
            .and_then(|h| device_number(&h))
            .is_some_and(|n| n.DeviceNumber == number.DeviceNumber);
        if same {
            found = Some(info.DevInst);
            break;
        }
    }
    found
}

/// How a drive of this `GetDriveType` kind (and virtual-disk bus) is ejected.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum EjectPlan {
    /// Optical: eject the media, as Explorer does; the device stays.
    Media,
    /// Mounted VHD/VHDX (including Dev Drives): detach via the shell's `eject` verb.
    VirtualDisk,
    /// Everything else: ask Plug and Play to remove the device.
    Device,
}

const fn eject_plan(drive_type: u32, virtual_disk: bool) -> EjectPlan {
    if drive_type == DRIVE_CDROM {
        EjectPlan::Media
    } else if drive_type == DRIVE_FIXED && virtual_disk {
        EjectPlan::VirtualDisk
    } else {
        EjectPlan::Device
    }
}

/// The steps of ejecting media from a volume, in the order Windows documents ("Ejecting
/// Removable Media"). Each returns whether it worked.
trait MediaVolume {
    fn lock(&mut self) -> bool;
    fn dismount(&mut self) -> bool;
    fn allow_removal(&mut self) -> bool;
    fn eject(&mut self) -> bool;
}

/// Runs the steps and stops at the first that fails. A failed lock means a program has files
/// open on the drive.
fn eject_media_steps(volume: &mut impl MediaVolume) -> bool {
    volume.lock() && volume.dismount() && volume.allow_removal() && volume.eject()
}

/// An open optical volume; the lock ends when the handle closes.
struct OpenVolume(Handle);

impl OpenVolume {
    fn control<T>(&self, code: u32, input: Option<&T>) -> bool {
        let mut returned = 0u32;
        // SAFETY: the input, if any, is valid for its size for the call; no output; synchronous.
        unsafe {
            DeviceIoControl(
                *self.0.0,
                code,
                input.map(|i| std::ptr::from_ref(i).cast()),
                if input.is_some() {
                    size_of::<T>() as u32
                } else {
                    0
                },
                None,
                0,
                Some(&raw mut returned),
                None,
            )
        }
        .is_ok()
    }
}

impl MediaVolume for OpenVolume {
    fn lock(&mut self) -> bool {
        // Files closed a moment ago may not be released yet; only the failing case waits.
        for attempt in 0..3 {
            if attempt > 0 {
                std::thread::sleep(std::time::Duration::from_millis(300));
            }
            if self.control::<()>(FSCTL_LOCK_VOLUME, None) {
                return true;
            }
        }
        false
    }
    fn dismount(&mut self) -> bool {
        self.control::<()>(FSCTL_DISMOUNT_VOLUME, None)
    }
    fn allow_removal(&mut self) -> bool {
        self.control(
            IOCTL_STORAGE_MEDIA_REMOVAL,
            Some(&PREVENT_MEDIA_REMOVAL {
                PreventMediaRemoval: false,
            }),
        )
    }
    fn eject(&mut self) -> bool {
        self.control::<()>(IOCTL_STORAGE_EJECT_MEDIA, None)
    }
}

/// Ejects the disc (or releases the image) in optical drive `c`. Read access is enough on an
/// optical volume.
fn eject_media(c: char) -> bool {
    let name = wide(format!(r"\\.\{c}:"));
    // SAFETY: name is NUL-terminated and outlives the call.
    let handle = unsafe {
        CreateFileW(
            PCWSTR(name.as_ptr()),
            GENERIC_READ.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
    };
    let Ok(handle) = handle else {
        return false;
    };
    // SAFETY: CreateFileW returned a new handle that only the volume holds.
    let mut volume = OpenVolume(Handle(unsafe { Owned::new(handle) }));
    eject_media_steps(&mut volume)
}

/// What ejecting a drive does next, after the plan and the media attempt.
#[derive(Debug, PartialEq, Eq)]
enum Step {
    /// The drive is ejected.
    Done,
    /// The shell's eject verb failed, with its reason.
    Failed(String),
    /// Ask Plug and Play to remove the device.
    Device,
}

/// Decides how a drive of `plan` is ejected. Optical: the media first, then the shell's `eject`
/// verb (`None`: no menu host to run it, so the device request); virtual disks: the shell's
/// `eject` verb directly (`None`: the device request); the rest: the device, with neither tried.
fn decide(
    plan: EjectPlan,
    media: impl FnOnce() -> bool,
    verb: impl FnOnce() -> Option<Result<(), String>>,
) -> Step {
    match plan {
        EjectPlan::Device => return Step::Device,
        EjectPlan::Media if media() => return Step::Done,
        EjectPlan::Media | EjectPlan::VirtualDisk => {}
    }
    match verb() {
        Some(Ok(())) => Step::Done,
        Some(Err(reason)) => Step::Failed(reason),
        None => Step::Device,
    }
}

/// Runs the shell's canonical `eject` verb on drive root `root`, as File Explorer's context menu
/// does: it releases a mounted image for a standard user, who can't open its volume. Loads the
/// drive's context menu extensions, so run it in the menu host, not in Iris. Runs on a thread of
/// its own that keeps pumping messages afterwards, as `drop_on_folder` does.
pub fn eject_with_shell_verb(root: std::path::PathBuf) -> Result<(), PlatformError> {
    let (done, result) = flume::bounded(1);
    std::thread::Builder::new()
        .name("shell-eject".into())
        .spawn(move || {
            // SAFETY: first OLE call on this new thread; it is never uninitialized, since the
            // thread pumps messages until the process exits.
            if let Err(err) = unsafe { OleInitialize(None) } {
                let _ = done.send(Err(err.into()));
                return;
            }
            let _ = done.send(invoke_eject(&root));
            pump_forever();
        })?;
    result
        .recv()
        .map_err(|_hung_up| PlatformError::MenuThreadNoReply)?
}

fn find_eject_command_offset(
    menu: &IContextMenu,
    hmenu: windows::Win32::UI::WindowsAndMessaging::HMENU,
    first_id: u32,
) -> Option<usize> {
    // SAFETY: hmenu is a live popup menu populated by QueryContextMenu.
    let count = unsafe { GetMenuItemCount(Some(hmenu)) };
    if count <= 0 {
        return None;
    }
    for pos in 0..count {
        // SAFETY: pos is in bounds for hmenu.
        let id = unsafe { GetMenuItemID(hmenu, pos) };
        if id == u32::MAX || id < first_id {
            continue;
        }
        let offset = (id - first_id) as usize;
        let mut verb = [0u16; 64];
        // SAFETY: verb is a writable UTF-16 buffer of `verb.len()` wide chars (GCS_VERBW takes
        // a count of characters in `cchMax`, cast to `*mut u8` per the COM signature).
        let ok = unsafe {
            menu.GetCommandString(
                offset,
                GCS_VERBW,
                None,
                windows::core::PSTR(verb.as_mut_ptr().cast()),
                verb.len() as u32,
            )
        }
        .is_ok();
        if !ok {
            continue;
        }
        let end = verb.iter().position(|&u| u == 0).unwrap_or(verb.len());
        let name = String::from_utf16_lossy(&verb[..end]);
        if name.eq_ignore_ascii_case("eject") {
            return Some(offset);
        }
    }
    None
}

fn invoke_eject(root: &Path) -> Result<(), PlatformError> {
    const FIRST_ID: u32 = 1;
    let menu: IContextMenu = ui_object_of(root, HWND::default())?;
    // SAFETY: creates an empty popup menu; destroyed below.
    let hmenu = unsafe { CreatePopupMenu() }?;
    // The drive's handlers set themselves up in QueryContextMenu; the verb is only known to
    // them after it.
    // SAFETY: hmenu is valid; command IDs range over 1..=0x7FFF.
    let queried = unsafe { menu.QueryContextMenu(hmenu, 0, FIRST_ID, 0x7FFF, CMF_NORMAL) }.ok();
    let result = queried.and_then(|()| {
        let info = CMINVOKECOMMANDINFO {
            cbSize: size_of::<CMINVOKECOMMANDINFO>() as u32,
            // The canonical verb as an ANSI string (no CMIC_MASK_UNICODE).
            lpVerb: PCSTR(c"eject".as_ptr().cast()),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        // SAFETY: info is fully initialized with its cbSize; the verb string is static.
        let by_verb = unsafe { menu.InvokeCommand(&raw const info) };
        if by_verb.is_ok() {
            return by_verb;
        }
        if let Some(offset) = find_eject_command_offset(&menu, hmenu, FIRST_ID) {
            let by_id = CMINVOKECOMMANDINFO {
                cbSize: size_of::<CMINVOKECOMMANDINFO>() as u32,
                lpVerb: PCSTR(offset as *const u8),
                nShow: SW_SHOWNORMAL.0,
                ..Default::default()
            };
            // SAFETY: by_id is fully initialized; MAKEINTRESOURCEA(offset) is a command offset
            // returned by QueryContextMenu for this menu.
            return unsafe { menu.InvokeCommand(&raw const by_id) };
        }
        by_verb
    });
    // Ignored: it fails only for a menu that is already gone.
    // SAFETY: hmenu was created above and not yet destroyed.
    let _ = unsafe { DestroyMenu(hmenu) };
    result.map_err(PlatformError::from)
}

/// Asks Windows to eject the device holding `root`. When vetoed, returns the program or
/// device Windows names. `shell_verb` runs the shell's `eject` verb on the drive (in the menu
/// host) for a mounted VHD/VHDX (including Dev Drives) or an optical drive whose media couldn't be
/// ejected directly; `None` when it can't.
/// Call from a background thread: Windows first asks every program that has it open.
pub fn eject_drive(
    root: &Path,
    shell_verb: &dyn Fn(&Path) -> Option<Result<(), String>>,
) -> Result<(), EjectError> {
    let c = letter(root).ok_or(EjectError::NotDrive)?;
    let path = wide(format!("{c}:\\"));
    // SAFETY: path is NUL-terminated; only queries the drive type.
    let drive_type = unsafe { GetDriveTypeW(PCWSTR(path.as_ptr())) };
    let virtual_disk = drive_type == DRIVE_FIXED
        && open(&format!(r"\\.\{c}:"))
            .and_then(|h| bus_type(&h))
            .is_some_and(is_virtual_disk_bus);
    let plan = eject_plan(drive_type, virtual_disk);
    match decide(
        plan,
        || eject_media(c),
        || shell_verb(Path::new(&format!("{c}:\\"))),
    ) {
        Step::Done => return Ok(()),
        Step::Failed(reason) => return Err(EjectError::Shell(reason)),
        Step::Device => {}
    }
    let number = open(&format!(r"\\.\{c}:"))
        .and_then(|h| device_number(&h))
        .ok_or(EjectError::NotFound)?;
    let disk = disk_devinst(&number).ok_or(EjectError::NotFound)?;
    // Eject the parent (USB mass storage device); optical and virtual drives eject themselves
    // (a virtual disk's parent is the shared VHDMP adapter, which Windows vetoes).
    let mut parent = 0u32;
    // SAFETY: parent is a valid out variable.
    let target = if plan == EjectPlan::Device
        && unsafe { CM_Get_Parent(&raw mut parent, disk, 0) } == CR_SUCCESS
    {
        parent
    } else {
        disk
    };
    let mut last = String::new();
    // Recently closed file handles may not be released yet; try up to three times.
    for attempt in 0..3 {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(400));
        }
        let mut veto = PNP_VETO_TYPE::default();
        let mut name = [0u16; 260];
        // SAFETY: veto and name are valid output buffers.
        let result =
            unsafe { CM_Request_Device_EjectW(target, Some(&raw mut veto), Some(&mut name), 0) };
        if result == CR_SUCCESS && veto == PNP_VetoTypeUnknown {
            return Ok(());
        }
        let end = name.iter().position(|&u| u == 0).unwrap_or(name.len());
        last = String::from_utf16_lossy(&name[..end]);
    }
    Err(if last.is_empty() {
        EjectError::Busy
    } else {
        EjectError::BusyBy { name: last }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn optical_and_virtual_disks_have_their_own_eject_plans() {
        assert_eq!(eject_plan(DRIVE_CDROM, false), EjectPlan::Media);
        assert_eq!(eject_plan(DRIVE_CDROM, true), EjectPlan::Media);
        assert_eq!(eject_plan(DRIVE_FIXED, true), EjectPlan::VirtualDisk);
        assert_eq!(eject_plan(DRIVE_FIXED, false), EjectPlan::Device);
        assert_eq!(eject_plan(DRIVE_REMOVABLE, false), EjectPlan::Device);
        assert_eq!(eject_plan(0, false), EjectPlan::Device);
    }

    #[test]
    fn external_and_vhd_buses_are_ejectable_fixed_drives() {
        use windows::Win32::Storage::FileSystem::{
            BusTypeNvme, BusTypeSata, BusTypeScsi, BusTypeSpaces, BusTypeUnknown,
        };
        assert!(is_ejectable_fixed_bus(BusTypeUsb));
        assert!(is_ejectable_fixed_bus(BusTypeFileBackedVirtual));
        assert!(is_ejectable_fixed_bus(BusTypeVirtual));
        assert!(is_virtual_disk_bus(BusTypeFileBackedVirtual));
        assert!(is_virtual_disk_bus(BusTypeVirtual));
        assert!(!is_virtual_disk_bus(BusTypeUsb));
        for internal in [
            BusTypeUnknown,
            BusTypeScsi,
            BusTypeSata,
            BusTypeNvme,
            BusTypeSpaces,
        ] {
            assert!(!is_ejectable_fixed_bus(internal), "{internal:?}");
            assert!(!is_virtual_disk_bus(internal), "{internal:?}");
        }
    }

    #[test]
    fn virtual_disks_use_the_shell_verb_directly() {
        let vhd = EjectPlan::VirtualDisk;
        assert_eq!(
            decide(
                vhd,
                || panic!("optical media ioctls must not run for a VHD"),
                || Some(Ok(()))
            ),
            Step::Done
        );
        assert_eq!(
            decide(
                vhd,
                || panic!("optical media ioctls must not run for a VHD"),
                || Some(Err("in use".into()))
            ),
            Step::Failed("in use".into())
        );
        assert_eq!(
            decide(
                vhd,
                || panic!("optical media ioctls must not run for a VHD"),
                || None
            ),
            Step::Device
        );
    }

    #[test]
    fn optical_tries_media_then_the_shell_verb_and_the_device_only_without_a_host() {
        let optical = EjectPlan::Media;
        // Media ejected: the verb isn't run.
        assert_eq!(
            decide(optical, || true, || panic!("verb must not run")),
            Step::Done
        );
        // Media refused (standard user, mounted image): the verb decides.
        assert_eq!(decide(optical, || false, || Some(Ok(()))), Step::Done);
        assert_eq!(
            decide(optical, || false, || Some(Err("busy".into()))),
            Step::Failed("busy".into())
        );
        // No menu host: today's device request.
        assert_eq!(decide(optical, || false, || None), Step::Device);
    }

    #[test]
    fn other_drives_go_straight_to_the_device() {
        assert_eq!(
            decide(
                EjectPlan::Device,
                || panic!("media must not be tried"),
                || panic!("verb must not run")
            ),
            Step::Device
        );
    }

    /// Records the steps; fails at `fail_at` (1-based) when set.
    struct Fake {
        steps: Vec<&'static str>,
        fail_at: Option<usize>,
    }

    impl Fake {
        fn step(&mut self, name: &'static str) -> bool {
            self.steps.push(name);
            self.fail_at != Some(self.steps.len())
        }
    }

    impl MediaVolume for Fake {
        fn lock(&mut self) -> bool {
            self.step("lock")
        }
        fn dismount(&mut self) -> bool {
            self.step("dismount")
        }
        fn allow_removal(&mut self) -> bool {
            self.step("allow")
        }
        fn eject(&mut self) -> bool {
            self.step("eject")
        }
    }

    #[test]
    fn media_is_ejected_in_the_documented_order() {
        let mut fake = Fake {
            steps: vec![],
            fail_at: None,
        };
        assert!(eject_media_steps(&mut fake));
        assert_eq!(fake.steps, ["lock", "dismount", "allow", "eject"]);
    }

    #[test]
    fn a_failed_lock_stops_before_anything_is_dismounted() {
        let mut fake = Fake {
            steps: vec![],
            fail_at: Some(1),
        };
        assert!(!eject_media_steps(&mut fake));
        assert_eq!(fake.steps, ["lock"]);
    }

    #[test]
    fn only_drive_roots_and_never_the_system_drive() {
        assert_eq!(letter(Path::new(r"E:\")), Some('E'));
        assert_eq!(letter(Path::new("e:")), Some('E'));
        assert_eq!(letter(Path::new(r"E:\folder")), None);
        assert_eq!(letter(Path::new(r"\\server\share")), None);
        // The system drive is internal.
        let system = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
        assert!(!is_ejectable(Path::new(&format!("{system}\\"))));
        assert!(!is_ejectable(Path::new(r"\\server\share")));
    }
}
