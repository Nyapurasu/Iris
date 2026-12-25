//! Icon size of the Icons view: any size from Explorer's small icons to 256 px, past its extra
//! large, picked with the slider in the view options flyout (`explorer/viewopts.rs`).
//!
//! - Ctrl+Shift+1/2/3/4 jump to extra large, large, medium and small icons (Explorer's keys).
//! - Ctrl+mouse wheel over the list steps through [`IconSize::LADDER`]; past small icons it goes on
//!   to Details, and from Details it comes back to small icons, as in Explorer.
//! - The size is remembered per folder together with the view (`folder_views.rs`). The four named
//!   sizes are stored by name, as before sizes became continuous, so older builds still read them.
//! - Thumbnails are decoded at a size matching the tile and the display scale
//!   ([`iris_core::thumbs::source_size`]), so they stay sharp on high DPI without decoding more
//!   pixels than shown.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{Context, Pixels, ScrollDelta, ScrollEvent, Window, prelude::*, px};
use rust_i18n::t;

use super::{Explorer, ViewIcons, ViewIconsExtraLarge, ViewIconsMedium, ViewIconsSmall, ViewMode};
use crate::theme;

/// Icon size of the Icons view: the edge of a tile's image area in logical pixels, a multiple of
/// [`IconSize::GRAIN`] from [`IconSize::SMALL`] to [`IconSize::LARGEST`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct IconSize(u16);

/// Pixels of precise (touchpad) scrolling that count as one wheel notch.
const PIXELS_PER_STEP: f32 = 48.;

/// How many wheel notches a scroll event is worth when zooming. A pointer wheel's `Lines` are
/// the wheel's notches times the system's "lines per notch" (three by default, more when the user
/// raised it), so counting lines as notches stepped three stops and Details jumped past List
/// (#2292). Dividing by `lines_per_notch` gives back the notches, so a fast spin that Windows
/// coalesced into two or three notches in one event is still two or three steps, and a wheel
/// that sends fractions adds up. A touchpad's pixels are counted by [`PIXELS_PER_STEP`].
pub(crate) fn wheel_notches(delta: ScrollDelta, lines_per_notch: f32) -> f32 {
    match delta {
        ScrollDelta::Lines(p) => p.y / lines_per_notch.max(1.),
        ScrollDelta::Pixels(p) => f32::from(p.y) / PIXELS_PER_STEP,
    }
}

/// The system's lines per wheel notch. Tests send one line per notch.
pub(crate) fn lines_per_notch() -> f32 {
    #[cfg(test)]
    {
        1.
    }
    #[cfg(not(test))]
    {
        crate::platform::sys::wheel_lines_per_notch()
    }
}

/// Adds `notches` to what `carry` holds over and takes the whole steps out of it (positive:
/// larger), clamped to what [`zoom`] walks. The one carry every zoom input (Ctrl+wheel, pinch, in
/// folders and in the Recycle Bin) goes through.
pub(crate) fn take_steps(carry: &mut f32, notches: f32) -> i32 {
    *carry += notches;
    let whole = carry.trunc();
    *carry -= whole;
    // A wheel never sends anywhere near i32's range.
    whole.clamp(-16., 16.) as i32
}

/// What one Ctrl+wheel step lands on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ZoomTarget {
    Icons(IconSize),
    Details,
}

/// The four sizes Explorer names and the largest, smallest first, with their tile metrics.
const ANCHORS: [(IconSize, theme::Tile); 5] = [
    (IconSize::SMALL, theme::TILE_SMALL),
    (IconSize::MEDIUM, theme::TILE_MEDIUM),
    (IconSize::LARGE, theme::TILE_LARGE),
    (IconSize::EXTRA_LARGE, theme::TILE_XL),
    (IconSize::LARGEST, theme::TILE_LARGEST),
];

/// The Icons view's size and its zoom: the icon size, whether the cursor goes back into view
/// once the grid's new column count is known, and Ctrl+wheel movement not yet worth a step.
#[derive(Default)]
pub(crate) struct IconZoom {
    /// Icon size of the Icons view, remembered per folder with the view.
    pub(crate) size: IconSize,
    /// The grid's column count is about to change (new icon size or view): scroll the cursor
    /// back into view once the new count is known.
    pub(super) recenter: bool,
    /// Ctrl+wheel movement not yet worth a whole step (touchpads send small amounts).
    wheel: f32,
    pub(super) cached_source: Option<ZoomTarget>,
    /// Freeze the chosen texture keys, not copies of the bitmaps. The media
    /// store pins only the entries drawn by the current frame.
    pub(super) zoom_keys: HashMap<Arc<str>, Option<crate::media::MediaKey>>,
    pub(super) zoom_anchor: Option<usize>,
    settle: Option<gpui::Task<()>>,
    pub(super) thumbnail_scroll: ThumbnailScroll,
}

