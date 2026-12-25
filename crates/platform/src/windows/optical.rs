//! Tells a blank optical disc from one with something on it, in a few system calls and without
//! reading the disc. Opening a blank disc as a folder takes many seconds to list nothing, so the
//! app asks first (the decision itself is `disc::DiscMedia::from_facts`).
//!
//! Drive type (`GetDriveTypeW`), then on a CD/DVD drive: does it answer
//! `IOCTL_STORAGE_CHECK_VERIFY2` (a disc is in), is there a volume (`GetVolumeInformationW`), and
//! for a disc without one, what does `IOCTL_CDROM_READ_TOC` list (a blank disc has no tracks). The
//! first on a query-only handle (the plain `IOCTL_STORAGE_CHECK_VERIFY` is refused on one, so every
//! drive looked empty), the table of contents on one that may read; no admin rights; background
//! thread.

use std::path::Path;

use iris_core::wide;
use windows::Win32::Devices::Cdrom::IOCTL_CDROM_READ_TOC;
use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::Storage::FileSystem::{
    FILE_DEVICE_CD_ROM, FILE_DEVICE_DVD, FILE_DEVICE_TYPE, GetDriveTypeW, GetVolumeInformationW,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::{
    DEVICE_MEDIA_INFO, IOCTL_STORAGE_CHECK_VERIFY2, IOCTL_STORAGE_GET_MEDIA_TYPES_EX,
    MEDIA_CURRENTLY_MOUNTED,
};
use windows::core::{Owned, PCWSTR};

use crate::disc::{DiscMedia, DriveFacts};
use crate::windows::eject::{Handle, letter, open};

const DRIVE_CDROM: u32 = 5;
/// Bytes of a table of contents: a 4-byte header and up to 100 entries of 8 bytes.
const TOC_BYTES: usize = 4 + 100 * 8;

/// Virtual drives can keep their DOS letter after the disc has gone. Consult This PC only
/// when an optical drive is present. Never infer removal from a capacity query or timeout.
pub(super) fn filter_drives(drives: &mut Vec<(char, u32)>) {
    filter_with(drives, |optical| {
        let (tx, rx) = std::sync::mpsc::channel();
        let shell = tx.clone();
        let letters = optical.clone();
        crate::spawn_thread("optical-visibility", move || {
            let _ = shell.send(Visibility::Shell(this_pc(&letters)));
        });
        // The Shell can still list an empty virtual device, or block in an
        // extension. Keep the two answers independent, with one shared deadline.
        crate::spawn_thread("optical-media", move || {
            for c in optical {
                if empty_virtual(c) {
                    let _ = tx.send(Visibility::Empty(c));
                }
            }
        });
        let start = std::time::Instant::now();
        let limit = std::time::Duration::from_millis(900);
        let mut result = Snapshot::default();
        while let Ok(answer) = rx.recv_timeout(limit.saturating_sub(start.elapsed())) {
            match answer {
                Visibility::Shell(letters) => result.visible = letters,
                Visibility::Empty(c) => result.empty.push(c),
            }
        }
        result
    });
}

enum Visibility {
    Shell(Option<Vec<char>>),
    Empty(char),
}

#[derive(Default)]
struct Snapshot {
    visible: Option<Vec<char>>,
    empty: Vec<char>,
}

/// GET_MEDIA_TYPES with room for the variable-length array.
#[repr(C)]
#[derive(Default)]
struct MediaTypes {
    device: u32,
    count: u32,
    media: [DEVICE_MEDIA_INFO; 32],
}

impl MediaTypes {
    /// GetDriveTypeW reports DRIVE_CDROM for DVDs too, but this IOCTL
    /// distinguishes the two. Check every entry in a complete response.
    fn none_mounted(&self, bytes: usize) -> bool {
        let Some(media) = self.media.get(..self.count as usize) else {
            return false;
        };
        if !matches!(
            FILE_DEVICE_TYPE(self.device),
            FILE_DEVICE_CD_ROM | FILE_DEVICE_DVD
        ) || media.is_empty()
            || bytes < std::mem::offset_of!(Self, media) + size_of_val(media)
        {
            return false;
        }
        media.iter().all(|entry| {
            // SAFETY: each complete optical entry uses the removable disk member.
            let flags = unsafe { entry.DeviceSpecific.RemovableDiskInfo.MediaCharacteristics };
            flags & MEDIA_CURRENTLY_MOUNTED == 0
        })
    }
}

/// NOT_READY can mean spin-up as well as an empty drive.
fn no_mounted_media(handle: &Handle) -> bool {
    let mut types = MediaTypes::default();
    let mut bytes = 0;
    // SAFETY: synchronous call, with a writable buffer of the given size.
    let query = unsafe {
        DeviceIoControl(
            *handle.0,
            IOCTL_STORAGE_GET_MEDIA_TYPES_EX,
            None,
            0,
            Some((&raw mut types).cast()),
            size_of::<MediaTypes>() as u32,
            Some(&raw mut bytes),
            None,
        )
    };
    if let Err(error) = query {
        return error.code() == windows::Win32::Foundation::ERROR_NO_MEDIA_IN_DRIVE.to_hresult();
    }
    types.none_mounted(bytes as usize)
}

fn virtual_media_gone(code: windows::core::HRESULT, no_media: impl FnOnce() -> bool) -> bool {
    use windows::Win32::Foundation::{
        ERROR_DEVICE_NOT_CONNECTED, ERROR_NO_MEDIA_IN_DRIVE, ERROR_NOT_READY,
    };
    code == ERROR_DEVICE_NOT_CONNECTED.to_hresult()
        || code == ERROR_NO_MEDIA_IN_DRIVE.to_hresult()
        || (code == ERROR_NOT_READY.to_hresult() && no_media())
}

fn empty_virtual(c: char) -> bool {
    let Some(handle) = open(&format!(r"\\.\{c}:")) else {
        log::info!("{c}: optical device unavailable for media check");
        return false;
    };
    // Avoid spinning up physical drives and avoid guessing from model names.
    if !super::eject::virtual_optical(&handle) {
        return false;
    }
    let mut returned = 0;
    // SAFETY: synchronous query on a live handle. VERIFY2 needs no data
    // buffers and does not require mounting a filesystem to read the drive.
    let Err(err) = (unsafe {
        DeviceIoControl(
            *handle.0,
            IOCTL_STORAGE_CHECK_VERIFY2,
            None,
            0,
            None,
            0,
            Some(&raw mut returned),
            None,
        )
    }) else {
        return false;
    };
    let code = err.code();
    // Not ready can mean the drive is still spinning up. Access errors and
    // unsupported IOCTLs say nothing about the media either.
    let omit = virtual_media_gone(code, || no_mounted_media(&handle));
    log::info!("{c}: optical media check {code:?}, omit={omit}");
    omit
}

fn filter_with(drives: &mut Vec<(char, u32)>, read: impl FnOnce(Vec<char>) -> Snapshot) {
    let optical: Vec<_> = drives
        .iter()
        .filter_map(|&(c, kind)| {
            // During teardown the root can already be invalid while the DOS mapping persists.
            let cdrom = kind == DRIVE_CDROM
                || (kind <= 1
                    && super::dos_device(c).is_some_and(|device| {
                        device.to_ascii_lowercase().starts_with(r"\device\cdrom")
                    }));
            cdrom.then_some(c)
        })
        .collect();
    if optical.is_empty() {
        return;
    }
    let snapshot = read(optical.clone());
    let visible = snapshot.visible.filter(|letters| !letters.is_empty());
    drives.retain(|&(c, _)| {
        if !optical.contains(&c) {
            return true;
        }
        if visible
            .as_ref()
            .is_some_and(|letters| !letters.contains(&c))
        {
            log::info!("{c}: optical drive omitted by This PC");
            return false;
        }
        !snapshot.empty.contains(&c)
    });
}

fn this_pc(optical: &[char]) -> Option<Vec<char>> {
    use windows::Win32::System::SystemServices::SFGAO_HIDDEN;
    use windows::Win32::UI::Shell::{
        BHID_EnumItems, FOLDERID_ComputerFolder, IEnumShellItems, IShellItem, KF_FLAG_DEFAULT,
        SHGetKnownFolderItem, SIGDN_FILESYSPATH,
    };
    let _com = super::fileops::Com::init().ok()?;
    // SAFETY: COM is initialized here and the folder ID is a Windows constant.
    let pc: IShellItem =
        unsafe { SHGetKnownFolderItem(&FOLDERID_ComputerFolder, KF_FLAG_DEFAULT, None) }.ok()?;
    // SAFETY: all interfaces live on this COM thread.
    let items = unsafe { pc.BindToHandler::<_, IEnumShellItems>(None, &BHID_EnumItems) }.ok()?;
    let mut visible = Vec::new();
    loop {
        let mut slot = [None];
        let mut count = 0;
        // SAFETY: one writable slot and a valid count out parameter.
        unsafe { items.Next(&mut slot, Some(&raw mut count)) }.ok()?;
        if count == 0 {
            return Some(visible);
        }
        let item = slot[0].take()?;
        // SAFETY: the item is live on this COM thread. Ignore non-filesystem objects.
        let Some(path) = (unsafe { super::recycle::name(&item, SIGDN_FILESYSPATH) }) else {
            continue;
        };
        if let Some(c) = letter(Path::new(&path)) {
            // Other letters establish that enumeration worked. Never probe their
            // attributes here, in particular those of disconnected network drives.
            if !optical.contains(&c) {
                visible.push(c);
                continue;
            }
            // SAFETY: the item is valid until the end of this iteration.
            let hidden = unsafe { item.GetAttributes(SFGAO_HIDDEN) }
                .is_ok_and(|flags| flags.contains(SFGAO_HIDDEN));
            if !hidden {
                visible.push(c);
            }
        }
    }
}

/// Whether the drive at `root` is optical, and if so what its disc is.
pub fn media(root: &Path) -> DiscMedia {
    let Some(c) = letter(root) else {
        return DiscMedia::NotOptical;
    };
    let root_w = wide(format!("{c}:\\"));
    // SAFETY: root_w is NUL-terminated; only queries the drive type.
    if unsafe { GetDriveTypeW(PCWSTR(root_w.as_ptr())) } != DRIVE_CDROM {
        return DiscMedia::NotOptical;
    }
    let mut facts = DriveFacts {
        optical: true,
        ..DriveFacts::default()
    };
    let Some(handle) = open(&format!(r"\\.\{c}:")) else {
        // Can't ask the drive: claim nothing about the disc.
        return DiscMedia::from_facts(DriveFacts {
            media_present: true,
            volume_recognized: true,
            ..facts
        });
    };
    facts.media_present = check_verify(&handle);
    if facts.media_present {
        facts.volume_recognized = volume_recognized(&root_w);
        if !facts.volume_recognized {
            // Only a disc without a volume needs its tracks counted: a blank one has none.
            facts.tracks = open_to_read(c).map_or(0, |handle| tracks(&handle));
        }
    }
    DiscMedia::from_facts(facts)
}

/// The drive `c` opened to read, which its table of contents takes; `None` where that is refused
/// (a policy that keeps discs to the one signed in at the computer).
fn open_to_read(c: char) -> Option<Handle> {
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
    }
    .ok()?;
    // SAFETY: CreateFileW returned a new handle that only the returned Handle holds.
    Some(Handle(unsafe { Owned::new(handle) }))
}

