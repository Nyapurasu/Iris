//! System icons (for `.exe`, `.lnk`, `.ico` only), icons from icon files and program resources
//! (folders' custom icons), and local-disk detection.
//!
//! Icons come from `IShellItemImageFactory::GetImage(SIIGBF_ICONONLY)`, which skips
//! thumbnail providers (third-party shell extensions). An STA is initialized on the
//! caller's background thread.

use std::path::{Component, Path, Prefix};

use iris_core::thumbs::Thumbnail;
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, GetDC, GetDIBits, GetObjectW,
    HBITMAP, HGDIOBJ, ReleaseDC,
};
use windows::Win32::Storage::FileSystem::GetDriveTypeW;
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SHDefExtractIconW, SIIGBF,
    SIIGBF_ICONONLY, SIIGBF_INCACHEONLY, SIIGBF_RESIZETOFIT, SIIGBF_THUMBNAILONLY,
};
use windows::Win32::UI::WindowsAndMessaging::{GetIconInfo, HICON, ICONINFO};
use windows::core::{Owned, PCWSTR};

use crate::windows::fileops::Com;
use iris_core::wide;

mod folder;
pub use folder::{folder_thumbnail, folder_thumbnail_cached};

/// `GetDriveTypeW` results (WinBase.h).
const DRIVE_REMOVABLE: u32 = 2;
const DRIVE_FIXED: u32 = 3;
const DRIVE_RAMDISK: u32 = 6;

/// The one definition of "local" for a `GetDriveTypeW` result: internal disks, USB sticks, SD
/// cards and RAM disks. Network and optical drives are not local (thumbnails, folder sizes and
/// cloud status skip them).
pub(crate) const fn is_local_drive_type(drive_type: u32) -> bool {
    matches!(drive_type, DRIVE_FIXED | DRIVE_REMOVABLE | DRIVE_RAMDISK)
}

/// `GetDriveTypeW` of the drive the path is on; `None` for UNC and relative paths.
/// It doesn't hit the network, but call from a background thread anyway.
fn drive_type_of(path: &Path) -> Option<u32> {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return None;
    };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
        return None;
    };
    let root = wide(std::ffi::OsStr::new(&format!("{}:\\", char::from(letter))));
    // SAFETY: root is a NUL-terminated "X:\" wide string.
    Some(unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) })
}

/// Whether the path is on a local disk: internal, USB, SD card or RAM disk (not UNC, network or
/// optical). See [`is_local_drive_type`].
pub fn is_local_disk(path: &Path) -> bool {
    drive_type_of(path).is_some_and(is_local_drive_type)
}

/// Whether the path is on an internal fixed disk (not removable media). For what should not
/// touch a USB stick on its own, such as the global search index.
pub fn is_fixed_disk(path: &Path) -> bool {
    drive_type_of(path) == Some(DRIVE_FIXED)
}

/// The user's registered open handler. Packaged apps can have an ID without an exe.
pub fn handler_icon(extension: &str, size: u32) -> Option<Thumbnail> {
    use windows::Win32::UI::Shell::{
        ASSOCF_NONE, ASSOCSTR_APPID, ASSOCSTR_EXECUTABLE, AssocQueryStringW,
    };
    use windows::core::{HSTRING, PWSTR};
    let _com = Com::init().ok()?;
    let ext = HSTRING::from(format!(".{extension}"));
    for field in [ASSOCSTR_APPID, ASSOCSTR_EXECUTABLE] {
        let mut count = 0;
        // SAFETY: the input string is live, the null output requests only the size in count.
        unsafe {
            let _ = AssocQueryStringW(
                ASSOCF_NONE,
                field,
                &ext,
                windows::core::w!("open"),
                None,
                &raw mut count,
            );
        }
        if !(2..=32768).contains(&count) {
            continue;
        }
        let mut buf = vec![0_u16; count as usize];
        // SAFETY: buf has count writable UTF-16 units and lives through the call.
        if unsafe {
            AssocQueryStringW(
                ASSOCF_NONE,
                field,
                &ext,
                windows::core::w!("open"),
                Some(PWSTR(buf.as_mut_ptr())),
                &raw mut count,
            )
        }
        .is_ok()
        {
            let value = String::from_utf16_lossy(
                &buf[..buf.iter().position(|u| *u == 0).unwrap_or(buf.len())],
            );
            let target = if field == ASSOCSTR_APPID {
                format!(r"shell:AppsFolder\{value}")
            } else {
                value
            };
            if let Some(icon) = file_icon(Path::new(&target), size) {
                return Some(icon);
            }
        }
    }
    None
}

