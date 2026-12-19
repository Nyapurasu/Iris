//! Tells a blank optical disc from one with something on it, in a few system calls and without
//! reading the disc. Opening a blank disc as a folder takes many seconds to list nothing, so the
//! app asks first (the decision itself is `disc::DiscMedia::from_facts`).
//!
//! Drive type (`GetDriveTypeW`), then on a CD/DVD drive: does it answer
//! `IOCTL_STORAGE_CHECK_VERIFY` (a disc is in), what does `IOCTL_CDROM_READ_TOC` list (a blank
//! disc has no tracks), and is there a volume (`GetVolumeInformationW`). Query-only handles, no
//! admin rights; background thread.

use std::path::Path;

use iris_core::wide;
use windows::Win32::Devices::Cdrom::IOCTL_CDROM_READ_TOC;
use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetVolumeInformationW};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::IOCTL_STORAGE_CHECK_VERIFY;
use windows::core::PCWSTR;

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
        crate::spawn_thread("optical-visibility", move || {
            let _ = tx.send(this_pc(&optical));
        });
        rx.recv_timeout(std::time::Duration::from_millis(900))
            .ok()
            .flatten()
    });
}

fn filter_with(drives: &mut Vec<(char, u32)>, read: impl FnOnce(Vec<char>) -> Option<Vec<char>>) {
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
    let Some(visible) = read(optical.clone()).filter(|letters| !letters.is_empty()) else {
        log::debug!("This PC unavailable, keeping logical drives");
        return;
    };
    drives.retain(|&(c, _)| {
        if !optical.contains(&c) || visible.contains(&c) {
            return true;
        }
        log::info!("{c}: optical drive omitted by This PC");
        false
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
        facts.tracks = tracks(&handle);
        if facts.tracks == 0 {
            // Only a disc without tracks needs the volume asked: a blank one has none.
            facts.volume_recognized = volume_recognized(&root_w);
        }
    }
    DiscMedia::from_facts(facts)
}

/// A disc is in the drive and it is ready.
fn check_verify(handle: &Handle) -> bool {
    let mut returned = 0u32;
    // SAFETY: no buffers are passed; synchronous call.
    unsafe {
        DeviceIoControl(
            *handle.0,
            IOCTL_STORAGE_CHECK_VERIFY,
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
    fn this_pc_filters_only_missing_optical_letters() {
        let mut drives = vec![('C', 3), ('G', DRIVE_CDROM), ('H', DRIVE_CDROM), ('Z', 4)];
        filter_with(&mut drives, |letters| {
            assert_eq!(letters, ['G', 'H']);
            Some(vec!['C', 'H'])
        });
        assert_eq!(drives, [('C', 3), ('H', DRIVE_CDROM), ('Z', 4)]);
    }

    #[test]
    fn unavailable_shell_does_not_hide_a_drive() {
        let mut drives = vec![('C', 3)];
        filter_with(&mut drives, |_| panic!("no optical drive"));
        drives.push(('G', DRIVE_CDROM));
        filter_with(&mut drives, |_| None);
        filter_with(&mut drives, |_| Some(vec![]));
        assert_eq!(drives, [('C', 3), ('G', DRIVE_CDROM)]);
    }
}