/// A disc is in the drive and it is ready: the "2" request, which a query-only handle may make.
fn check_verify(handle: &Handle) -> bool {
    let mut returned = 0u32;
    // SAFETY: no buffers are passed; synchronous call.
    unsafe {
        DeviceIoControl(
            *handle.0,
            IOCTL_STORAGE_CHECK_VERIFY2,
            None,
            0,
            None,
            0,
            Some(&raw mut returned),
            None,
        )
    }
    .is_ok()
}

/// Tracks the table of contents lists; 0 when it can't be read (blank media answers with an
/// error).
fn tracks(handle: &Handle) -> u32 {
    let mut toc = [0u8; TOC_BYTES];
    let mut returned = 0u32;
    // SAFETY: the output buffer is valid for the call with its real size; synchronous.
    let ok = unsafe {
        DeviceIoControl(
            *handle.0,
            IOCTL_CDROM_READ_TOC,
            None,
            0,
            Some(toc.as_mut_ptr().cast()),
            TOC_BYTES as u32,
            Some(&raw mut returned),
            None,
        )
    }
    .is_ok();
    // Header: length (2 bytes), first track, last track.
    if !ok || returned < 4 || toc[2] == 0 || toc[3] < toc[2] {
        return 0;
    }
    u32::from(toc[3] - toc[2]) + 1
}