/// The Shell can keep an EXE's old icon by name after the executable changes.
/// Called only on decoded icon misses. Remember hashes, never paths or bitmaps.
/// A replaced executable needs its own resource at every requested size.
fn replaced_program(path: &Path) -> bool {
    use parking_lot::Mutex;
    use std::collections::HashMap;
    use std::hash::{Hash, Hasher};
    use std::sync::LazyLock;
    #[derive(Clone, Copy)]
    struct Version {
        modified: std::time::SystemTime,
        len: u64,
        changed: bool,
    }
    static VERSIONS: LazyLock<Mutex<HashMap<u64, Version>>> = LazyLock::new(Mutex::default);
    if !path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("exe") || e.eq_ignore_ascii_case("scr"))
    {
        return false;
    }
    let Ok(meta) = path.metadata() else {
        return false;
    };
    let Ok(modified) = meta.modified() else {
        return false;
    };
    let len = meta.len();
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut hash);
    let id = hash.finish();
    let mut versions = VERSIONS.lock();
    let changed = versions
        .get(&id)
        .is_some_and(|v| v.changed || v.len != len || v.modified != modified);
    if versions.len() >= 4096 && !versions.contains_key(&id) {
        versions.clear();
    }
    versions.insert(
        id,
        Version {
            modified,
            len,
            changed,
        },
    );
    changed
}

/// System icon for a file as straight-alpha RGBA. `None` means use the theme icon.
pub fn file_icon(path: &Path, size: u32) -> Option<Thumbnail> {
    if replaced_program(path)
        && let Some(icon) = resource_icon(path, 0, size)
    {
        return Some(icon);
    }
    let _com = Com::init().ok()?;
    let w = wide(path.as_os_str());
    // SAFETY: COM is initialized on this thread; w is NUL-terminated and outlives the call.
    let factory: IShellItemImageFactory =
        unsafe { SHCreateItemFromParsingName(PCWSTR(w.as_ptr()), None) }.ok()?;
    let edge = i32::try_from(size).ok()?;
    // SAFETY: factory is a valid interface; ICONONLY doesn't load thumbnail providers.
    let bitmap = unsafe { factory.GetImage(SIZE { cx: edge, cy: edge }, SIIGBF_ICONONLY) }.ok()?;
    // SAFETY: GetImage hands us ownership of the HBITMAP; deleted on drop, after it is read.
    let bitmap = unsafe { Owned::new(bitmap) };
    shell_pixels(*bitmap)
}

/// Largest icon frame Windows keeps (the `.ico` format's largest).
const LARGEST_ICON: u32 = 256;