/// Defers Windows extraction while the user is moving quickly through the grid.
#[derive(Default)]
pub(super) struct ThumbnailScroll {
    last: Option<(iris_core::Gen, Pixels, Instant)>,
    settle: Option<gpui::Task<()>>,
}

impl ThumbnailScroll {
    const SETTLE: Duration = Duration::from_millis(120);

    pub(super) fn update(
        &mut self,
        generation: iris_core::Gen,
        offset: Pixels,
        cx: &mut Context<Explorer>,
    ) {
        let now = Instant::now();
        let Some((old_generation, old_offset, at)) = self.last else {
            self.last = Some((generation, offset, now));
            return;
        };
        if old_generation != generation {
            self.settle = None;
            self.last = Some((generation, offset, now));
            return;
        }
        let movement = (offset - old_offset).abs();
        if movement < px(1.) {
            return;
        }
        self.last = Some((generation, offset, now));
        let fast = movement >= px(96.)
            || (now.duration_since(at) <= Self::SETTLE
                && movement >= px(12.)
                && movement >= px(900. * now.duration_since(at).as_secs_f32()));
        if fast || self.settle.is_some() {
            self.settle = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Self::SETTLE).await;
                let _ = this.update(cx, |this, cx| {
                    this.icons.thumbnail_scroll.settle = None;
                    cx.notify();
                });
            }));
        }
    }

    pub(super) const fn paused(&self) -> bool {
        self.settle.is_some()
    }
}

impl Default for IconSize {
    /// The size the Icons view always had; what new folders get.
    fn default() -> Self {
        Self::LARGE
    }
}

impl IconSize {
    /// Explorer's small icons (Ctrl+Shift+4), the smallest size.
    pub(crate) const SMALL: Self = Self(48);
    /// Medium icons (Ctrl+Shift+3).
    pub(crate) const MEDIUM: Self = Self(64);
    /// Large icons (Ctrl+Shift+2), the default.
    pub(crate) const LARGE: Self = Self(88);
    /// Extra large icons (Ctrl+Shift+1).
    pub(crate) const EXTRA_LARGE: Self = Self(192);
    /// The largest size, past extra large by the slider or Ctrl+wheel (#267): File Explorer's
    /// largest thumbnails.
    pub(crate) const LARGEST: Self = Self(256);
    /// The slider moves in steps of this many pixels.
    const GRAIN: u16 = 4;
    /// Ctrl+wheel stops, smallest to largest: roughly even ratios, through the four named sizes.
    pub(crate) const LADDER: [Self; 12] = [
        Self(48),
        Self(56),
        Self(64),
        Self(76),
        Self(88),
        Self(104),
        Self(124),
        Self(144),
        Self(168),
        Self(192),
        Self(224),
        Self(256),
    ];

    /// The size nearest to `px` image pixels, clamped to the range and snapped to the grain.
    pub(crate) fn from_px(px: f32) -> Self {
        let (lo, hi) = (f32::from(Self::SMALL.0), f32::from(Self::LARGEST.0));
        let grain = f32::from(Self::GRAIN);
        let px = if px.is_finite() { px } else { hi };
        let snapped = (px.clamp(lo, hi) / grain).round() * grain;
        // Clamped to 48..=256 above, so the cast is exact.
        Self(snapped as u16)
    }

    /// Where the size sits on the slider, 0 (small) to 1 (extra large).
    pub(crate) fn fraction(self) -> f32 {
        let (lo, hi) = (f32::from(Self::SMALL.0), f32::from(Self::LARGEST.0));
        ((f32::from(self.0) - lo) / (hi - lo)).clamp(0., 1.)
    }

    /// The size at slider position `fraction`.
    pub(crate) fn from_fraction(fraction: f32) -> Self {
        let (lo, hi) = (f32::from(Self::SMALL.0), f32::from(Self::LARGEST.0));
        Self::from_px(lo + fraction.clamp(0., 1.) * (hi - lo))
    }

