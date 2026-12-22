//! Read native folder covers on a background thread. Only the isolated host may extract.
use super::{Com, PCWSTR, SHCreateItemFromParsingName, Thumbnail, bitmap_bgra, convert_bgra, wide};
use std::path::Path;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Shell::{
    IShellItem, IThumbnailCache, LocalThumbnailCache, WTS_EXTRACT, WTS_FLAGS, WTS_INCACHEONLY,
    WTS_SCALETOREQUESTEDSIZE,
};

/// Fast path for the loader. No thumbnail provider, IPC encoding or Iris disk cache.
pub fn folder_thumbnail_cached(path: &Path, size: u32) -> Option<Thumbnail> {
    read_cover(path, size, WTS_INCACHEONLY)
}

/// Host only. WTS_EXTRACT consults the cache and generates on a miss.
pub fn folder_thumbnail(path: &Path, size: u32) -> Option<Thumbnail> {
    read_cover(path, size, WTS_EXTRACT)
}

fn read_cover(path: &Path, size: u32, mode: WTS_FLAGS) -> Option<Thumbnail> {
    // The loader processes many entries on one worker. Opening and closing
    // an apartment for every folder dominates the cost of a warm hit.
    thread_local! {
        static CACHE: Option<(IThumbnailCache, Com)> = open_cache();
    }
    CACHE.with(|session| {
        let (cache, _) = session.as_ref()?;
        lookup(cache, path, size, mode)
    })
}

fn open_cache() -> Option<(IThumbnailCache, Com)> {
    let com = Com::init().ok()?;
    // SAFETY: the interface stays on this thread. Tuple fields drop in order,
    // releasing the interface before COM is uninitialized.
    let cache =
        unsafe { CoCreateInstance(&LocalThumbnailCache, None, CLSCTX_INPROC_SERVER) }.ok()?;
    Some((cache, com))
}

fn lookup(cache: &IThumbnailCache, path: &Path, size: u32, mode: WTS_FLAGS) -> Option<Thumbnail> {
    let path = wide(path.as_os_str());
    // SAFETY: the apartment is initialized and the path is NUL terminated.
    let item: IShellItem =
        unsafe { SHCreateItemFromParsingName(PCWSTR(path.as_ptr()), None) }.ok()?;
    let read = |side, mode| {
        let mut shared = None;
        // SAFETY: the item and output slot are live throughout the call.
        unsafe {
            cache.GetThumbnail(
                &item,
                side,
                mode | WTS_SCALETOREQUESTEDSIZE,
                Some(&raw mut shared),
                None,
                None,
            )
        }
        .ok()?;
        let shared = shared?;
        // SAFETY: this HBITMAP is borrowed. Copy its pixels before releasing ISharedBitmap.
        let bitmap = unsafe { shared.GetSharedBitmap() }.ok()?;
        let (width, height, bgra) = bitmap_bgra(bitmap)?;
        // Shell folder covers may have arbitrary RGB in transparent pixels.
        // Never infer opacity from their color as we do for legacy icons.
        Some(Thumbnail {
            width,
            height,
            rgba: convert_bgra(bgra, None, true),
        })
    };
    let first = read(size, mode)?;
    cover(first, |side| read(side, WTS_INCACHEONLY))
}

fn cover(first: Thumbnail, cached: impl Fn(u32) -> Option<Thumbnail>) -> Option<Thumbnail> {
    let valid = transparent_frame(&first);
    let crop = valid.then(|| padding(&first)).flatten();
    if valid && (crop.is_none() || first.width >= 192) {
        return Some(trim(first, crop));
    }
    for side in [384, 96] {
        if side != first.width
            && (!valid || side > first.width)
            && let Some(other) = cached(side)
            && transparent_frame(&other)
        {
            let frame = padding(&other);
            return Some(trim(other, frame));
        }
    }
    valid.then(|| trim(first, crop))
}

// A native folder has clear margins and a visible body. Some cache tiers
// flatten the alpha channel, sometimes with a few clear pixels at the corners.
// Validate every candidate, including fallbacks, before sending it to the GPU.
fn transparent_frame(image: &Thumbnail) -> bool {
    let n = image.width as usize;
    if image.width != image.height || !(32..=16384).contains(&n) || image.rgba.len() != n * n * 4 {
        return false;
    }
    let pixels = image.rgba.as_chunks::<4>().0;
    let inset = n / 32;
    let clear = (0..n)
        .flat_map(|i| {
            [
                inset * n + i,
                (n - inset - 1) * n + i,
                i * n + inset,
                i * n + n - inset - 1,
            ]
        })
        .filter(|&i| pixels[i][3] <= 16)
        .count();
    clear >= n * 3 && pixels.iter().filter(|p| p[3] >= 128).nth(n).is_some()
}