/// The icon at `index` in an icon file or a program's resources (`.ico`, `.icl`, `.dll`, `.exe`;
/// a negative index is a resource id, as `desktop.ini`'s `IconResource` writes it), `px` pixels
/// wide: the frame made for that size where there is one, else the nearest larger one shrunk, so
/// a 256 px `.ico` frame stays sharp at 256. The file is read as data; nothing in it runs. `None`
/// when it has no such icon.
pub fn resource_icon(path: &Path, index: i32, px: u32) -> Option<Thumbnail> {
    let w = wide(path.as_os_str());
    let side = px.clamp(16, LARGEST_ICON);
    let mut large = HICON::default();
    // SAFETY: w is NUL-terminated and outlives the call; `large` is a valid out pointer, and no
    // small icon is asked for.
    unsafe {
        SHDefExtractIconW(
            PCWSTR(w.as_ptr()),
            index,
            0,
            Some(&raw mut large),
            None,
            side,
        )
    }
    .ok()
    .ok()?;
    if large.is_invalid() {
        return None;
    }
    // SAFETY: SHDefExtractIconW made this icon for the caller; destroyed on drop.
    let icon = unsafe { Owned::new(large) };
    let mut parts = ICONINFO::default();
    // SAFETY: icon is a valid icon; parts is a valid out struct.
    unsafe { GetIconInfo(*icon, &raw mut parts) }.ok()?;
    // SAFETY: GetIconInfo made both bitmaps for this caller; deleted on drop, after they are read.
    let color = unsafe { Owned::new(parts.hbmColor) };
    // SAFETY: as above.
    let mask = unsafe { Owned::new(parts.hbmMask) };
    icon_pixels(*color, *mask)
}

/// Whether Windows associates this extension with a modern or legacy thumbnail handler.
pub fn has_thumbnail_handler(extension: &str) -> bool {
    use windows::Win32::UI::Shell::{ASSOCF_NONE, ASSOCSTR_SHELLEXTENSION, AssocQueryStringW};
    use windows::core::{HSTRING, PWSTR, w};

    let extension = HSTRING::from(format!(".{extension}"));
    [
        w!("{E357FCCD-A995-4576-B01F-234630154E96}"), // IThumbnailProvider
        w!("{BB2E617C-0920-11D1-9A0B-00C04FC2D6C1}"), // IExtractImage
    ]
    .into_iter()
    .any(|iid| {
        let mut clsid = [0_u16; 64];
        let mut len = clsid.len() as u32;
        // SAFETY: both input strings are NUL-terminated, and clsid holds len writable units.
        unsafe {
            AssocQueryStringW(
                ASSOCF_NONE,
                ASSOCSTR_SHELLEXTENSION,
                &extension,
                iid,
                Some(PWSTR(clsid.as_mut_ptr())),
                &raw mut len,
            )
        }
        .is_ok()
            && clsid[0] != 0
    })
}

/// Windows' thumbnail of a file or folder. Iris calls this in its thumbnail host so that
/// slow or faulty thumbnail handlers do not block the file view.
pub fn shell_thumbnail(path: &Path, size: u32) -> Option<Thumbnail> {
    let _com = Com::init().ok()?;
    let w = wide(path.as_os_str());
    // SAFETY: COM is initialized on this thread; w is NUL-terminated and outlives the call.
    let factory: IShellItemImageFactory =
        unsafe { SHCreateItemFromParsingName(PCWSTR(w.as_ptr()), None) }.ok()?;
    let edge = i32::try_from(size).ok()?;
    cache_first(cached_side_wanted(path, size), |flags| {
        // SAFETY: factory is a valid interface; THUMBNAILONLY returns no icon in place of a
        // picture, and INCACHEONLY never runs a thumbnail provider.
        let bitmap = unsafe { factory.GetImage(SIZE { cx: edge, cy: edge }, flags) }.ok()?;
        // SAFETY: GetImage hands us ownership of the HBITMAP; deleted on drop, after it is read.
        let bitmap = unsafe { Owned::new(bitmap) };
        shell_pixels(*bitmap)
    })
}

/// Cache-only shell thumbnail request flags (#1317): never triggers generation or cloud download.
pub(crate) const fn cache_only_thumbnail_flags() -> SIIGBF {
    SIIGBF(SIIGBF_THUMBNAILONLY.0 | SIIGBF_RESIZETOFIT.0 | SIIGBF_INCACHEONLY.0)
}