    /// Tile metrics: the named sizes use their own, sizes between them are interpolated, so the
    /// grid grows smoothly while the slider moves.
    pub(crate) fn tile(self) -> theme::Tile {
        let ((a, ta), (b, tb)) = ANCHORS
            .windows(2)
            .map(|w| (w[0], w[1]))
            .find(|(_, (b, _))| self.0 <= b.0)
            .unwrap_or((ANCHORS[3], ANCHORS[4]));
        let t = (f32::from(self.0.saturating_sub(a.0)) / f32::from(b.0 - a.0)).clamp(0., 1.);
        let mix = |p: Pixels, q: Pixels| px(f32::from(p).mul_add(1. - t, f32::from(q) * t).round());
        // The tile constants are at 100%; the interface scale multiplies the result.
        let k = theme::scale_pct() as f32 / 100.;
        theme::Tile {
            w: mix(ta.w, tb.w) * k,
            h: mix(ta.h, tb.h) * k,
            image: px(f32::from(self.0)) * k,
            icon: mix(ta.icon, tb.icon) * k,
        }
    }

    /// Explorer's name for this size, when it is one of the four.
    const fn named(self) -> Option<Named> {
        match self.0 {
            48 => Some(Named::Small),
            64 => Some(Named::Medium),
            88 => Some(Named::Large),
            192 => Some(Named::ExtraLarge),
            _ => None,
        }
    }

    /// Short label: Explorer's name for the size, or its pixel size in between.
    pub(crate) fn label(self) -> Cow<'static, str> {
        match self.named() {
            Some(Named::Small) => t!("menu.view_icons_small"),
            Some(Named::Medium) => t!("menu.view_icons_medium"),
            Some(Named::Large) => t!("menu.view_icons"),
            Some(Named::ExtraLarge) => t!("menu.view_icons_xl"),
            None => t!("view.icon_px", px = self.0),
        }
    }

    /// One wheel notch up (or Right on the view options slider): the next ladder stop above.
    pub(super) fn larger(self) -> Option<Self> {
        Self::LADDER.into_iter().find(|s| *s > self)
    }

    /// One wheel notch down (or Left on the slider): the next ladder stop below.
    pub(super) fn smaller(self) -> Option<Self> {
        Self::LADDER.into_iter().rev().find(|s| *s < self)
    }
}

/// The four sizes Explorer names, stored by these names as before sizes became continuous.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum Named {
    Small,
    Medium,
    Large,
    ExtraLarge,
}

/// How a size is stored: a named size by name (older builds read it), any other in whole pixels
/// (older builds fall back to large icons).
#[derive(serde::Deserialize)]
#[serde(untagged)]
enum Stored {
    Named(Named),
    Pixels(f32),
}

impl serde::Serialize for IconSize {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self.named() {
            Some(named) => named.serialize(s),
            None => s.serialize_u16(self.0),
        }
    }
}

impl<'de> serde::Deserialize<'de> for IconSize {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(match Stored::deserialize(d)? {
            Stored::Named(Named::Small) => Self::SMALL,
            Stored::Named(Named::Medium) => Self::MEDIUM,
            Stored::Named(Named::Large) => Self::LARGE,
            Stored::Named(Named::ExtraLarge) => Self::EXTRA_LARGE,
            Stored::Pixels(px) => Self::from_px(px),
        })
    }
}

/// Where `steps` Ctrl+wheel notches (positive: larger) go from `view` at `size`. Columns view and
/// moves that end where they started stay put (`None`).
pub(crate) fn zoom(view: ViewMode, size: IconSize, steps: i32) -> Option<ZoomTarget> {
    // Details sits one notch below small icons (`None` here).
    let start = match view {
        ViewMode::Details => None,
        ViewMode::Icons => Some(size),
        ViewMode::Columns => return None,
    };
    let mut at = start;
    // More notches than stops can't go further than the ends.
    for _ in 0..steps.unsigned_abs().min(16) {
        at = if steps > 0 {
            Some(at.map_or(IconSize::SMALL, |s| s.larger().unwrap_or(s)))
        } else {
            at.and_then(IconSize::smaller)
        };
    }
    (at != start).then(|| at.map_or(ZoomTarget::Details, ZoomTarget::Icons))
}

impl Explorer {
    /// Use the laid-out list itself. A collapsed, animated or absent sidebar does
    /// not necessarily take the nominal sidebar width. Estimate only before paint.
    pub(super) fn grid_width(&self) -> Pixels {
        let width = self.list_bounds.get().size.width;
        if width > px(0.) {
            width
        } else {
            self.measured.pane_width - super::layout::paper_margin()
        }
    }

