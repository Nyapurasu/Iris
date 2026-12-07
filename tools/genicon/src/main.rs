//! Generates Iris's icons:
//!
//!   cargo run -p genicon
//!
//! Reads `crates/app/assets/brand/iris-source.png` and writes
//! - `crates/app/assets/brand/iris.ico`: the exe icon (taskbar, title bar, Explorer), multi-size
//! - `crates/app/assets/brand/iris-32.png`: the small mark at 2x
//! - `crates/app/assets/brand/iris-96.png`: the About and documentation mark
//! - `installer/wizard-*.bmp`: the installer's images (`installer/arke.iss`) at 100%-200% scaling,
//!   32-bit with transparency so the wizard's light and dark backgrounds show through
//!
//! The outputs are committed. Rerun after changing the source artwork.

#![expect(
    clippy::print_stdout,
    clippy::expect_used,
    reason = "command-line tool: prints progress and stops on errors"
)]

use std::path::Path;

use image::{RgbaImage, imageops};
use resvg::{tiny_skia, usvg};

/// Sizes Windows uses (16/24/32/48 at 100%-300% scaling, plus large icons).
const ICO_SIZES: [u32; 10] = [16, 20, 24, 32, 40, 48, 64, 96, 128, 256];
fn render_svg(tree: &usvg::Tree, size: u32) -> tiny_skia::Pixmap {
    let mut pixmap = tiny_skia::Pixmap::new(size, size).expect("pixmap");
    let scale = size as f32 / tree.size().width().max(tree.size().height());
    resvg::render(
        tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    pixmap
}

fn load_mark(path: &Path) -> RgbaImage {
    let artwork = image::open(path)
        .expect("read Iris source PNG")
        .into_rgba8();
    let (mut left, mut top) = artwork.dimensions();
    let (mut right, mut bottom) = (0, 0);
    // Ignore nearly transparent specks outside the supplied artwork when centering it.
    for (x, y, _) in artwork.enumerate_pixels().filter(|(_, _, p)| p[3] >= 16) {
        left = left.min(x);
        right = right.max(x + 1);
        top = top.min(y);
        bottom = bottom.max(y + 1);
    }
    assert!(right > left && bottom > top, "the Iris artwork is empty");
    let pad = 8;
    let left = left.saturating_sub(pad);
    let top = top.saturating_sub(pad);
    let right = right.saturating_add(pad).min(artwork.width());
    let bottom = bottom.saturating_add(pad).min(artwork.height());
    imageops::crop_imm(&artwork, left, top, right - left, bottom - top).to_image()
}

fn render_mark(mark: &RgbaImage, size: u32) -> RgbaImage {
    let edge = size - 2 * (size / 24).max(1);
    let image = image::DynamicImage::ImageRgba8(mark.clone())
        .resize(edge, edge, imageops::FilterType::Lanczos3)
        .into_rgba8();
    let mut square = RgbaImage::new(size, size);
    imageops::replace(
        &mut square,
        &image,
        i64::from((size - image.width()) / 2),
        i64::from((size - image.height()) / 2),
    );
    square
}

/// tiny-skia uses premultiplied alpha; ico and PNG want straight RGBA.
fn straight_rgba(pixmap: &tiny_skia::Pixmap) -> Vec<u8> {
    pixmap
        .pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect()
}

fn main() {
    // Preview: `cargo run -p genicon -- preview <svg> <out dir>` writes PNGs at a few taskbar
    // sizes for comparing designs.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("preview") && args.len() == 3 {
        let svg = std::fs::read(&args[1]).expect("read SVG");
        let tree = usvg::Tree::from_data(&svg, &usvg::Options::default()).expect("parse SVG");
        let out = Path::new(&args[2]);
        for size in [16, 24, 32, 48, 256] {
            let pixmap = render_svg(&tree, size);
            let image = ico::IconImage::from_rgba_data(size, size, straight_rgba(&pixmap));
            let file = std::fs::File::create(out.join(format!("{size}.png"))).expect("write PNG");
            image.write_png(file).expect("write PNG");
        }
        return;
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/app/assets/brand");
    let mark = load_mark(&root.join("iris-source.png"));

    let mut dir = ico::IconDir::new(ico::ResourceType::Icon);
    for size in ICO_SIZES {
        let image = ico::IconImage::from_rgba_data(size, size, render_mark(&mark, size).into_raw());
        dir.add_entry(ico::IconDirEntry::encode(&image).expect("encode icon"));
    }
    let file = std::fs::File::create(root.join("iris.ico")).expect("write iris.ico");
    dir.write(file).expect("write iris.ico");

    for size in [32, 96] {
        render_mark(&mark, size)
            .save(root.join(format!("iris-{size}.png")))
            .expect("write PNG");
    }
    installer_images(&mark);
    println!("generated {}", root.display());
}

/// Inno Setup's scaling steps; its images come in one file per step.
const SCALES: [(u32, &str); 5] = [
    (100, "100"),
    (125, "125"),
    (150, "150"),
    (175, "175"),
    (200, "200"),
];

/// The wizard's images: the mark in the corner of inner pages (55 px at 100%) and the side panel of
/// the first and last page (164x314 at 100%) with the mark near the top.
fn installer_images(mark: &RgbaImage) {
    let out = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../installer");
    std::fs::create_dir_all(&out).expect("create installer/");
    for (scale, tag) in SCALES {
        let px = |n: u32| n * scale / 100;
        let small = render_mark(mark, px(55));
        write_bmp(&out.join(format!("wizard-small-{tag}.bmp")), &small);
        let mut panel = RgbaImage::new(px(164), px(314));
        let art = render_mark(mark, px(112));
        imageops::replace(&mut panel, &art, i64::from(px(26)), i64::from(px(56)));
        write_bmp(&out.join(format!("wizard-{tag}.bmp")), &panel);
    }
}

/// A 32-bit bottom-up BMP with straight alpha (`WizardImageAlphaFormat=defined`).
fn write_bmp(path: &Path, pixmap: &RgbaImage) {
    let (w, h) = pixmap.dimensions();
    let rgba = pixmap.as_raw();
    let row = (w * 4) as usize;
    let data_len = row * h as usize;
    let mut bytes = Vec::with_capacity(54 + data_len);
    let file_len = u32::try_from(54 + data_len).expect("fits");
    let w32 = i32::try_from(w).expect("fits");
    let h32 = i32::try_from(h).expect("fits");
    bytes.extend_from_slice(b"BM");
    bytes.extend_from_slice(&file_len.to_le_bytes());
    bytes.extend_from_slice(&[0; 4]);
    bytes.extend_from_slice(&54u32.to_le_bytes());
    bytes.extend_from_slice(&40u32.to_le_bytes());
    bytes.extend_from_slice(&w32.to_le_bytes());
    bytes.extend_from_slice(&h32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&32u16.to_le_bytes());
    bytes.extend_from_slice(&[0; 4]); // BI_RGB
    bytes.extend_from_slice(&u32::try_from(data_len).expect("fits").to_le_bytes());
    bytes.extend_from_slice(&[0; 16]);
    for y in (0..h as usize).rev() {
        for px in rgba[y * row..(y + 1) * row].as_chunks::<4>().0 {
            bytes.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
        }
    }
    std::fs::write(path, bytes).expect("write BMP");
}
