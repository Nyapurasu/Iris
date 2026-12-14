//! The folders pinned to Quick Access in File Explorer, read for Iris's favorites
//! (`quick_access.rs`, #45), and the files in File Explorer Home's Favorites section.

use std::path::PathBuf;

/// Reads the folders pinned to Quick Access (`System.Home.IsPinned`) from the Quick Access shell
/// folder. `None` if it cannot be read; an item whose pin state is unknown is skipped. Needs a
/// background thread.
pub fn read_pins() -> Option<Vec<PathBuf>> {
    read_home_pins(false)
}

/// The files pinned to Favorites in File Explorer Home.
pub fn read_file_pins() -> Option<Vec<PathBuf>> {
    read_home_pins(true)
}

fn read_home_pins(files: bool) -> Option<Vec<PathBuf>> {
    use windows::Win32::Foundation::PROPERTYKEY;
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::System::SystemServices::{SFGAO_FOLDER, SFGAO_STREAM};
    use windows::Win32::UI::Shell::PropertiesSystem::PSGetPropertyKeyFromName;
    use windows::Win32::UI::Shell::{
        BHID_EnumItems, IEnumShellItems, IShellItem, IShellItem2, SHCreateItemFromParsingName,
        SIGDN_FILESYSPATH,
    };
    use windows::core::{Interface, w};

    let _com = super::fileops::Com::init().ok()?;
    // Every call below runs on this thread, where COM is initialized, on interfaces freshly
    // obtained here; the strings Windows returns are copied before being freed.
    let mut pinned_key = PROPERTYKEY::default();
    // SAFETY: as above; the name is a NUL-terminated literal and the key a valid out pointer.
    let looked_up =
        unsafe { PSGetPropertyKeyFromName(w!("System.Home.IsPinned"), &raw mut pinned_key) };
    if let Err(e) = looked_up {
        log::debug!("no System.Home.IsPinned property: {e:?}");
        return None;
    }
    // SAFETY: as above; the name is a NUL-terminated literal.
    let folder = if files {
        w!("shell:::{3134ef9c-6b18-4996-ad04-ed5912e00eb5}")
    } else {
        w!("shell:::{679f85cb-0220-4080-b29b-5540cc05aab6}")
    };
    // SAFETY: `folder` is a NUL-terminated static literal.
    let home: IShellItem = unsafe { SHCreateItemFromParsingName(folder, None) }.ok()?;
    // SAFETY: as above.
    let items = unsafe { home.BindToHandler::<_, IEnumShellItems>(None, &BHID_EnumItems) }.ok()?;
    let mut found = Vec::new();
    let mut checked = 0usize;
    let mut known = 0usize;
    loop {
        let mut slot = [None];
        let mut fetched = 0u32;
        // SAFETY: as above; slot has room for the one item asked for.
        let next = unsafe { items.Next(&mut slot, Some(&raw mut fetched)) };
        if next.is_err() || fetched == 0 {
            break;
        }
        let Some(item) = slot[0].take() else {
            break;
        };
        checked += 1;
        // Archives can report both FOLDER and STREAM, and belong with the files.
        // SAFETY: as above.
        let Ok(attrs) = (unsafe { item.GetAttributes(SFGAO_FOLDER | SFGAO_STREAM) }) else {
            continue;
        };
        let directory = attrs.0 & SFGAO_FOLDER.0 != 0 && attrs.0 & SFGAO_STREAM.0 == 0;
        if files == directory {
            continue;
        }
        let Ok(details) = item.cast::<IShellItem2>() else {
            continue;
        };
        // SAFETY: as above; the key outlives the call.
        let Ok(is_pinned) = (unsafe { details.GetBool(std::ptr::from_ref(&pinned_key)) }) else {
            continue;
        };
        known += 1;
        if !is_pinned.as_bool() {
            continue;
        }
        // SAFETY: as above.
        let Ok(name) = (unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }) else {
            continue;
        };
        // SAFETY: a NUL-terminated string the call allocated.
        let path = unsafe { name.to_string() }.ok();
        // SAFETY: allocated with CoTaskMemAlloc for this caller; copied above and not used after
        // this.
        unsafe { CoTaskMemFree(Some(name.0 as *const _)) };
        if let Some(path) = path.filter(|p| !p.is_empty()) {
            found.push(PathBuf::from(path));
        }
    }
    // Items were there but none could tell whether it is pinned: the property is not
    // available here, so this is not "nothing is pinned".
    if checked > 0 && known == 0 && found.is_empty() {
        return None;
    }
    Some(found)
}