/// Windows' thumbnail of a file from the local Windows thumbnail cache ONLY (`SIIGBF_INCACHEONLY`):
/// returns `None` on a cache miss and never triggers a cloud placeholder download (#1317).
pub fn shell_thumbnail_cached(path: &Path, size: u32) -> Option<Thumbnail> {
    let _com = Com::init().ok()?;
    let w = wide(path.as_os_str());
    // SAFETY: COM is initialized on this thread; `w` is NUL-terminated and outlives the call.
    let factory: IShellItemImageFactory =
        unsafe { SHCreateItemFromParsingName(PCWSTR(w.as_ptr()), None) }.ok()?;
    let edge = i32::try_from(size).ok()?;
    // SAFETY: `INCACHEONLY` asks Windows' local cache only without hydrating cloud files.
    let bitmap =
        unsafe { factory.GetImage(SIZE { cx: edge, cy: edge }, cache_only_thumbnail_flags()) }
            .ok()?;
    // SAFETY: `GetImage` transfers ownership of the HBITMAP; deleted on drop after reading.
    let bitmap = unsafe { Owned::new(bitmap) };
    shell_pixels(*bitmap)
}

/// Asks `request` for a thumbnail already in Windows' thumbnail cache first (instant), and only
/// on a miss for one Windows has to generate (seconds for a cold 8K video). The cached picture
/// may be another size than the one asked for; callers fit it.
///
/// With a cached picture whose long side is under `min_side`, Windows is asked to make a larger one
/// (see [`cached_side_wanted`]); the cached one is taken if it can't. 0 takes whatever is cached.
fn cache_first(
    min_side: u32,
    mut request: impl FnMut(SIIGBF) -> Option<Thumbnail>,
) -> Option<Thumbnail> {
    let generate = SIIGBF_THUMBNAILONLY | SIIGBF_RESIZETOFIT;
    let cached = request(generate | SIIGBF_INCACHEONLY);
    if cached
        .as_ref()
        .is_some_and(|t| t.width.max(t.height) >= min_side)
    {
        return cached;
    }
    request(generate).or(cached)
}

/// The longest side of what a list asks for (`iris_core::thumbs::SOURCE_SIZES`): what is cached
/// at any size is taken for these. Past it a picture is for a preview, which wants the size.
const LIST_SIDE_AT_MOST: u32 = 512;

/// The smallest cached picture taken for `path` asked at `size`: three quarters of it for the
/// preview of a picture only Windows can decode, as that is all the preview has to show and the
/// 256 px one File Explorer cached for its list sat small in it (#1392). Any for everything else:
/// a list's, and a video's frame, which can take seconds to make.
fn cached_side_wanted(path: &Path, size: u32) -> u32 {
    let picture = path.extension().is_some_and(|ext| {
        matches!(
            ext.to_string_lossy().to_ascii_lowercase().as_str(),
            "heic" | "heif" | "avif" | "svg"
        )
    });
    if picture && size > LIST_SIDE_AT_MOST {
        size / 4 * 3
    } else {
        0
    }
}

/// Shell images share one conversion, whether obtained from the image factory
/// or the thumbnail cache. Transparent pixels in a full-size frame can retain
/// RGB that Windows clears when resizing. Only the alpha channel defines
/// coverage. Legacy menu bitmaps and masked HICONs have a separate path.
fn shell_pixels(bitmap: HBITMAP) -> Option<Thumbnail> {
    let (width, height, depth, bgra) = bitmap_bgra(bitmap)?;
    Some(Thumbnail {
        width,
        height,
        rgba: shell_rgba(bgra, depth),
    })
}

fn shell_rgba(bgra: Vec<u8>, depth: u16) -> Vec<u8> {
    // GetDIBits also expands RGB sources to four bytes. Their spare byte is not alpha.
    convert_bgra(bgra, None, depth == 32)
}

/// Reads an HBITMAP as straight-alpha RGBA.
pub(crate) fn bitmap_pixels(bitmap: HBITMAP) -> Option<Thumbnail> {
    let (width, height, _, bgra) = bitmap_bgra(bitmap)?;
    Some(Thumbnail {
        width,
        height,
        rgba: bgra_premultiplied_to_rgba(bgra, None),
    })
}

