use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{App, Pixels, SharedString, div, prelude::*, svg};

use crate::assets::Icon;
use crate::theme;

const OPEN: Duration = Duration::from_millis(200);
const CLOSE: Duration = Duration::from_millis(180);
const PIN_RESIZE: Duration = Duration::from_millis(200);
const SPLIT_RESIZE: Duration = Duration::from_millis(190);

/// All a leaving tab needs to paint. The actual tab and its panes are dropped immediately.
pub(super) struct ClosedTabVisual {
    pub id: u64,
    pub title: SharedString,
    pub icon: Icon,
    pub active: bool,
    pub width: Option<Pixels>,
    pub split: bool,
    pub rail_split: Option<Box<super::sidebar::TabRow>>,
    pub pinned: bool,
}

struct Exit {
    tab: Rc<ClosedTabVisual>,
    next: Option<u64>,
    from: f32,
    started: Instant,
}

#[derive(Clone, PartialEq)]
pub(super) enum TabSlot {
    Live {
        index: usize,
        amount: f32,
    },
    Leaving {
        tab: Rc<ClosedTabVisual>,
        amount: f32,
    },
}

impl PartialEq for ClosedTabVisual {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

struct PinResize {
    from: Option<Pixels>,
    started: Instant,
}

struct SplitResize {
    from: f32,
    closing: Option<SplitExit>,
    started: Instant,
}

#[derive(Clone, PartialEq)]
pub(super) struct SplitExit {
    pub(super) side: usize,
    pub(super) title: SharedString,
    pub(super) glyph: Option<super::sidebar::TabGlyph>,
}

#[derive(Default)]
pub(super) struct TabLifecycle {
    opening: HashMap<u64, Instant>,
    leaving: Vec<Exit>,
    pin_resizing: HashMap<u64, PinResize>,
    split_resizing: HashMap<u64, SplitResize>,
    focused_pane: Option<(u64, crate::motion::Reveal)>,
}

impl TabLifecycle {
    /// Only slide between panes of the same tab. A newly active tab starts settled.
    pub(super) fn track_pane(&mut self, split: Option<(u64, usize)>, cx: &App) -> bool {
        let Some((id, side)) = split else {
            self.focused_pane = None;
            return false;
        };
        let right = side == 1;
        let now = cx.background_executor().now();
        let mut reveal = self
            .focused_pane
            .filter(|(old, _)| *old == id && crate::motion::enabled())
            .map_or_else(
                || crate::motion::Reveal::settled(right),
                |(_, reveal)| reveal,
            );
        reveal.set(right, now);
        self.focused_pane = Some((id, reveal));
        (reveal.fraction(now) - f32::from(right)).abs() > f32::EPSILON
    }

    pub(super) fn pane_position(&self, id: u64, side: usize, cx: &App) -> f32 {
        self.focused_pane
            .filter(|(active, _)| *active == id)
            .map_or(side as f32, |(_, reveal)| {
                reveal.fraction(cx.background_executor().now())
            })
    }

    pub(super) fn opened(&mut self, id: u64, cx: &App) {
        if crate::motion::enabled() {
            self.opening.insert(id, cx.background_executor().now());
        }
    }

    /// Find the visual neighbor, which may already be closing.
    pub(super) fn next_anchor(&self, next_live: Option<u64>) -> Option<u64> {
        let mut next = next_live;
        while let Some(exit) = self.leaving.iter().find(|exit| exit.next == next) {
            next = Some(exit.tab.id);
        }
        next
    }

    pub(super) fn open_fraction(&self, id: u64, cx: &App) -> f32 {
        let now = cx.background_executor().now();
        self.opening
            .get(&id)
            .map_or(1., |&start| growth(now, start, OPEN))
    }

    pub(super) fn closed(&mut self, tab: ClosedTabVisual, next: Option<u64>, cx: &App) {
        let since = self.opening.remove(&tab.id);
        self.pin_resizing.remove(&tab.id);
        self.split_resizing.remove(&tab.id);
        if !crate::motion::enabled() {
            return;
        }
        let now = cx.background_executor().now();
        let from = since.map_or(1., |started| growth(now, started, OPEN));
        if from <= f32::EPSILON {
            return;
        }
        // If a following tab is also closed, it and the prior exits travel as a group.
        let before = self
            .leaving
            .iter()
            .rposition(|exit| exit.next == Some(tab.id));
        let after = next.and_then(|id| self.leaving.iter().position(|exit| exit.tab.id == id));
        let exit = Exit {
            tab: Rc::new(tab),
            next,
            from,
            started: now,
        };
        self.leaving.insert(
            before
                .map(|at| at + 1)
                .or(after)
                .unwrap_or(self.leaving.len()),
            exit,
        );
    }

    pub(super) fn pin_toggled(&mut self, id: u64, from: Option<Pixels>, cx: &App) {
        if crate::motion::enabled() {
            self.pin_resizing.insert(
                id,
                PinResize {
                    from,
                    started: cx.background_executor().now(),
                },
            );
        }
    }