/// The system could read a volume on the disc.
fn volume_recognized(root: &[u16]) -> bool {
    // SAFETY: root is NUL-terminated; every out parameter is optional and left out.
    unsafe { GetVolumeInformationW(PCWSTR(root.as_ptr()), None, None, None, None, None) }.is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn optical_media_list_distinguishes_empty_and_mounted_dvds() {
        // Two records, 72 bytes, as returned by a virtual DVD drive.
        for device in [FILE_DEVICE_DVD, FILE_DEVICE_CD_ROM] {
            let mut types = MediaTypes {
                device: device.0,
                count: 2,
                ..Default::default()
            };
            types.media[0]
                .DeviceSpecific
                .RemovableDiskInfo
                .MediaCharacteristics = 4;
            types.media[1]
                .DeviceSpecific
                .RemovableDiskInfo
                .MediaCharacteristics = 8;
            assert!(types.none_mounted(72));
            assert!(!types.none_mounted(71));
            for i in 0..2 {
                types.media[i]
                    .DeviceSpecific
                    .RemovableDiskInfo
                    .MediaCharacteristics = MEDIA_CURRENTLY_MOUNTED | 4;
                assert!(!types.none_mounted(72));
                types.media[i]
                    .DeviceSpecific
                    .RemovableDiskInfo
                    .MediaCharacteristics = 4;
            }
        }
    }

    #[test]
    fn missing_or_unrecognized_media_records_do_not_hide_drives() {
        let mut types = MediaTypes {
            device: FILE_DEVICE_DVD.0,
            ..Default::default()
        };
        assert!(!types.none_mounted(8));
        types.count = 33;
        assert!(!types.none_mounted(size_of::<MediaTypes>()));
        types.count = 1;
        types.device = 0;
        assert!(!types.none_mounted(40));
    }

    #[test]
    fn not_ready_requires_independent_confirmation_on_a_virtual_drive() {
        use windows::Win32::Foundation::{
            ERROR_ACCESS_DENIED, ERROR_DEVICE_NOT_CONNECTED, ERROR_NO_MEDIA_IN_DRIVE,
            ERROR_NOT_READY,
        };
        let absent = ERROR_NO_MEDIA_IN_DRIVE.to_hresult();
        let busy = ERROR_NOT_READY.to_hresult();
        assert!(virtual_media_gone(absent, || unreachable!()));
        assert!(!virtual_media_gone(busy, || false));
        assert!(virtual_media_gone(busy, || true));
        assert!(!virtual_media_gone(
            ERROR_ACCESS_DENIED.to_hresult(),
            || unreachable!()
        ));
        assert!(virtual_media_gone(
            ERROR_DEVICE_NOT_CONNECTED.to_hresult(),
            || unreachable!()
        ));
    }

    #[test]
    fn this_pc_filters_only_missing_optical_letters() {
        let mut drives = vec![('C', 3), ('G', DRIVE_CDROM), ('H', DRIVE_CDROM), ('Z', 4)];
        filter_with(&mut drives, |letters| {
            assert_eq!(letters, ['G', 'H']);
            Snapshot {
                visible: Some(vec!['C', 'H']),
                empty: vec![],
            }
        });
        assert_eq!(drives, [('C', 3), ('H', DRIVE_CDROM), ('Z', 4)]);
    }

    #[test]
    fn unavailable_shell_does_not_hide_a_drive() {
        let mut drives = vec![('C', 3)];
        filter_with(&mut drives, |_| panic!("no optical drive"));
        drives.push(('G', DRIVE_CDROM));
        filter_with(&mut drives, |_| Snapshot::default());
        filter_with(&mut drives, |_| Snapshot {
            visible: Some(vec![]),
            empty: vec![],
        });
        assert_eq!(drives, [('C', 3), ('G', DRIVE_CDROM)]);
    }

    #[test]
    fn empty_virtual_drive_can_outlive_its_disc_in_this_pc() {
        let mounted = [('C', 3), ('G', DRIVE_CDROM), ('H', DRIVE_CDROM)];
        for visible in [None, Some(vec!['C', 'G', 'H'])] {
            let mut drives = mounted.to_vec();
            filter_with(&mut drives, |_| Snapshot {
                visible,
                empty: vec!['G'],
            });
            assert_eq!(drives, [('C', 3), ('H', DRIVE_CDROM)]);
        }
        // The same letter can immediately be used by the next image.
        let mut drives = mounted.to_vec();
        filter_with(&mut drives, |_| Snapshot {
            visible: Some(vec!['C', 'G', 'H']),
            empty: vec![],
        });
        assert_eq!(drives, mounted);
    }
}