/// Reads an icon's colour bitmap with its AND mask (`ICONINFO::hbmMask`, set bits are
/// transparent) as straight-alpha RGBA. Icons without an alpha channel (older ones, or a 32-bit
/// bitmap whose alpha was never filled in) are cut out by the mask instead of coming out blank.
pub(crate) fn icon_pixels(color: HBITMAP, mask: HBITMAP) -> Option<Thumbnail> {
    let (width, height, _, bgra) = bitmap_bgra(color)?;
    let mask = bitmap_bgra(mask).filter(|(w, h, _, _)| (*w, *h) == (width, height));
    Some(Thumbnail {
        width,
        height,
        rgba: bgra_premultiplied_to_rgba(bgra, mask.as_ref().map(|(_, _, _, m)| m.as_slice())),
    })
}

/// A bitmap's size, source bit depth and 32-bit BGRA pixels, top-down.
fn bitmap_bgra(bitmap: HBITMAP) -> Option<(u32, u32, u16, Vec<u8>)> {
    let mut bm = BITMAP::default();
    // SAFETY: bm is a correctly sized output buffer.
    let got = unsafe {
        GetObjectW(
            HGDIOBJ(bitmap.0),
            i32::try_from(size_of::<BITMAP>()).unwrap_or_default(),
            Some((&raw mut bm).cast()),
        )
    };
    if got == 0 {
        return None;
    }
    let (width, height, byte_len) = bitmap_buffer_len(bm.bmWidth, bm.bmHeight)?;
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: i32::try_from(width).ok()?,
            // Negative: top-down row order.
            biHeight: -i32::try_from(height).ok()?,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut buf = vec![0u8; byte_len];
    // SAFETY: the screen's device context, released below. Not an `Owned`: a DC from GetDC is
    // released with ReleaseDC, not deleted.
    let hdc = unsafe { GetDC(None) };
    // SAFETY: buf holds exactly width*height 32-bit pixels, the format described by info.
    let lines = unsafe {
        GetDIBits(
            hdc,
            bitmap,
            0,
            height,
            Some(buf.as_mut_ptr().cast()),
            &raw mut info,
            DIB_RGB_COLORS,
        )
    };
    // Ignored: nothing to do if releasing fails.
    // SAFETY: hdc came from GetDC above and is released once.
    unsafe { ReleaseDC(None, hdc) };
    (lines != 0).then_some((width, height, bm.bmBitsPixel, buf))
}

const MAX_BITMAP_DIM: u32 = 16_384;
const MAX_BITMAP_BYTES: usize = 128 * 1024 * 1024;

fn bitmap_buffer_len(raw_width: i32, raw_height: i32) -> Option<(u32, u32, usize)> {
    if raw_width <= 0 || raw_height == 0 {
        return None;
    }
    let width = u32::try_from(raw_width).ok()?;
    let height = raw_height.unsigned_abs();
    if width > MAX_BITMAP_DIM || height > MAX_BITMAP_DIM || i32::try_from(height).is_err() {
        return None;
    }
    let byte_len = usize::try_from(width)
        .ok()?
        .checked_mul(usize::try_from(height).ok()?)?
        .checked_mul(4)?;
    (byte_len > 0 && byte_len <= MAX_BITMAP_BYTES).then_some((width, height, byte_len))
}

/// GDI returns premultiplied BGRA. A bitmap whose alpha channel is missing is opaque, or, with
/// an icon's `mask` (BGRA of its AND mask: white is transparent), opaque where the mask says so.
///
/// The alpha channel counts as missing when it is empty, and also when only a few pixels have
/// any while many more have colour at alpha 0: a type's icon built from an old-style resource
/// can come back with a stray pixel or two of alpha, and trusting that drew the whole icon
/// transparent except for a dot.
fn bgra_premultiplied_to_rgba(buf: Vec<u8>, mask: Option<&[u8]>) -> Vec<u8> {
    let (mut with_alpha, mut hidden) = (0usize, 0usize);
    for p in buf.as_chunks::<4>().0 {
        if p[3] != 0 {
            with_alpha += 1;
        } else if p[..3].iter().any(|&c| c != 0) {
            hidden += 1;
        }
    }
    convert_bgra(buf, mask, with_alpha > hidden)
}