/// (left, top, edge) for a centered, undersized Windows folder. A native
/// 256px folder occupies 224x176 at (16, 34). Retain the native margins
/// and vertical alignment. Leave other shapes and full-size art alone.
fn padding(image: &Thumbnail) -> Option<(usize, usize, usize)> {
    let n = image.width as usize;
    if image.width != image.height || !(32..=16384).contains(&n) || image.rgba.len() != n * n * 4 {
        return None;
    }
    let pixels = image.rgba.as_chunks::<4>().0;
    let solid = |p: &[u8; 4]| p[3] >= 128;
    let top = pixels.iter().position(solid)? / n;
    let bottom = pixels.iter().rposition(solid)? / n + 1;
    let height = bottom - top;
    if height * 5 >= n * 3 || height < 8 {
        return None;
    }
    let (mut left, mut right) = (n, 0);
    for row in pixels[top * n..bottom * n].chunks_exact(n) {
        if let Some(x) = row.iter().position(solid) {
            left = left.min(x);
            right = right.max(row.iter().rposition(solid)? + 1);
        }
    }
    let width = right - left;
    if !(height * 11..=height * 15).contains(&(width * 10))
        || (left + right).abs_diff(n) > n / 6
        || (top + bottom).abs_diff(n) > n / 6
    {
        return None;
    }
    let edge = (width * 8 + 3) / 7;
    if edge >= n {
        return None;
    }
    let x = left.saturating_sub((edge - width) / 2).min(n - edge);
    let y = top.saturating_sub((edge * 34 + 128) / 256).min(n - edge);
    Some((x, y, edge))
}

fn trim(mut image: Thumbnail, crop: Option<(usize, usize, usize)>) -> Thumbnail {
    if let Some((x, y, edge)) = crop
        && let Ok(side) = u32::try_from(edge)
    {
        let stride = image.width as usize;
        for row in 0..edge {
            let start = ((row + y) * stride + x) * 4;
            image
                .rgba
                .copy_within(start..start + edge * 4, row * edge * 4);
        }
        image.rgba.truncate(edge * edge * 4);
        image.width = side;
        image.height = side;
    }
    image
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bitmap(n: u32, x: usize, y: usize, w: usize, h: usize) -> Thumbnail {
        let side = n as usize;
        let mut rgba = vec![0; side * side * 4];
        for row in y..y + h {
            rgba[(row * side + x) * 4..(row * side + x + w) * 4].fill(255);
        }
        Thumbnail {
            width: n,
            height: n,
            rgba,
        }
    }

    #[test]
    fn padded_cover_keeps_contents_and_matches_native_margins() {
        let mut small = bitmap(384, 136, 145, 112, 88);
        let content = (178 * 384 + 190) * 4;
        small.rgba[content..content + 4].copy_from_slice(&[42, 31, 220, 255]);
        let corrected = cover(small, |_| panic!("already have enough pixels")).unwrap();
        let mut expected = bitmap(128, 8, 17, 112, 88);
        let target = (50 * 128 + 62) * 4;
        expected.rgba[target..target + 4].copy_from_slice(&[42, 31, 220, 255]);
        assert_eq!(corrected, expected);
        assert_eq!(padding(&corrected), None);
        let big = cover(bitmap(512, 181, 193, 150, 118), |_| None).unwrap();
        assert_eq!((big.width, big.height), (171, 171));
    }

    #[test]
    fn normal_and_non_folder_art_do_not_trigger_extra_reads() {
        for image in [
            bitmap(384, 23, 50, 337, 265),
            bitmap(256, 17, 34, 224, 176),
            bitmap(128, 32, 32, 64, 64),
        ] {
            assert_eq!(
                cover(image.clone(), |_| panic!("unnecessary cache lookup")),
                Some(image)
            );
        }
    }

    #[test]
    fn black_cache_matte_uses_transparent_tier() {
        let mut black = bitmap(128, 45, 48, 38, 30);
        for p in black.rgba.as_chunks_mut::<4>().0 {
            p[3] = 255;
        }
        let result = cover(black, |side| {
            assert_eq!(side, 384);
            Some(bitmap(384, 136, 145, 112, 88))
        });
        assert_eq!(result, Some(bitmap(128, 8, 17, 112, 88)));
    }

    #[test]
    fn empty_or_flattened_tiers_never_reach_the_renderer() {
        let mut matte = bitmap(256, 0, 0, 256, 256);
        for p in matte.rgba.as_chunks_mut::<4>().0 {
            *p = [3, 5, 4, 255];
        }
        matte.rgba[..4].fill(0);
        assert_eq!(cover(matte.clone(), |_| Some(matte.clone())), None);
        assert_eq!(cover(bitmap(96, 0, 0, 0, 0), |_| None), None);
        let result = cover(matte.clone(), |side| {
            if side == 384 {
                Some(matte.clone())
            } else {
                Some(bitmap(96, 6, 12, 84, 66))
            }
        });
        assert_eq!(result, Some(bitmap(96, 6, 12, 84, 66)));
    }

    #[test]
    fn sparse_cover_with_hidden_rgb_keeps_real_alpha() {
        let mut raw = bitmap(384, 136, 145, 112, 88);
        for p in raw.rgba.as_chunks_mut::<4>().0 {
            if p[3] == 0 {
                *p = [255, 255, 255, 0];
            }
        }
        raw.rgba = convert_bgra(raw.rgba, None, true);
        assert_eq!(cover(raw, |_| None), Some(bitmap(128, 8, 17, 112, 88)));
    }
}