    pub(super) fn pin_width(
        &self,
        id: u64,
        target: Pixels,
        fallback_from: Pixels,
        cx: &App,
    ) -> Option<Pixels> {
        let resize = self.pin_resizing.get(&id)?;
        let t = growth(cx.background_executor().now(), resize.started, PIN_RESIZE);
        if t >= 1. {
            return None;
        }
        let from = resize.from.unwrap_or(fallback_from);
        Some(from + (target - from) * t)
    }

    pub(super) fn is_pin_resizing(&self, id: u64) -> bool {
        self.pin_resizing.contains_key(&id)
    }

    pub(super) fn has_pin_resizing(&self) -> bool {
        !self.pin_resizing.is_empty()
    }

    /// The pane titles share the row as the second title expands or collapses.
    pub(super) fn split_changed(&mut self, id: u64, closing: Option<SplitExit>, cx: &App) {
        if !crate::motion::enabled() {
            return;
        }
        let splitting = closing.is_none();
        let (from, _) = self.split_visual(id, !splitting, cx);
        self.split_resizing.insert(
            id,
            SplitResize {
                from,
                closing,
                started: cx.background_executor().now(),
            },
        );
    }

    pub(super) fn split_visual(&self, id: u64, split: bool, cx: &App) -> (f32, Option<SplitExit>) {
        let target = f32::from(u8::from(split));
        if let Some(animation) = self.split_resizing.get(&id) {
            let t = growth(
                cx.background_executor().now(),
                animation.started,
                SPLIT_RESIZE,
            );
            if t < 1. {
                return (
                    animation.from + (target - animation.from) * t,
                    animation.closing.clone(),
                );
            }
        }
        (target, None)
    }

    pub(super) fn finish_opening(&mut self) {
        self.opening.clear();
    }

    pub(super) fn is_opening(&self, id: u64) -> bool {
        self.opening.contains_key(&id)
    }

    pub(super) fn tick(&mut self, cx: &App) -> bool {
        if !crate::motion::enabled() {
            self.opening.clear();
            self.leaving.clear();
            self.pin_resizing.clear();
            self.split_resizing.clear();
            return false;
        }
        let now = cx.background_executor().now();
        self.opening
            .retain(|_, started| now.saturating_duration_since(*started) < OPEN);
        self.pin_resizing
            .retain(|_, resize| now.saturating_duration_since(resize.started) < PIN_RESIZE);
        self.split_resizing
            .retain(|_, resize| now.saturating_duration_since(resize.started) < SPLIT_RESIZE);
        // Retarget links before removing an exit that a newer exit still precedes.
        for i in 0..self.leaving.len() {
            if now.saturating_duration_since(self.leaving[i].started) >= CLOSE {
                let id = self.leaving[i].tab.id;
                let next = self.leaving[i].next;
                for exit in &mut self.leaving {
                    if exit.next == Some(id) {
                        exit.next = next;
                    }
                }
            }
        }
        self.leaving
            .retain(|exit| now.saturating_duration_since(exit.started) < CLOSE);
        !self.opening.is_empty()
            || !self.leaving.is_empty()
            || !self.pin_resizing.is_empty()
            || !self.split_resizing.is_empty()
    }