fn convert_bgra(mut buf: Vec<u8>, mask: Option<&[u8]>, has_alpha: bool) -> Vec<u8> {
    let mask = mask.filter(|m| m.len() == buf.len());
    for (i, p) in buf.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        p.swap(0, 2);
        if has_alpha {
            if p[3] == 0 {
                *p = [0; 4];
            } else if p[3] != 255 {
                let a = u16::from(p[3]);
                for c in &mut p[..3] {
                    *c = (u16::from(*c) * 255 / a).min(255) as u8;
                }
            }
        } else if mask.is_some_and(|m| m[i * 4] != 0) {
            // The mask marks it transparent.
            *p = [0; 4];
        } else {
            p[3] = 255;
        }
    }
    buf
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drive_type_classification() {
        assert!(is_local_drive_type(DRIVE_FIXED));
        assert!(is_local_drive_type(DRIVE_REMOVABLE));
        assert!(is_local_drive_type(DRIVE_RAMDISK));
        // DRIVE_UNKNOWN, DRIVE_NO_ROOT_DIR, DRIVE_REMOTE, DRIVE_CDROM
        for other in [0, 1, 4, 5] {
            assert!(!is_local_drive_type(other), "{other}");
        }
    }

    #[test]
    fn local_disk_detection() {
        let system = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
        assert!(is_local_disk(Path::new(&format!(r"{system}\Windows"))));
        assert!(!is_local_disk(Path::new(r"\\server\share\a.png")));
        assert!(!is_local_disk(Path::new(r"relative\a.png")));
        assert!(is_fixed_disk(Path::new(&format!(r"{system}\Windows"))));
        assert!(!is_fixed_disk(Path::new(r"\\server\share\a.png")));
    }

    /// An icon from a system library at a list size and at the largest, by index and by resource
    /// id; one that isn't there is `None`.
    #[test]
    fn icons_come_from_a_library_at_the_size_asked() {
        let windir = std::env::var("windir").unwrap_or_else(|_| r"C:\Windows".into());
        let shell32 = Path::new(&windir).join(r"System32\shell32.dll");
        let small = resource_icon(&shell32, 3, 20).expect("a folder icon");
        assert_eq!((small.width, small.height), (20, 20));
        let large = resource_icon(&shell32, 3, 256).expect("its largest frame");
        assert_eq!((large.width, large.height), (256, 256));
        assert!(large.rgba.as_chunks::<4>().0.iter().any(|p| p[3] > 0));
        let imageres = Path::new(&windir).join(r"System32\imageres.dll");
        assert!(resource_icon(&imageres, -3, 48).is_some(), "by resource id");
        assert!(resource_icon(&shell32, 100_000, 48).is_none());
        assert!(resource_icon(Path::new(r"C:\no\such\file.ico"), 0, 48).is_none());
    }

    /// A program written over with another under the same name shows the new one's icon at once,
    /// in the same process that showed the old one (#2256).
    #[test]
    fn an_overwritten_program_shows_its_new_icon() {
        let windir = std::env::var("windir").unwrap_or_else(|_| r"C:\Windows".into());
        let system = Path::new(&windir).join("System32");
        let dir = crate::windows::long_tempdir("iris-icon-");
        let target = dir.path().join("app.exe");
        std::fs::copy(system.join("cmd.exe"), &target).unwrap();
        let before = file_icon(&target, 48).expect("the first icon");
        std::fs::copy(system.join("mmc.exe"), &target).unwrap();
        let after = file_icon(&target, 48).expect("the second icon");
        let other =
            resource_icon(&system.join("mmc.exe"), 0, 48).expect("the other program's icon");
        assert_ne!(before.rgba, after.rgba, "the icon was read again");
        assert_eq!(after.rgba, other.rgba, "and is the new program's");
    }

    #[test]
    fn system_icon_for_an_exe() {
        // Reads only the built-in notepad.exe icon.
        let windir = std::env::var("windir").unwrap_or_else(|_| r"C:\Windows".into());
        let icon =
            file_icon(&Path::new(&windir).join(r"System32\notepad.exe"), 32).expect("notepad icon");
        assert_eq!((icon.width, icon.height), (32, 32));
        assert_eq!(icon.rgba.len(), 32 * 32 * 4);
        assert!(
            icon.rgba.as_chunks::<4>().0.iter().any(|p| p[3] > 0),
            "icon is not fully transparent"
        );
    }

    fn picture() -> Thumbnail {
        Thumbnail {
            width: 1,
            height: 1,
            rgba: vec![1, 2, 3, 255],
        }
    }

    #[test]
    fn a_cached_thumbnail_is_used_without_generating() {
        let mut asked = Vec::new();
        let got = cache_first(0, |flags| {
            asked.push(flags);
            Some(picture())
        });
        assert!(got.is_some());
        assert_eq!(asked.len(), 1, "one call, from the cache only");
        assert_eq!(asked[0] & SIIGBF_INCACHEONLY, SIIGBF_INCACHEONLY);
    }

    /// A preview asking for a large picture isn't given the small one a list cached (#1392),
    /// while a list's own size takes what is cached.
    #[test]
    fn a_cached_picture_too_small_for_a_preview_is_made_again() {
        let sized = |side: u32| Thumbnail {
            width: side,
            height: side * 3 / 4,
            rgba: Vec::new(),
        };
        let cached = |flags: SIIGBF| flags.0 & SIIGBF_INCACHEONLY.0 != 0;
        let photo = Path::new(r"C:\a\IMG_1.HEIC");
        let wanted = cached_side_wanted(photo, 1600);
        let mut asked = 0;
        let got = cache_first(wanted, |flags| {
            asked += 1;
            Some(sized(if cached(flags) { 256 } else { 1600 }))
        });
        assert_eq!(got.map(|t| t.width), Some(1600));
        assert_eq!(asked, 2, "the cache, then the provider");
        let big = cache_first(wanted, |_| Some(sized(1280)));
        assert_eq!(big.map(|t| t.width), Some(1280), "a large cached one stays");
        let only = cache_first(wanted, |flags| cached(flags).then(|| sized(256)));
        assert_eq!(only.map(|t| t.width), Some(256), "better than none");

        assert_eq!(
            cached_side_wanted(photo, 512),
            0,
            "a list takes what is cached"
        );
        assert_eq!(
            cached_side_wanted(Path::new(r"C:\a\clip.mp4"), 1600),
            0,
            "a video's frame is slow to make"
        );
    }

    #[test]
    fn a_cache_miss_falls_back_to_generating() {
        let mut asked = Vec::new();
        let got = cache_first(0, |flags| {
            asked.push(flags);
            (flags.0 & SIIGBF_INCACHEONLY.0 == 0).then(picture)
        });
        assert!(got.is_some());
        assert_eq!(asked.len(), 2);
        assert_eq!(asked[0] & SIIGBF_INCACHEONLY, SIIGBF_INCACHEONLY);
        // The second request is today's, unchanged.
        assert_eq!(asked[1], SIIGBF_THUMBNAILONLY | SIIGBF_RESIZETOFIT);
    }

    #[test]
    fn no_thumbnail_anywhere_gives_none() {
        let mut calls = 0;
        assert!(
            cache_first(0, |_| {
                calls += 1;
                None
            })
            .is_none()
        );
        assert_eq!(calls, 2);
    }

    #[test]
    fn cloud_cache_only_flags_always_set_incacheonly() {
        let flags = cache_only_thumbnail_flags();
        assert_eq!(flags & SIIGBF_INCACHEONLY, SIIGBF_INCACHEONLY);
        assert_eq!(flags & SIIGBF_THUMBNAILONLY, SIIGBF_THUMBNAILONLY);
    }

    #[test]
    fn rgb_shell_bitmaps_have_no_alpha_byte() {
        assert_eq!(shell_rgba(vec![10, 20, 30, 0], 24), [30, 20, 10, 255]);
    }

    #[test]
    fn shell_alpha_survives_a_change_in_hidden_rgb_between_sizes() {
        let mut resized = [0, 0, 0, 0].repeat(64);
        let mut original = [1, 1, 1, 0].repeat(64);
        for frame in [&mut original, &mut resized] {
            frame[12..20].copy_from_slice(&[0, 80, 100, 128, 0, 120, 255, 255]);
        }
        let rgba = shell_rgba(original, 32);
        assert_eq!(rgba, shell_rgba(resized, 32));
        assert_eq!(&rgba[..4], &[0; 4]);
        assert_eq!(&rgba[12..20], &[199, 159, 0, 128, 255, 120, 0, 255]);
    }

    #[test]
    fn unpremultiplies_and_swaps_channels() {
        // Premultiplied BGRA (b=50, g=0, r=100, a=128) -> RGBA about (199, 0, 99, 128).
        let out = bgra_premultiplied_to_rgba(vec![50, 0, 100, 128, 0, 0, 0, 0], None);
        assert_eq!(&out[..4], &[199, 0, 99, 128]);
        // A bitmap with no alpha at all is opaque.
        let opaque = bgra_premultiplied_to_rgba(vec![1, 2, 3, 0], None);
        assert_eq!(opaque, [3, 2, 1, 255]);
    }

    /// An old-style icon: colour at alpha 0 everywhere, cut out by its AND mask.
    #[test]
    fn an_icon_without_alpha_is_cut_out_by_its_mask() {
        // Four pixels of green; the mask (white = transparent) hides the last one.
        let green = [0, 200, 0, 0];
        let color = green.repeat(4);
        let mask = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 255, 255, 0];
        let out = bgra_premultiplied_to_rgba(color, Some(&mask));
        assert_eq!(&out[..4], &[0, 200, 0, 255]);
        assert_eq!(&out[8..12], &[0, 200, 0, 255]);
        assert_eq!(&out[12..], &[0, 0, 0, 0]);
    }

    /// One stray pixel of alpha in an icon whose colour sits at alpha 0 used to hide the rest:
    /// the icon came out as a dot.
    #[test]
    fn a_stray_alpha_pixel_does_not_hide_the_icon() {
        let mut color = [10, 120, 10, 0].repeat(64);
        color[3] = 255;
        let out = bgra_premultiplied_to_rgba(color, None);
        let visible = out
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[3] == 255)
            .count();
        assert_eq!(visible, 64, "every pixel is drawn");
        // A real alpha channel is still honoured: mostly transparent with a solid shape.
        let mut sparse = [0, 0, 0, 0].repeat(64);
        for p in sparse.as_chunks_mut::<4>().0.iter_mut().take(20) {
            *p = [10, 120, 10, 255];
        }
        let out = bgra_premultiplied_to_rgba(sparse, None);
        let visible = out
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[3] == 255)
            .count();
        assert_eq!(visible, 20);
    }

    #[test]
    fn bitmap_buffer_len_rejects_overflow_and_extremes() {
        assert_eq!(bitmap_buffer_len(64, -64), Some((64, 64, 16_384)));
        assert_eq!(bitmap_buffer_len(0, 10), None);
        assert_eq!(bitmap_buffer_len(10, 0), None);
        assert_eq!(bitmap_buffer_len(-4, 10), None);
        assert_eq!(bitmap_buffer_len(10, i32::MIN), None);
        assert_eq!(bitmap_buffer_len(65_536, 8_193), None);
        assert_eq!(bitmap_buffer_len(16_384, 16_384), None);
    }
}
