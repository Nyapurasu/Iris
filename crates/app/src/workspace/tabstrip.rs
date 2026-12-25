//! Tabs on top when they don't all fit (#533, #541): how narrow a tab gets before the strip
//! scrolls, the close button that only takes room from the title where it shows, and the scroll
//! buttons at the ends of the strip that show there are more tabs and step to them.
//!
//! Everything here reads what the strip's scroll handle already holds from the last layout (its
//! bounds, offset, largest offset and the tabs' places): nothing is measured on its own.

use std::rc::Rc;

use gpui::{
    AnyElement, App, ClickEvent, Context, Pixels, Point, ScrollHandle, Window, canvas, point,
    prelude::*, px,
};
use rust_i18n::t;

use super::Workspace;

use crate::assets::Icon;
use crate::theme;

/// Standard width of an unpinned horizontal tab (logical pixels at 100%).
pub(super) const TAB_MAX_W: f32 = 200.;

/// The narrowest an unpinned tab on top gets before the strip scrolls instead: 1/3 of
/// [`TAB_MAX_W`] (logical pixels at 100%). Tabs shrink smoothly down to this width as more open,
/// and only overflow into horizontal scrolling once they can no longer fit at this minimum.
pub(super) const TAB_MIN_W: f32 = TAB_MAX_W / 3.;

/// Base width of a pinned horizontal tab (logical pixels at 100%).
pub(super) const TAB_PINNED_W: f32 = 132.;

/// Target width for each live unpinned horizontal tab given the strip's available `budget`, the
/// width already taken by pinned/leaving tabs and gaps (`fixed_w`), and the sum of live unpinned
/// animation fractions (`unpinned_units`). Shrinks smoothly from `max_w` down to `min_w` (1/3),
/// clamping at `min_w` so excess tabs overflow and scroll.
pub(super) fn unpinned_tab_width(
    budget: Pixels,
    fixed_w: Pixels,
    unpinned_units: f32,
    max_w: Pixels,
    min_w: Pixels,
) -> Pixels {
    if unpinned_units <= 0. || budget <= px(0.) {
        return max_w;
    }
    let available = (budget - fixed_w).max(px(0.));
    (available / unpinned_units).clamp(min_w, max_w)
}

/// What rounding may leave of an offset at either end.
const EDGE: Pixels = px(0.5);

/// The room the close button takes at the end of a tab when it shows: the button and the gap
/// before it.
pub(super) fn close_room() -> Pixels {
    theme::s_20() + theme::s_4()
}

/// The strip's own state, apart from the sidebar's: tabs on top don't draw the sidebar's tab list.
#[derive(Default)]
pub(super) struct Strip {
    titles: std::collections::HashMap<u64, TitleFit>,
    /// The strip, which scrolls sideways when the tabs don't fit.
    pub(super) scroll: ScrollHandle,
    /// The tab last scrolled into view there (the active one, once each time it changes), and
    /// the strip's width then.
    pub(super) revealed: std::cell::Cell<Option<(usize, Pixels)>>,
    /// The tab on top the pointer rests on (its place), as the strip was last laid out: its
    /// close button shows and takes its room from the title.
    pub(super) hovered: Rc<std::cell::Cell<Option<usize>>>,
    /// Measured outer width of the `tab-strip` row from the last layout, used to shrink
    /// unpinned tabs smoothly down to `TAB_MIN_W` before overflowing.
    pub(super) outer_width: Rc<std::cell::Cell<Pixels>>,
}

/// Natural size stays independent of available space and hover. A navigation
/// can interrupt another one, so retarget from the currently displayed size.
struct TitleFit {
    titles: Vec<gpui::SharedString>,
    positions: [Option<gpui::SharedString>; 2],
    font: gpui::Font,
    size: Pixels,
    pinned: bool,
    from: (Pixels, f32),
    target: (Pixels, f32),
    started: std::time::Instant,
}

impl TitleFit {
    fn sample(&self, now: std::time::Instant) -> (Pixels, f32) {
        if !crate::motion::enabled() || self.from == self.target {
            return self.target;
        }
        let t = crate::motion::ease_out_soft(crate::motion::progress(
            now.saturating_duration_since(self.started),
            std::time::Duration::from_millis(190),
        ));
        if t >= 1. {
            return self.target;
        }
        (
            self.from.0 + (self.target.0 - self.from.0) * t,
            self.from.1 + (self.target.1 - self.from.1) * t,
        )
    }
}