    pub(super) fn slots(&self, ids: impl ExactSizeIterator<Item = u64>, cx: &App) -> Vec<TabSlot> {
        let now = cx.background_executor().now();
        let mut rows = Vec::with_capacity(ids.len() + self.leaving.len());
        if self.leaving.is_empty() {
            rows.extend(ids.enumerate().map(|(index, id)| {
                TabSlot::Live {
                    index,
                    amount: self
                        .opening
                        .get(&id)
                        .map_or(1., |&started| growth(now, started, OPEN)),
                }
            }));
            return rows;
        }
        let live: Vec<_> = ids.collect();
        let alive: std::collections::HashSet<_> = live.iter().copied().collect();
        let exits: HashMap<_, _> = self
            .leaving
            .iter()
            .map(|exit| (exit.tab.id, exit.next))
            .collect();
        let mut before: HashMap<Option<u64>, Vec<&Exit>> = HashMap::new();
        for exit in &self.leaving {
            let mut next = exit.next;
            while let Some(following) = next.and_then(|id| exits.get(&id)) {
                next = *following;
            }
            before
                .entry(next.filter(|id| alive.contains(id)))
                .or_default()
                .push(exit);
        }
        let append = |rows: &mut Vec<TabSlot>, exits: Vec<&Exit>| {
            rows.extend(exits.into_iter().map(|exit| TabSlot::Leaving {
                tab: Rc::clone(&exit.tab),
                amount: exit.from * (1. - growth(now, exit.started, CLOSE)),
            }));
        };
        for (index, id) in live.into_iter().enumerate() {
            if let Some(exits) = before.remove(&Some(id)) {
                append(&mut rows, exits);
            }
            rows.push(TabSlot::Live {
                index,
                amount: self
                    .opening
                    .get(&id)
                    .map_or(1., |&started| growth(now, started, OPEN)),
            });
        }
        if let Some(exits) = before.remove(&None) {
            append(&mut rows, exits);
        }
        rows
    }
}

fn growth(now: Instant, started: Instant, duration: Duration) -> f32 {
    crate::motion::ease_out_soft(crate::motion::progress(
        now.saturating_duration_since(started),
        duration,
    ))
}

impl ClosedTabVisual {
    pub(super) fn render(&self, horizontal: bool) -> gpui::Div {
        let height = match (horizontal, self.split, self.pinned) {
            (true, _, _) => theme::h_row(),
            (false, true, _) => theme::h_row_side() + theme::s_8(),
            (false, false, true) => theme::h_row_tight().min(theme::h_row_side()),
            (false, false, false) => theme::h_row_side(),
        };
        div()
            .debug_selector(|| "tab-exit-visual".to_owned())
            .w_full()
            .h(height)
            .flex()
            .items_center()
            .gap(theme::s_8())
            .px(theme::s_8())
            .rounded(theme::r_8())
            .when(self.active, |d| d.bg(theme::active_tab_fill()))
            .child(if self.icon == Icon::Trash {
                crate::media::stock_recycle_bin_icon(theme::icon()).map_or_else(
                    || {
                        svg()
                            .path(self.icon.path())
                            .size(theme::icon())
                            .flex_none()
                            .text_color(theme::text_muted())
                            .into_any_element()
                    },
                    |image| crate::media::icon_element(image, theme::icon()),
                )
            } else {
                crate::assets::tinted(self.icon, theme::icon(), theme::text_muted())
            })
            .child(
                div()
                    .truncate()
                    .text_color(theme::text_muted())
                    .child(self.title.clone()),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, px};

    #[gpui::test]
    fn consecutive_exits_keep_their_order_when_an_anchor_expires(cx: &mut TestAppContext) {
        let mut lifecycle = TabLifecycle::default();
        let visual = |id| ClosedTabVisual {
            id,
            title: SharedString::default(),
            icon: Icon::Folder,
            active: false,
            width: None,
            split: false,
            rail_split: None,
            pinned: false,
        };
        let order = |lifecycle: &TabLifecycle, cx: &App| {
            lifecycle
                .slots([4, 5].into_iter(), cx)
                .into_iter()
                .map(|slot| match slot {
                    TabSlot::Live { index, .. } => [4, 5][index],
                    TabSlot::Leaving { tab, .. } => tab.id,
                })
                .collect::<Vec<_>>()
        };
        cx.update(|cx| {
            crate::motion::force_for_test(true);
            lifecycle.closed(visual(3), Some(4), cx);
        });
        cx.executor().advance_clock(Duration::from_millis(25));
        cx.update(|cx| {
            lifecycle.closed(visual(2), lifecycle.next_anchor(Some(4)), cx);
            assert_eq!(order(&lifecycle, cx), [2, 3, 4, 5]);
        });
        cx.executor()
            .advance_clock(CLOSE.saturating_sub(Duration::from_millis(20)));
        cx.update(|cx| {
            assert!(lifecycle.tick(cx));
            assert_eq!(order(&lifecycle, cx), [2, 4, 5]);
            crate::motion::force_for_test(false);
            assert!(!lifecycle.tick(cx));
            assert_eq!(order(&lifecycle, cx), [4, 5]);
        });
    }

    #[gpui::test]
    fn pin_and_unpin_animate_horizontal_tab_width(cx: &mut TestAppContext) {
        let mut lifecycle = TabLifecycle::default();
        cx.update(|cx| {
            crate::motion::force_for_test(true);
            lifecycle.pin_toggled(7, Some(px(132.)), cx);
            assert!(lifecycle.is_pin_resizing(7));
            assert!(lifecycle.tick(cx));
            let start = lifecycle.pin_width(7, px(200.), px(132.), cx).unwrap();
            assert!((start - px(132.)).abs() < px(0.5), "start={start:?}");
        });
        cx.executor().advance_clock(Duration::from_millis(100));
        cx.update(|cx| {
            assert!(lifecycle.tick(cx));
            let mid = lifecycle.pin_width(7, px(200.), px(132.), cx).unwrap();
            assert!(
                mid > px(132.) && mid < px(200.),
                "width should ease smoothly between pinned and unpinned: {mid:?}"
            );
        });
        cx.executor().advance_clock(Duration::from_millis(150));
        cx.update(|cx| {
            assert!(!lifecycle.tick(cx));
            assert!(!lifecycle.is_pin_resizing(7));
            assert!(lifecycle.pin_width(7, px(200.), px(132.), cx).is_none());
        });
    }
}
