// Copyright (C) 2026 Koimsurai
// SPDX-License-Identifier: AGPL-3.0-only
// Additional terms under section 7 of the license: see NOTICE.

//! The background image under the file list.
//!
//! It is held no larger than it takes to cover the screen it shows on, and of an animated picture
//! only the first frame, which is all that is drawn. GPUI's own loader keeps the picture at its
//! full size and every frame of it: a Full HD GIF of two minutes' worth of frames took a gigabyte,
//! and as much again in each window's GPU memory.

use std::path::PathBuf;
use std::sync::Arc;

use gpui::{App, Global, IntoElement, RenderImage, Styled as _, Window, div, prelude::*};

use crate::theme;

/// The picture to load: a file, and the pixels it has to cover.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Source {
    path: PathBuf,
    area: (u32, u32),
}

/// Reads and decodes a [`Source`] in the background, once for all windows.
struct Loader;

impl gpui::Asset for Loader {
    type Source = Source;
    type Output = Option<Arc<RenderImage>>;

    fn load(source: Source, cx: &mut App) -> impl Future<Output = Self::Output> + Send + 'static {
        let svg = cx.svg_renderer();
        async move {
            // A background is optional. Do not buffer an unbounded source.
            use std::io::Read as _;
            const MAX: u64 = 128 * 1024 * 1024;
            let mut bytes = Vec::new();
            let file = std::fs::File::open(&source.path).ok()?;
            file.take(MAX + 1).read_to_end(&mut bytes).ok()?;
            if bytes.len() as u64 > MAX {
                return None;
            }
            match iris_core::thumbs::decode_cover(&bytes, source.area) {
                Ok(picture) => crate::media::to_render_image(picture),
                // A path typed in Settings may name an SVG.
                Err(error) => svg
                    .render_single_frame(&bytes, 1.0)
                    .inspect_err(|_| log::warn!("the background image can't be shown: {error}"))
                    .ok(),
            }
        }
    }
}

/// The background image held in memory: drawn since the app started or since it was last dropped.
/// Asking GPUI for this one starts no decode nobody wants.
struct BackdropHeld(Source);

impl Global for BackdropHeld {}

/// Background image covering the list paper, drawn underneath. `None` if unset.
pub(super) fn layer(window: &mut Window, cx: &mut App) -> Option<impl IntoElement + use<>> {
    let Some((path, opacity)) = theme::backdrop() else {
        release(cx);
        return None;
    };
    let image = image(path, window, cx);
    Some(
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .rounded(theme::r_paper())
            .overflow_hidden()
            .opacity(opacity)
            .children(image.map(|image| {
                gpui::img(image)
                    .size_full()
                    .object_fit(gpui::ObjectFit::Cover)
            })),
    )
}

/// The picture at `path`, once it is decoded, large enough for `window`.
fn image(path: PathBuf, window: &mut Window, cx: &mut App) -> Option<Arc<RenderImage>> {
    let held = cx.try_global::<BackdropHeld>().map(|held| held.0.clone());
    let held = held.filter(|held| held.path == path);
    let shown = pixels(window.viewport_size(), window);
    let source = match held {
        Some(held) if held.area.0 >= shown.0 && held.area.1 >= shown.1 => held,
        held => {
            // The whole screen at once: the window can grow to that. Never smaller than before,
            // so that windows on two screens don't take turns.
            let screen = window
                .display(cx)
                .map_or((0, 0), |screen| pixels(screen.bounds().size, window));
            let area = [shown, held.as_ref().map_or((0, 0), |held| held.area)]
                .into_iter()
                .fold(screen, |a, b| (a.0.max(b.0), a.1.max(b.1)));
            if held.is_some() {
                // Larger than the one the windows on another screen drew, which goes.
                cx.refresh_windows();
            }
            release(cx);
            let source = Source { path, area };
            cx.set_global(BackdropHeld(source.clone()));
            source
        }
    };
    window.use_asset::<Loader>(&source, cx).flatten()
}

/// `size` in the pixels of `window`'s screen.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a screen's size is small and not negative"
)]
fn pixels(size: gpui::Size<gpui::Pixels>, window: &Window) -> (u32, u32) {
    let scale = window.scale_factor();
    let whole = |length: gpui::Pixels| (f32::from(length) * scale).round() as u32;
    (whole(size.width), whole(size.height))
}

/// Gives back the background image's pixels and its copies in the windows' GPU memory.
fn release(cx: &mut App) {
    if !cx.has_global::<BackdropHeld>() {
        return;
    }
    let BackdropHeld(source) = cx.remove_global::<BackdropHeld>();
    // Already asked for (it was held), so this starts nothing.
    if let Some(Some(image)) = cx.fetch_asset::<Loader>(&source) {
        crate::media::drop_image_later(image, cx);
    }
    cx.remove_asset::<Loader>(&source);
}