fn natural_size(
    window: &Window,
    row: &super::sidebar::TabRow,
    font: &gpui::Font,
    size: Pixels,
) -> (Pixels, f32) {
    let measure = |side: usize, title: &gpui::SharedString| {
        let run = gpui::TextRun {
            len: title.len(),
            font: font.clone(),
            color: gpui::Hsla::default(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        window
            .text_system()
            .shape_line(title.clone(), size, &[run], None)
            .width
            .ceil()
            + row.positions[side].as_ref().map_or(px(0.), |p| {
                theme::s_8() + theme::fs_11() * 0.62 * p.len() as f32
            })
            + theme::icon()
            + theme::s_8()
    };
    let base = theme::scaled_px(if row.pinned { TAB_PINNED_W } else { TAB_MAX_W });
    let left = measure(0, &row.titles[0]);
    let (content, share) = if let Some(second) = row.titles.get(1) {
        let left = left + theme::s_8();
        let right = measure(1, second) + theme::s_8();
        let sum = left + right;
        (sum - theme::s_4(), (left / sum).clamp(0.16, 0.84))
    } else {
        (left, 0.5)
    };
    let width = content + theme::s_8() + theme::s_6() + close_room();
    (width.clamp(base, base * 2.), share)
}

impl Strip {
    pub(super) fn clear_titles(&mut self) {
        self.titles.clear();
    }

    pub(super) fn fit_titles(
        &mut self,
        rows: &mut [super::sidebar::TabRow],
        window: &Window,
        cx: &App,
    ) {
        let now = cx.background_executor().now();
        let font = theme::ui_font_at(gpui::FontWeight::NORMAL);
        for row in rows.iter_mut() {
            let size = if row.pinned {
                theme::fs_13()
            } else {
                theme::fs_14()
            };
            let previous = self.titles.get(&row.id);
            if previous.is_none_or(|old| {
                old.titles != row.titles
                    || old.positions != row.positions
                    || old.size != size
                    || old.font != font
                    || old.pinned != row.pinned
            }) {
                let mut target = natural_size(window, row, &font, size);
                let mut from = previous.map_or(target, |old| old.sample(now));
                // The split transition already interpolates from a single title.
                // Preserve the actual divider position when either side closes.
                if row.split_exit.is_some() {
                    target.1 = from.1;
                } else if !row.is_split() || previous.is_none_or(|old| old.titles.len() == 1) {
                    from.1 = target.1;
                }
                // Pin changes already interpolate from the tab's measured width.
                if previous.is_some_and(|old| old.pinned != row.pinned) {
                    from.0 = target.0;
                }
                self.titles.insert(
                    row.id,
                    TitleFit {
                        titles: row.titles.clone(),
                        positions: row.positions.clone(),
                        font: font.clone(),
                        size,
                        pinned: row.pinned,
                        from,
                        target,
                        started: now,
                    },
                );
            }
            let fit = &self.titles[&row.id];
            let current = fit.sample(now);
            if current != fit.target {
                window.request_animation_frame();
            }
            row.preferred_width = current.0;
            row.left_share = current.1;
        }
        if self.titles.len() > rows.len() {
            let live: std::collections::HashSet<_> = rows.iter().map(|row| row.id).collect();
            self.titles.retain(|id, _| live.contains(id));
        }
    }
}

/// Whether the tabs overflow the strip and which ways it can scroll, as last laid out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct StripEdges {
    /// The tabs are wider than the strip: the scroll buttons show.
    pub(super) overflow: bool,
    /// Tabs are cut off at the start (the back button works).
    pub(super) back: bool,
    /// Tabs are cut off at the end (the forward button works).
    pub(super) forward: bool,
}

impl StripEdges {
    /// From the strip's scroll handle.
    pub(super) fn of(scroll: &ScrollHandle) -> Self {
        let max = scroll.max_offset().x;
        let x = crate::media::clamped_scroll_offset(scroll).x;
        let overflow = max > EDGE;
        Self {
            overflow,
            back: overflow && x < -EDGE,
            forward: overflow && x > -max + EDGE,
        }
    }
}

/// Where a press on a scroll button moves the strip's offset: the next tab cut off at that end
/// comes fully into view, about one tab's width. `view` is the strip's visible left and right
/// edge, `items` each tab's left and right edge unscrolled, `x` the offset now (0 or less) and
/// `max` the largest scroll.
fn step_to(
    view: (Pixels, Pixels),
    items: &[(Pixels, Pixels)],
    x: Pixels,
    max: Pixels,
    forward: bool,
) -> Pixels {
    let target = if forward {
        items
            .iter()
            .find(|(_, right)| *right + x > view.1 + EDGE)
            .map_or(-max, |(_, right)| view.1 - *right)
    } else {
        items
            .iter()
            .rev()
            .find(|(left, _)| *left + x < view.0 - EDGE)
            .map_or(px(0.), |(left, _)| view.0 - *left)
    };
    target.clamp(-max, px(0.))
}

/// The tab under `mouse` in the strip, if any: only where the strip shows it, not where it is
/// scrolled out of view.
fn tab_at(scroll: &ScrollHandle, mouse: Point<Pixels>) -> Option<usize> {
    if !scroll.bounds().contains(&mouse) {
        return None;
    }
    let at = point(
        mouse.x - crate::media::clamped_scroll_offset(scroll).x,
        mouse.y,
    );
    (0..scroll.children_count()).find(|&ix| {
        scroll
            .bounds_for_item(ix)
            .is_some_and(|bounds| bounds.contains(&at))
    })
}

/// The tab the pointer rests on, as hover styles count it: not while something is dragged or
/// after a key press.
fn hovered_tab(scroll: &ScrollHandle, window: &Window, cx: &App) -> Option<usize> {
    if cx.has_active_drag() || window.last_input_was_keyboard() {
        return None;
    }
    tab_at(scroll, window.mouse_position())
}

impl Workspace {
    /// A press on the scroll button at one end of the strip.
    fn scroll_strip(&mut self, forward: bool, cx: &mut Context<Self>) {
        let scroll = &self.strip.scroll;
        let view = scroll.bounds();
        let items: Vec<(Pixels, Pixels)> = (0..scroll.children_count())
            .filter_map(|ix| scroll.bounds_for_item(ix))
            .map(|b| (b.left(), b.right()))
            .collect();
        let offset = scroll.offset();
        let x = step_to(
            (view.left(), view.right()),
            &items,
            offset.x,
            scroll.max_offset().x,
            forward,
        );
        if x != offset.x {
            scroll.set_offset(point(x, offset.y));
            cx.notify();
        }
    }

    /// The scroll button at the start (`forward` false) or the end of the strip, drawn while the
    /// tabs overflow; dimmed once the strip is scrolled all the way that way (#541).
    pub(super) fn strip_scroll_button(
        forward: bool,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (id, label) = if forward {
            ("strip-scroll-right", t!("sidebar.scroll_tabs_right"))
        } else {
            ("strip-scroll-left", t!("sidebar.scroll_tabs_left"))
        };
        crate::components::IconButton::new(id, Icon::ChevronRight, label)
            .size(crate::components::IconButtonSize::Compact)
            .disabled(!enabled)
            .turn(if forward { 0. } else { std::f32::consts::PI })
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.scroll_strip(forward, cx);
            }))
            .into_any_element()
    }
    /// Draws the strip once more when this frame's layout changed what it was drawn from: the
    /// tabs started or stopped overflowing, reached an end (the active tab was scrolled into
    /// view), or another tab is under the pointer. `drawn` is what this frame's buttons were
    /// drawn from. It settles at once: neither depends on what it changes (a hovered tab's title
    /// gives way inside the tab, which keeps its width).
    pub(super) fn strip_watch(
        &self,
        drawn: StripEdges,
        indices: Rc<[Option<usize>]>,
    ) -> AnyElement {
        let scroll = self.strip.scroll.clone();
        let hovered = Rc::clone(&self.strip.hovered);
        let outer_width = Rc::clone(&self.strip.outer_width);
        let drawn_hover = hovered.get();
        let drawn_width = outer_width.get();
        canvas(
            move |bounds, window, cx| {
                let width_changed = (bounds.size.width - drawn_width).abs() > EDGE;
                if width_changed {
                    outer_width.set(bounds.size.width);
                }
                let hover = hovered_tab(&scroll, window, cx)
                    .and_then(|slot| indices.get(slot).copied().flatten());
                if width_changed || StripEdges::of(&scroll) != drawn || hover != drawn_hover {
                    hovered.set(hover);
                    window.on_next_frame(|window, _| window.refresh());
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .into_any_element()
    }

    /// Whether tab `ix` on top shows its close button: it is the active tab, or the pointer rests
    /// on it.
    pub(super) fn strip_close_shown(&self, ix: usize) -> bool {
        ix == self.active || self.strip.hovered.get() == Some(ix)
    }
}

#[cfg(test)]
impl Workspace {
    /// The strip's scroll offset (0 or less).
    pub(crate) fn strip_offset_for_test(&self) -> Pixels {
        self.strip.scroll.offset().x
    }

    /// The strip's largest scroll offset.
    pub(crate) fn strip_max_offset_for_test(&self) -> Pixels {
        self.strip.scroll.max_offset().x
    }

    /// Whether the strip's back and forward buttons work.
    pub(crate) fn strip_edges_for_test(&self) -> (bool, bool) {
        let edges = StripEdges::of(&self.strip.scroll);
        (edges.back, edges.forward)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tabs(count: usize, width: f32) -> Vec<(Pixels, Pixels)> {
        let mut left = 0.;
        (0..count)
            .map(|_| {
                let tab = (px(left), px(left + width));
                left += width;
                tab
            })
            .collect()
    }

    #[test]
    fn forward_brings_the_next_cut_off_tab_into_view() {
        // Ten 100 px tabs in a 350 px strip: 650 px of scroll.
        let items = tabs(10, 100.);
        let view = (px(0.), px(350.));
        let x = step_to(view, &items, px(0.), px(650.), true);
        assert_eq!(
            x,
            px(-50.),
            "the fourth tab, half shown, comes fully into view"
        );
        let x = step_to(view, &items, x, px(650.), true);
        assert_eq!(x, px(-150.), "then one tab further");
    }

    #[test]
    fn back_brings_the_previous_cut_off_tab_into_view() {
        let items = tabs(10, 100.);
        let view = (px(0.), px(350.));
        let x = step_to(view, &items, px(-150.), px(650.), false);
        assert_eq!(
            x,
            px(-100.),
            "the second tab, half shown, comes fully into view"
        );
        let x = step_to(view, &items, x, px(650.), false);
        assert_eq!(x, px(0.), "then the first");
    }

    #[test]
    fn steps_stop_at_the_ends() {
        let items = tabs(10, 100.);
        let view = (px(0.), px(350.));
        assert_eq!(step_to(view, &items, px(0.), px(650.), false), px(0.));
        assert_eq!(step_to(view, &items, px(-650.), px(650.), true), px(-650.));
        // A strip that doesn't start at the window's edge.
        let view = (px(200.), px(550.));
        let items: Vec<_> = items
            .into_iter()
            .map(|(l, r)| (l + px(200.), r + px(200.)))
            .collect();
        assert_eq!(step_to(view, &items, px(0.), px(650.), true), px(-50.));
    }

    #[test]
    fn unpinned_tabs_shrink_to_one_third_before_clamping() {
        let max_w = px(TAB_MAX_W);
        let min_w = px(TAB_MIN_W);
        let gap = px(4.);
        let budget = px(600.);

        // 2 tabs fit at full 200 px width.
        let w2 = unpinned_tab_width(budget, gap * 2., 2., max_w, min_w);
        assert_eq!(w2, max_w);

        // 4 tabs shrink evenly below 200 px and stay above 1/3.
        let w4 = unpinned_tab_width(budget, gap * 4., 4., max_w, min_w);
        assert!(w4 < max_w && w4 > min_w, "w4={w4:?}");
        assert!((w4 * 4. + gap * 4. - budget).abs() < px(0.1));

        // 7 tabs shrink further, still above 1/3.
        let w7 = unpinned_tab_width(budget, gap * 7., 7., max_w, min_w);
        assert!(w7 < w4 && w7 > min_w, "w7={w7:?}");

        // 12 tabs would need less than 1/3, so they clamp at 1/3 (allowing overflow).
        let w12 = unpinned_tab_width(budget, gap * 12., 12., max_w, min_w);
        assert_eq!(w12, min_w);
    }
}