    /// The grid's tile metrics at the current icon size. Compact density draws the rows of tiles
    /// closer together, like File Explorer's compact view (#438): the tile loses the room left
    /// under its two name lines (they still fit).
    pub(crate) fn tile(&self) -> theme::Tile {
        let mut tile = self.icons.size.tile();
        // A very narrow split can be smaller than one tile at the chosen zoom.
        let room = self.grid_width() - theme::s_16() * 2.;
        if room < tile.w {
            tile.w = room.max(theme::s_16());
            tile.image = tile.image.min(tile.w - theme::s_8());
            tile.icon = tile.icon.min(tile.image);
        }
        if self.display.density == crate::settings::Density::Compact {
            theme::Tile {
                h: tile.h - theme::s_4(),
                ..tile
            }
        } else {
            tile
        }
    }

    /// The user picked an icon size: show Icons at that size and remember it for this folder.
    pub(crate) fn pick_icon_size(&mut self, size: IconSize, cx: &mut Context<Self>) {
        self.finish_zoom();
        if self.view_mode == ViewMode::Icons && self.icons.size == size {
            return;
        }
        // Another layout brightens in; a size change within Icons (slider, Ctrl+wheel) is direct
        // manipulation and stays instant.
        if self.view_mode != ViewMode::Icons {
            self.view_cue.fire();
        }
        self.set_icon_size(size);
        self.set_view_mode(ViewMode::Icons, cx);
        self.remember_folder_view(cx);
        cx.notify();
    }

    /// Shows `size` without recording it anywhere.
    pub(super) fn set_icon_size(&mut self, size: IconSize) {
        if self.icons.size != size {
            self.icons.size = size;
            // Column count changes with the tile width: keep the cursor in view once it's known.
            self.icons.recenter = self.view_mode == ViewMode::Icons;
        }
    }

    pub(super) fn view_icons(&mut self, _: &ViewIcons, _: &mut Window, cx: &mut Context<Self>) {
        self.pick_icon_size(IconSize::LARGE, cx);
    }

    pub(super) fn view_icons_xl(
        &mut self,
        _: &ViewIconsExtraLarge,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pick_icon_size(IconSize::EXTRA_LARGE, cx);
    }

    pub(super) fn view_icons_medium(
        &mut self,
        _: &ViewIconsMedium,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pick_icon_size(IconSize::MEDIUM, cx);
    }

    pub(super) fn view_icons_small(
        &mut self,
        _: &ViewIconsSmall,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pick_icon_size(IconSize::SMALL, cx);
    }

    /// The view switcher's Icons button: Icons at the size this folder last had.
    pub(super) fn show_icons(&mut self, cx: &mut Context<Self>) {
        self.pick_icon_size(self.icons.size, cx);
    }

    /// Ctrl+wheel over the list. Returns whether the event was used (so the list doesn't scroll).
    pub(super) fn on_zoom_wheel(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) -> bool {
        // Quick Look covers the list and zooms its own preview.
        if self.quick_look.open || self.search.mode || self.view_mode == ViewMode::Columns {
            return false;
        }
        let notches = wheel_notches(event.delta, lines_per_notch());
        let steps = take_steps(&mut self.icons.wheel, notches);
        if steps == 0 {
            return true;
        }
        self.zoom_steps(steps, cx);
        true
    }

    pub(super) fn zoom_steps(&mut self, steps: i32, cx: &mut Context<Self>) {
        let Some(target) = zoom(self.view_mode, self.icons.size, steps) else {
            return;
        };
        self.zoom_to(target, cx);
    }

