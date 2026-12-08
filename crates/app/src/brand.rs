//! The Iris mark on the About page.
//!
//! The mark is multi-color, so it is a PNG (`cargo run -p genicon` scales the brand artwork)
//! rather than an SVG drawn as a one-color mask like the UI icons.

use std::sync::{Arc, LazyLock};

use gpui::{AnyElement, Image, ImageFormat, IntoElement, Styled, img};

static LARGE: LazyLock<Arc<Image>> =
    LazyLock::new(|| png(include_bytes!("../assets/brand/iris-96.png")));

fn png(bytes: &'static [u8]) -> Arc<Image> {
    Arc::new(Image::from_bytes(ImageFormat::Png, bytes.to_vec()))
}

/// About page mark, shown next to the app name and version.
pub(crate) fn about_mark() -> AnyElement {
    img(LARGE.clone())
        .size(crate::theme::scaled_px(56.))
        .flex_none()
        .into_any_element()
}

/// Compact Iris mark for the centered setup guide wizard.
pub(crate) fn guide_mark() -> AnyElement {
    img(LARGE.clone())
        .size(crate::theme::scaled_px(40.))
        .flex_none()
        .into_any_element()
}