    /// Slider and wheel gestures share the original image set and a single settle timer.
    pub(super) fn zoom_to(&mut self, target: ZoomTarget, cx: &mut Context<Self>) {
        if self.grid_active() && target == ZoomTarget::Icons(self.icons.size) {
            return;
        }
        let anchor = if self.selection.is_empty() {
            self.zoom_top_item()
        } else {
            self.cursor.or_else(|| self.zoom_top_item())
        };
        if self.icons.cached_source.is_none() {
            self.icons.cached_source = Some(if self.grid_active() {
                ZoomTarget::Icons(self.icons.size)
            } else {
                ZoomTarget::Details
            });
        }
        match target {
            ZoomTarget::Icons(size) => {
                self.set_icon_size(size);
                self.set_view_mode(ViewMode::Icons, cx);
                self.icons.zoom_anchor = anchor;
            }
            ZoomTarget::Details => {
                self.set_view_mode(ViewMode::Details, cx);
                self.icons.zoom_anchor = None;
                if let Some(anchor) = anchor {
                    self.scroll_to_index(anchor, gpui::ScrollStrategy::Nearest);
                }
            }
        }
        // The folder view changes in memory immediately. Its store debounces the disk save.
        self.remember_folder_view(cx);
        let dragging = std::rc::Rc::clone(&self.view_options.slider_drag);
        self.icons.settle = Some(cx.spawn(async move |this, cx| {
            // Pausing with the mouse button down is still the same gesture.
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(125))
                    .await;
                if !dragging.get() {
                    break;
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.finish_zoom();
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn finish_zoom(&mut self) {
        self.icons.settle = None;
        self.icons.cached_source = None;
        self.icons.zoom_keys.clear();
    }

    pub(super) fn zoom_top_item(&self) -> Option<usize> {
        let scroll = self.scroll.0.borrow();
        let height = scroll.last_item_size?.item.height;
        if height <= px(0.) {
            return None;
        }
        let position =
            (-crate::media::clamped_scroll_offset(&scroll.base_handle).y / height).max(0.) as usize;
        if self.grid_active() {
            if let Some(groups) = self.grid_groups() {
                let end = position.saturating_add(super::groups::TILE_SLOTS);
                groups
                    .rows_in_slots(position, end)
                    .next()
                    .map(|row| row.start)
            } else {
                Some(position * self.measured.grid_cols.max(1))
            }
        } else {
            (position..position + 2).find_map(|row| self.item_at_row(row))
        }
    }

    /// Registers the view switching actions (Details, the icon sizes, Columns, the tree toggle).
    pub(super) fn view_actions(
        d: gpui::Stateful<gpui::Div>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        d.on_action(cx.listener(Self::unless_asking(Self::view_details)))
            .on_action(cx.listener(Self::unless_asking(Self::view_icons)))
            .on_action(cx.listener(Self::unless_asking(Self::view_icons_xl)))
            .on_action(cx.listener(Self::unless_asking(Self::view_icons_medium)))
            .on_action(cx.listener(Self::unless_asking(Self::view_icons_small)))
            .on_action(cx.listener(Self::unless_asking(Self::toggle_tree)))
            .on_action(cx.listener(Self::unless_asking(Self::view_columns)))
    }

    /// Decode size for grid thumbnails at the current icon size and display scale.
    pub(crate) fn thumbnail_px(&self) -> u32 {
        iris_core::thumbs::source_size(f32::from(self.tile().image), self.measured.ui_scale)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pointer wheel's lines are notches times the system's lines per notch, which is divided
    /// out (#2292): a notch is one step whatever the setting, and a coalesced fast spin of two or
    /// three notches is two or three steps.
    #[test]
    fn lines_are_divided_by_the_lines_per_notch() {
        let lines = |y: f32, per: f32| wheel_notches(ScrollDelta::Lines(gpui::point(0., y)), per);
        assert_eq!(lines(3., 3.), 1., "default setting, one notch");
        assert_eq!(
            lines(9., 3.),
            3.,
            "a spin Windows coalesced into three notches"
        );
        assert_eq!(lines(-10., 5.), -2., "a raised setting");
        assert_eq!(lines(1., 1.), 1.);
        assert_eq!(lines(0.75, 3.), 0.25, "a high-resolution wheel");
        let pixels = wheel_notches(
            ScrollDelta::Pixels(gpui::point(px(0.), px(PIXELS_PER_STEP))),
            3.,
        );
        assert_eq!(pixels, 1.);

        let mut carry = 0.;
        assert_eq!(take_steps(&mut carry, lines(0.5, 1.)), 0);
        assert_eq!(take_steps(&mut carry, lines(0.5, 1.)), 1);
        assert_eq!(take_steps(&mut carry, lines(-3., 3.)), -1);
        assert_eq!(take_steps(&mut carry, 100.), 16, "clamped");
        // From Details one notch is small icons, whatever the lines setting.
        let steps = take_steps(&mut 0., lines(3., 3.));
        assert_eq!(
            zoom(ViewMode::Details, IconSize::LARGE, steps),
            Some(ZoomTarget::Icons(IconSize::SMALL))
        );
    }

    #[test]
    fn wheel_steps_through_the_ladder_and_into_details() {
        use IconSize as S;
        use ZoomTarget as Z;
        let icons = ViewMode::Icons;
        assert_eq!(zoom(icons, S::LARGE, 1), Some(Z::Icons(S::from_px(104.))));
        assert_eq!(zoom(icons, S::LARGE, -1), Some(Z::Icons(S::from_px(76.))));
        assert_eq!(zoom(icons, S::MEDIUM, -2), Some(Z::Icons(S::SMALL)));
        assert_eq!(zoom(icons, S::SMALL, -1), Some(Z::Details));
        assert_eq!(
            zoom(icons, S::EXTRA_LARGE, 1),
            Some(Z::Icons(S::from_px(224.)))
        );
        assert_eq!(zoom(icons, S::LARGEST, 1), None, "largest already");
        assert_eq!(zoom(icons, S::LARGE, -9), Some(Z::Details), "clamped");
        assert_eq!(zoom(icons, S::LARGE, 40), Some(Z::Icons(S::LARGEST)));
        assert_eq!(zoom(icons, S::MEDIUM, 0), None);
        // A slider size between stops goes to the next stop either way.
        let between = S::from_px(92.);
        assert_eq!(zoom(icons, between, 1), Some(Z::Icons(S::from_px(104.))));
        assert_eq!(zoom(icons, between, -1), Some(Z::Icons(S::LARGE)));
        let details = ViewMode::Details;
        assert_eq!(zoom(details, S::EXTRA_LARGE, 1), Some(Z::Icons(S::SMALL)));
        assert_eq!(zoom(details, S::LARGE, -1), None, "Details is the smallest");
        assert_eq!(zoom(details, S::LARGE, 3), Some(Z::Icons(S::MEDIUM)));
        assert_eq!(zoom(ViewMode::Columns, S::LARGE, 1), None);
    }

    #[test]
    fn named_sizes_keep_their_tiles_and_sizes_between_grow_smoothly() {
        for (size, tile) in ANCHORS {
            assert_eq!(size.tile(), tile, "{size:?}");
        }
        let all: Vec<IconSize> = (0..=200)
            .map(|i| IconSize::from_fraction(i as f32 / 200.))
            .collect();
        assert_eq!(all.first(), Some(&IconSize::SMALL));
        assert_eq!(all.last(), Some(&IconSize::LARGEST));
        for pair in all.windows(2) {
            let (a, b) = (pair[0].tile(), pair[1].tile());
            assert!(a.w <= b.w && a.h <= b.h && a.image <= b.image && a.icon <= b.icon);
        }
        for size in &all {
            let t = size.tile();
            assert!(
                t.image < t.w && t.image < t.h,
                "{size:?}: image fits its tile"
            );
            assert!(t.icon <= t.image, "{size:?}: kind icon fits the image area");
        }
        assert!(IconSize::LADDER.windows(2).all(|w| w[0] < w[1]));
        assert!(ANCHORS.iter().all(|(s, _)| IconSize::LADDER.contains(s)));
    }

    #[test]
    fn slider_positions_snap_and_round_trip() {
        assert_eq!(IconSize::from_px(89.), IconSize::LARGE);
        assert_eq!(IconSize::from_px(91.), IconSize::from_px(92.));
        assert_eq!(IconSize::from_px(10.), IconSize::SMALL);
        assert_eq!(IconSize::from_px(1e6), IconSize::LARGEST);
        assert_eq!(IconSize::from_px(f32::NAN), IconSize::LARGEST);
        for size in IconSize::LADDER {
            assert_eq!(IconSize::from_fraction(size.fraction()), size);
        }
    }

    #[test]
    fn named_sizes_are_stored_by_name_others_in_pixels() {
        let json = |s: IconSize| serde_json::to_string(&s).unwrap();
        assert_eq!(json(IconSize::SMALL), r#""small""#);
        assert_eq!(json(IconSize::EXTRA_LARGE), r#""extra_large""#);
        assert_eq!(json(IconSize::from_px(120.)), "120");
        let back = |text: &str| serde_json::from_str::<IconSize>(text).unwrap();
        assert_eq!(back(r#""large""#), IconSize::LARGE);
        assert_eq!(back(r#""medium""#), IconSize::MEDIUM);
        assert_eq!(back("120.0"), IconSize::from_px(120.));
        assert_eq!(back("121"), IconSize::from_px(120.), "snapped");
        assert_eq!(back("5000"), IconSize::LARGEST, "clamped");
        assert_eq!(json(IconSize::LARGEST), "256");
        assert!(serde_json::from_str::<IconSize>(r#""huge""#).is_err());
    }
}
