//! Dual pane: splitting a tab and merging two, the panes' layout, and drawing the area under the
//! title row with the divider between the panes and their shared preview.

use std::path::{Path, PathBuf};
use std::time::Instant;

use gpui::{
    AnyElement, Context, MouseDownEvent, MouseMoveEvent, Pixels, SharedString, Window, div,
    prelude::*, px,
};
use rust_i18n::t;

use super::{DraggedTab, Tab, Workspace};
use crate::a11y::A11yExt as _;
use crate::explorer::PaneInfo;
use crate::keynav::KeyStop as _;
use crate::splitter::{DragEnd, Splitter};
use crate::theme;

#[derive(Default)]
pub(super) struct SideMotion {
    cue: crate::motion::Cue,
    // Remember the last painted position, even halfway through another switch.
    painted: std::cell::Cell<Option<(Pixels, Pixels)>>,
    from: Option<(Pixels, Pixels)>,
    opening: bool,
    widths: std::cell::RefCell<Vec<SideWidth>>,
}

// Track natural widths by tab position, never by path: duplicates are valid
// and navigating in place is exactly when a path changes.
struct SideWidth {
    index: usize,
    from: Pixels,
    target: Pixels,
    started: Instant,
}

impl SideWidth {
    fn sample(&mut self, target: Pixels, now: Instant) -> Pixels {
        let mut width = self.target;
        if self.from != self.target {
            let t = crate::motion::progress(
                now.saturating_duration_since(self.started),
                std::time::Duration::from_millis(190),
            );
            if t < 1. {
                width = self.from + (self.target - self.from) * crate::motion::ease_out_soft(t);
            } else {
                self.from = self.target;
            }
        }
        if target != self.target {
            self.from = width;
            self.target = target;
            self.started = now;
        }
        width
    }
}

impl SideMotion {
    pub(super) fn remove(&mut self, index: usize) {
        self.widths.get_mut().retain_mut(|item| {
            if item.index == index {
                return false;
            }
            if item.index > index {
                item.index -= 1;
            }
            true
        });
    }

    fn labels(
        &self,
        active: usize,
        count: usize,
        width: Pixels,
        window: &Window,
        mut label: impl FnMut(usize) -> SideLabel,
    ) -> Vec<SideLabel> {
        let mut widths = self.widths.borrow_mut();
        if !crate::motion::enabled() {
            widths.clear();
            return visible_labels(active, count, width, label);
        }
        let now = Instant::now();
        let labels = visible_labels(active, count, width, |index| {
            let mut item = label(index);
            let slot = match widths.binary_search_by_key(&index, |w| w.index) {
                Ok(i) => i,
                Err(i) => {
                    widths.insert(
                        i,
                        SideWidth {
                            index,
                            from: item.width,
                            target: item.width,
                            started: now,
                        },
                    );
                    i
                }
            };
            let current = widths[slot].sample(item.width, now);
            if current != item.width {
                window.request_animation_frame();
                item.width = current;
            }
            item
        });
        // Only retain what was actually drawn, including the active tab.
        let start = labels[0].index;
        widths.retain(|w| (start..start + labels.len()).contains(&w.index));
        labels
    }

    pub(super) fn insert_after(&mut self, previous: usize) {
        for item in self.widths.get_mut() {
            if item.index > previous {
                item.index += 1;
            }
        }
    }

    pub(super) fn start(&mut self, opening: bool) {
        self.opening = opening;
        self.from = self.painted.get();
        self.cue.fire();
    }

    fn highlight(&self, target: (Pixels, Pixels), t: f32) -> (Pixels, Pixels) {
        let (x, w) = self.from.unwrap_or(target);
        let frame = (x + (target.0 - x) * t, w + (target.1 - w) * t);
        self.painted.set(Some(frame));
        frame
    }
}

struct PillStrip<'a> {
    pane: Option<usize>,
    active: usize,
    count: usize,
    labels: Vec<SideLabel>,
    motion: &'a SideMotion,
}

struct SideLabel {
    tip: String,
    index: usize,
    title: SharedString,
    width: Pixels,
}

impl SideLabel {
    fn new(index: usize, path: &Path, closable: bool, window: &Window) -> Self {
        let title: SharedString = path
            .file_name()
            .map_or_else(
                || path.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            )
            .into();
        Self::measure(index, title, path.display().to_string(), closable, window)
    }

    fn measure(
        index: usize,
        title: SharedString,
        tip: String,
        closable: bool,
        window: &Window,
    ) -> Self {
        let run = gpui::TextRun {
            len: title.len(),
            font: theme::ui_font_at(gpui::FontWeight::NORMAL),
            color: gpui::Hsla::default(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let text = window
            .text_system()
            .shape_line(title.clone(), theme::fs_13(), &[run], None)
            .width
            .ceil();
        let width = if closable {
            (text + theme::s_12() + theme::s_6() * 2. + theme::s_20())
                .clamp(theme::scaled_px(76.), theme::scaled_px(192.))
        } else {
            (text + theme::s_12() * 2.).clamp(theme::scaled_px(56.), theme::scaled_px(172.))
        };
        Self {
            tip,
            index,
            title,
            width,
        }
    }
}

// Measure outwards from the active item. Only shape labels that can fit and the
// next candidate on each side. Reclaim an arrow's space when reaching an end.
fn visible_labels(
    active: usize,
    count: usize,
    width: Pixels,
    mut label: impl FnMut(usize) -> SideLabel,
) -> Vec<SideLabel> {
    let button = theme::h_ctl_xs() + theme::s_2();
    let available = width - theme::s_8() - button;
    let room = |lo: usize, hi: usize| {
        let left = if lo > 0 { button } else { px(0.) };
        let right = if hi + 1 < count { button } else { px(0.) };
        (available - left - right).max(px(0.))
    };
    let mut lo = active;
    let mut hi = active;
    let mut current = label(active);
    current.width = current.width.min(room(lo, hi));
    let mut used = current.width;
    let mut labels = vec![current];
    let (mut left, mut right) = (lo > 0, hi + 1 < count);
    while left || right {
        let before = left && (!right || active - lo <= hi - active);
        let index = if before { lo - 1 } else { hi + 1 };
        let next = label(index);
        let total = used + theme::s_2() + next.width;
        if total > room(lo.min(index), hi.max(index)) {
            if before {
                left = false;
            } else {
                right = false;
            }
            continue;
        }
        used = total;
        labels.push(next);
        if before {
            lo = index;
            left = lo > 0;
        } else {
            hi = index;
            right = hi + 1 < count;
        }
    }
    labels.sort_unstable_by_key(|l| l.index);
    labels
}

/// Minimum width of each side in dual pane.
fn pane_min() -> gpui::Pixels {
    crate::theme::scaled_px(420.)
}

impl Workspace {
    pub(super) fn toggle_split_at(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tabs.get(ix) else {
            return;
        };
        if tab.is_split() {
            self.unsplit(ix, window, cx);
            return;
        }
        let view = tab.view().read(cx);
        if view.page().is_none()
            && let Some(path) = view.display_path()
        {
            self.split(ix, path.to_path_buf(), window, cx);
        }
    }
    fn can_split_tab(&self, ix: usize) -> bool {
        self.tabs.get(ix).is_some_and(|tab| !tab.is_split())
    }

    fn can_merge_tabs(&self, from: usize, into: usize) -> bool {
        from != into
            && [from, into]
                .into_iter()
                .all(|ix| self.can_split_tab(ix) && self.tabs[ix].workspace.is_none())
    }

    /// Splits a tab into two panes, opening `path` on the right as the active side.
    pub(crate) fn split(
        &mut self,
        tab_ix: usize,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_split_tab(tab_ix) {
            return;
        }
        let pane = self.make_pane(path, None, Instant::now(), window, cx);
        self.split_exit = None;
        self.split_cue.0 = Some(pane.view.entity_id());
        self.split_cue.1.fire();
        self.tab_lifecycle
            .split_changed(self.tabs[tab_ix].id, None, cx);
        let tab = &mut self.tabs[tab_ix];
        tab.panes.push(pane);
        tab.active_pane = 1;
        tab.ratio = 0.5;
        self.active = tab_ix;
        self.focus_active(window, cx);
        cx.notify();
    }

    /// Retract the inactive side. The survivor stays in its original slot while
    /// the closing pane, caption and tab label collapse together.
    pub(super) fn unsplit(&mut self, tab_ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.tabs.get(tab_ix).filter(|tab| tab.is_split()) {
            self.close_pane(tab_ix, 1 - tab.active_pane, window, cx);
        }
    }

    /// Drops tab `from` on the right half of the content area: merges it with tab `into` as a split, `from` on the right.
    /// A pinned `from` keeps its pin: the merged tab is pinned too, in the place `from` had, so
    /// closing a side later doesn't leave the pinned folder behind as an ordinary tab (#1300).
    pub(crate) fn merge_tabs(
        &mut self,
        from: usize,
        into: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_merge_tabs(from, into) {
            return;
        }
        let moved = self.tabs.remove(from);
        let mut into = if from < into { into - 1 } else { into };
        self.split_exit = None;
        self.tabs[into].synced = false;
        self.tab_lifecycle
            .split_changed(self.tabs[into].id, None, cx);
        let tab = &mut self.tabs[into];
        let carries_pin = moved.pinned && !tab.pinned;
        tab.pinned |= moved.pinned;
        tab.panes.extend(moved.panes);
        tab.active_pane = 1;
        tab.ratio = 0.5;
        if carries_pin {
            // The removed pin was in the pinned prefix. Return the merged tab to its slot.
            let merged = self.tabs.remove(into);
            self.tabs.insert(from, merged);
            into = from;
        }
        self.active = into;
        self.sync_locks(cx);
        self.focus_active(window, cx);
        cx.notify();
    }

    /// Before paint, gives each pane its layout info (split, active, the other side's folder).
    pub(super) fn sync_panes(
        &mut self,
        overlay_open: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let tab = &self.tabs[self.active];
        let gestures_blocked = overlay_open
            || tab
                .panes
                .iter()
                .any(|pane| pane.view.read(cx).gesture_input_blocked(window, cx));
        let split = tab.is_split();
        let has_archive = tab
            .panes
            .iter()
            .any(|pane| self.archive_tab(pane.view.entity_id()).is_some());
        // Split view shows one preview at the tab's right edge, following the active side.
        let active = tab.view().read(cx);
        let preview_factor = active
            .preview_motion
            .factor_at(cx.background_executor().now(), active.display.preview_pane);
        let shared = if split
            && !self.home_open()
            && !has_archive
            && (active.display.preview_pane || active.preview_motion.is_closing())
        {
            let mins = [0, 1].map(|i| tab.panes[i].view.read(cx).bare_list_width());
            crate::explorer::shared_preview(
                self.last_viewport_width,
                self.panes_width_hint(cx),
                tab.ratio,
                mins,
                crate::prefs::preview_width(),
            )
        } else {
            None
        };
        let shared = shared.filter(|_| active.display.preview_pane || preview_factor > 0.);
        let reserve = shared.map_or(px(0.), |s| s.reserve() * preview_factor);
        let home = |i: usize| {
            self.pages
                .homes
                .iter()
                .any(|p| p.owner.view == tab.panes[i].view.entity_id())
        };
        let paths: Vec<Option<PathBuf>> = tab
            .panes
            .iter()
            .map(|p| {
                self.archive_tab(p.view.entity_id())
                    .is_none()
                    .then(|| p.view.read(cx).current_path().map(Path::to_path_buf))
                    .flatten()
            })
            .collect();
        let last = tab.panes.len() - 1;
        let toolbar_at_top = split || !self.page_shown() || self.layout_editor.is_some();
        let exit_share = if split {
            0.
        } else {
            self.active_split_exit(tab.id, cx).map_or(0., |(exit, t)| {
                exit.start_ratio * (1. - crate::motion::ease_out_soft(t))
            })
        };
        for (i, pane) in tab.panes.iter().enumerate() {
            let info = PaneInfo {
                layout_edit: self
                    .layout_editor
                    .as_ref()
                    .map(|ed| ed.toolbar(cx.entity().downgrade(), i)),
                gestures_blocked,
                toolbar_at_top,
                split,
                active: i == tab.active_pane,
                peer: if split && !home(1 - i.min(1)) {
                    paths[1 - i.min(1)].clone()
                } else {
                    None
                },
                synced: split && !has_archive && tab.synced && !tab.pinned,
                comparing: split && !has_archive && tab.compare.is_some(),
                pair_toggles: split && i == last,
                share: match (split, i) {
                    (false, _) => (1. - exit_share).max(0.1),
                    (true, 0) => tab.ratio,
                    (true, _) => 1. - tab.ratio,
                },
                reserve,
                trailing: shared.is_some() && i == last,
                preview_host: shared.filter(|_| i == tab.active_pane),
                exiting_split: false,
            };
            pane.view.update(cx, |e, cx| e.set_pane_info(info, cx));
        }
        self.shared_preview = shared;
    }

    /// The divider between the panes moved: they share what the tab's preview leaves at that
    /// ratio, each keeping at least `pane_min()` so the top bar and columns don't get crushed.
    fn drag_pane_gutter(&mut self, x: gpui::Pixels, window: &Window, cx: &mut Context<Self>) {
        let reserve = self
            .shared_preview
            .map_or(px(0.), crate::explorer::SharedPreview::reserve);
        let sidebar = self.visible_sidebar_width(cx);
        let width = window.viewport_size().width - sidebar - reserve;
        let ratio = (x - sidebar) / width;
        let min = (pane_min() / width).min(0.5);
        self.tabs[self.active].ratio = ratio.clamp(min, 1. - min);
        cx.notify();
    }

    /// The tab's panes stay mounted in the same place for either caption layout.
    pub(super) fn render_panes(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(self.render_pane_area(window, cx))
            .into_any_element()
    }

    pub(super) fn active_split_exit(
        &self,
        tab_id: u64,
        cx: &gpui::App,
    ) -> Option<(&super::SplitExitTransition, f32)> {
        if !crate::motion::enabled() || self.tabs[self.active].is_split() {
            return None;
        }
        let exit = self.split_exit.as_ref()?;
        if exit.tab_id != tab_id || exit.horizontal != self.tabs_horizontal(cx) {
            return None;
        }
        let elapsed = cx
            .background_executor()
            .now()
            .saturating_duration_since(exit.started);
        let t = crate::motion::progress(elapsed, super::SPLIT_EXIT);
        (t < 1.).then_some((exit, t))
    }

    #[expect(
        clippy::too_many_lines,
        reason = "renders single, split, or split-exit ghost panes with splitter handle"
    )]
    fn render_pane_area(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let tab = &self.tabs[self.active];
        if !tab.is_split() {
            if let Some((exit, t)) = self.active_split_exit(tab.id, cx) {
                window.request_animation_frame();
                let eased = crate::motion::ease_out_soft(t);
                let remain = (1. - eased).max(0.);
                let fade = (1. - crate::motion::ease_out_soft((t * 1.15).min(1.))).max(0.);
                let slide = px(crate::motion::SLIDE_LG * crate::motion::ease_in(t));
                let closing_full_w = (self.panes_width_hint(cx) * exit.start_ratio).max(px(1.));
                let closing_visible_w = closing_full_w * remain;
                let ghost_content = if let Some(view) = &exit.view {
                    view.clone().into_any_element()
                } else {
                    div()
                        .size_full()
                        .mr(theme::paper_gap())
                        .mb(theme::paper_gap())
                        .rounded(theme::r_paper())
                        .bg(theme::paper())
                        .into_any_element()
                };
                let ghost_inner = div()
                    .relative()
                    .w(closing_full_w)
                    .h_full()
                    .flex_none()
                    .left(if exit.side == 0 { -slide } else { slide })
                    .child(ghost_content);
                let ghost_slot = div()
                    .id(("split-pane-exit", exit.serial))
                    .debug_selector(|| "split-pane-exit".to_owned())
                    .w(closing_visible_w)
                    .h_full()
                    .flex_none()
                    .overflow_hidden()
                    .flex()
                    .when(exit.side == 0, gpui::Styled::justify_end)
                    .opacity(fade)
                    .child(crate::motion::inert(ghost_inner));
                let surviving_slot = div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(tab.panes[0].view.clone());
                let row = div().relative().flex().flex_1().min_h_0().w_full();
                return if exit.side == 0 {
                    row.child(ghost_slot).child(surviving_slot)
                } else {
                    row.child(surviving_slot).child(ghost_slot)
                }
                .into_any_element();
            }
            if !tab.panes[0].group.empty() {
                return self.render_split_pane(tab, 0, self.panes_width_hint(cx), window, cx);
            }
            return div()
                .flex_1()
                .min_h_0()
                .w_full()
                .child(tab.panes[0].view.clone())
                .into_any_element();
        }
        // Zero-width divider; the hit area extends left into the gap between the two papers,
        // centered on it.
        let gap = theme::paper_gap();
        let hit = div()
            .absolute()
            .top_0()
            .bottom(gap)
            .left(-gap / 2. - theme::s_6())
            .w(theme::s_12())
            .flex()
            .items_center()
            .justify_center();
        let pill = div()
            .w(crate::theme::scaled_px(3.))
            .h(theme::s_32() + theme::s_8())
            .rounded(theme::R_FULL)
            .bg(theme::line_strong());
        let handle = Splitter::new("pane-gutter", gpui::CursorStyle::ResizeColumn)
            .round(true)
            .dragging(self.dividers.panes)
            .on_start(cx.listener(|this, _: &MouseDownEvent, _, cx| {
                this.dividers.panes = true;
                cx.notify();
            }))
            // Double click resets to 50/50.
            .on_double_click(cx.listener(|this, _: &MouseDownEvent, _, cx| {
                this.tabs[this.active].ratio = 0.5;
                cx.notify();
            }))
            .on_drag(cx.listener(|this, e: &MouseMoveEvent, window, cx| {
                this.drag_pane_gutter(e.position.x, window, cx);
            }))
            .on_end(cx.listener(|this, _: &DragEnd, _, cx| {
                if std::mem::take(&mut this.dividers.panes) {
                    cx.notify();
                }
            }))
            .render(hit, pill);
        let gutter = div().relative().w(px(0.)).h_full().child(handle);
        // The divider's ratio applies to what the shared preview leaves. The right pane's box runs
        // on under the preview, and the preview sits on top of it.
        let preview_factor = {
            let active = tab.view().read(cx);
            active
                .preview_motion
                .factor_at(cx.background_executor().now(), active.display.preview_pane)
        };
        let reserve = self
            .shared_preview
            .map_or(px(0.), |s| s.reserve() * preview_factor);
        let shared = self.shared_preview.and_then(|shared| {
            let host = tab.view().clone();
            let preview = host.update(cx, |e, cx| e.render_shared_preview(window, cx))?;
            Some(
                div()
                    .absolute()
                    .top_0()
                    .bottom(gap)
                    .right(gap)
                    .w(shared.width * preview_factor)
                    .child(preview),
            )
        });
        div()
            .relative()
            .flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(
                div()
                    .h_full()
                    .w((self.panes_width_hint(cx) - reserve) * tab.ratio)
                    .flex_none()
                    .child(self.render_split_pane(
                        tab,
                        0,
                        (self.panes_width_hint(cx) - reserve) * tab.ratio,
                        window,
                        cx,
                    )),
            )
            .child(gutter)
            .child(self.render_split_right(
                tab,
                window,
                (self.panes_width_hint(cx) - reserve) * (1. - tab.ratio),
                cx,
            ))
            .children(shared)
            .into_any_element()
    }

    /// The right pane of a split tab. Just split, it slides in from the right as it fades in,
    /// already laid out (the left pane has its new width at once) and taking clicks.
    fn render_split_right(
        &self,
        tab: &Tab,
        window: &Window,
        width: gpui::Pixels,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let right = &tab.panes[1].view;
        let pane = div()
            .h_full()
            .flex_1()
            .min_w_0()
            .child(self.render_split_pane(tab, 1, width, window, cx));
        if self.split_cue.0 == Some(right.entity_id()) {
            let ease = crate::motion::ease_out;
            self.split_cue
                .1
                .slide(pane, window, ease, crate::motion::SLIDE_LG, 0.)
        } else {
            pane
        }
    }

    fn render_split_pane(
        &self,
        tab: &Tab,
        side: usize,
        width: gpui::Pixels,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let body = self.render_side_body(tab, side, width, cx);
        if tab.workspace.is_some() {
            return body;
        }
        let pane = &tab.panes[side];
        let Some(folder) = pane.view.read(cx).display_path() else {
            return body;
        };
        if self.page_icon(pane.view.entity_id()).is_some()
            || self.archive_tab(pane.view.entity_id()).is_some()
        {
            return body;
        }
        let group = &pane.group;
        let active = group.before.len();
        let count = active + 1 + group.after.len();
        let path_at = |i: usize| -> &Path {
            match i.cmp(&active) {
                std::cmp::Ordering::Less => &group.before[i],
                std::cmp::Ordering::Equal => folder,
                std::cmp::Ordering::Greater => &group.after[i - active - 1],
            }
        };
        let labels = pane.side_motion.labels(active, count, width, window, |i| {
            SideLabel::new(i, path_at(i), count > 1, window)
        });
        let strip = Self::pill_strip(
            PillStrip {
                pane: Some(side),
                active,
                count,
                labels,
                motion: &pane.side_motion,
            },
            window,
            cx,
        );
        div()
            .size_full()
            .flex()
            .flex_col()
            .min_w_0()
            .child(strip)
            .child(div().flex_1().min_h_0().w_full().child(body))
            .into_any_element()
    }

    pub(super) fn workspace_pills(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let tab = &self.tabs[self.active];
        let Some(group) = &tab.workspace else {
            return div().into_any_element();
        };
        let active = group.state.active;
        let count = group.state.tabs.len();
        let motion = &group.motion;
        let width = self.panes_width_hint(cx) - theme::h_ctl_md() - theme::s_8();
        let pages = self.pane_pages(tab);
        let labels = motion.labels(active, count, width, window, |i| {
            let (title, tip) = if i == active {
                let title = tab
                    .panes
                    .iter()
                    .zip(&pages)
                    .map(|(pane, page)| {
                        page.as_ref().map_or_else(
                            || pane.view.read(cx).tab_title().to_string(),
                            |(name, _)| name.clone(),
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("  |  ");
                let tip = Self::tip_of(tab, &pages, cx).unwrap_or_else(|| title.clone());
                (title, tip)
            } else {
                let paths = &group.state.tabs[i].panes;
                let title = paths
                    .iter()
                    .map(|path| {
                        path.file_name()
                            .unwrap_or(path.as_os_str())
                            .to_string_lossy()
                    })
                    .collect::<Vec<_>>()
                    .join("  |  ");
                let tip = paths
                    .iter()
                    .map(|path| path.to_string_lossy())
                    .collect::<Vec<_>>()
                    .join("\n");
                (title, tip)
            };
            SideLabel::measure(i, title.into(), tip, count > 1, window)
        });
        let pills = Self::pill_strip(
            PillStrip {
                pane: None,
                active,
                count,
                labels,
                motion,
            },
            window,
            cx,
        );
        let split = tab.is_split();
        let label = if split {
            t!("ctx.split_off")
        } else {
            t!("ctx.split_on")
        }
        .into_owned();
        let toggle = crate::components::IconButton::new(
            "workspace-split",
            crate::assets::Icon::Split,
            label.clone(),
        )
        .selector("workspace-split".to_owned())
        .key_stop()
        .tooltip(crate::workspace::tooltip(label))
        .size(crate::components::IconButtonSize::Medium)
        .icon_color(if split {
            theme::signal()
        } else {
            theme::text_subtle()
        })
        .on_click(
            cx.listener(|ws, _: &gpui::ClickEvent, w, cx| ws.toggle_split_at(ws.active, w, cx)),
        );
        div()
            .w_full()
            .flex_none()
            .flex()
            .items_center()
            .pr(theme::s_4())
            .child(div().min_w_0().flex_1().child(pills))
            .child(toggle)
            .into_any_element()
    }

    fn choose_pill(
        &mut self,
        pane: Option<usize>,
        index: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(side) = pane {
            self.side_select(side, index, false, window, cx);
        } else {
            self.select_workspace_page(index, false, window, cx);
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one row and its inline GPUI event handlers"
    )]
    fn pill_strip(strip: PillStrip<'_>, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let PillStrip {
            pane,
            active,
            count,
            labels,
            motion,
        } = strip;
        let side = pane.unwrap_or(2);
        let start = labels.first().map_or(active, |l| l.index);
        let end = start + labels.len();
        let progress = motion.cue.progress().map_or(1., |t| {
            window.request_animation_frame();
            crate::motion::ease_out(t)
        });
        let mut x = theme::s_4();
        if start > 0 {
            x += theme::h_ctl_xs() + theme::s_2();
        }
        for label in &labels[..active - start] {
            x += label.width + theme::s_2();
        }
        let active_width = labels[active - start].width;
        let active_width = if motion.opening {
            active_width * (0.65 + 0.35 * progress)
        } else {
            active_width
        };
        let (left, highlight_width) = motion.highlight((x, active_width), progress);
        let height = theme::h_ctl_md();
        let mut strip = div()
            .relative()
            .flex()
            .items_center()
            .gap(theme::s_2())
            .w_full()
            .min_w_0()
            .flex_none()
            .h(height + theme::s_4())
            .px(theme::s_4())
            .overflow_hidden()
            .debug_selector(move || {
                pane.map_or_else(
                    || "workspace-pills".to_owned(),
                    |_| format!("pane-tabs-{side}"),
                )
            })
            .child(
                div()
                    .absolute()
                    .top(theme::s_2())
                    .left(left)
                    .w(highlight_width)
                    .h(height)
                    .rounded(height / 2.)
                    .bg(theme::signal_wash())
                    .debug_selector(move || format!("side-highlight-{side}")),
            );
        let arrow = |icon, label: String, to: Option<usize>| {
            crate::components::IconButton::new(
                (
                    if to.is_none() {
                        "side-add"
                    } else if to == Some(active.saturating_sub(1)) {
                        "side-prev"
                    } else {
                        "side-next"
                    },
                    side,
                ),
                icon,
                label,
            )
            .size(crate::components::IconButtonSize::Compact)
            .selector(if pane.is_none() && to.is_none() {
                "workspace-add".to_string()
            } else {
                format!("pill-nav-{side}-{to:?}")
            })
            .on_click(cx.listener(move |ws, _: &gpui::ClickEvent, window, cx| {
                ws.choose_pill(pane, to, window, cx);
            }))
            .into_div()
            .key_stop()
        };
        if start > 0 {
            strip = strip.child(arrow(
                crate::assets::Icon::ArrowLeft,
                t!("sidebar.tabs").into_owned(),
                Some(active - 1),
            ));
        }
        for SideLabel {
            index: i,
            tip,
            title,
            width,
        } in labels
        {
            let selected = active == i;
            let opening = selected && motion.opening;
            let w = if selected { active_width } else { width };
            strip = strip.child(
                div()
                    .id((if side == 0 { "side-left" } else { "side-right" }, i))
                    .key_stop()
                    .debug_selector(move || {
                        pane.map_or_else(
                            || format!("workspace-pill-{i}"),
                            |_| format!("side-tab-{side}-{i}"),
                        )
                    })
                    .a11y(gpui::Role::Tab, title.clone())
                    .aria_selected(selected)
                    .cursor_pointer()
                    .w(w)
                    .flex_none()
                    .min_w_0()
                    .h(height)
                    .flex()
                    .items_center()
                    .justify_center()
                    .overflow_hidden()
                    .pl(theme::s_12())
                    .pr(if count > 1 {
                        theme::s_6()
                    } else {
                        theme::s_12()
                    })
                    .gap(theme::s_6())
                    .rounded(height / 2.)
                    .text_size(theme::fs_13())
                    .text_color(if selected {
                        theme::text()
                    } else {
                        theme::text_subtle()
                    })
                    .when(!selected, |d| d.hover(|s| s.bg(theme::wash())))
                    .when(opening, |d| d.opacity(progress))
                    .tooltip(crate::workspace::tooltip(tip))
                    .child(div().min_w_0().truncate().child(title))
                    .when(count > 1, |d| d.child(Self::side_close_button(pane, i, cx)))
                    .on_click(cx.listener(move |ws, _: &gpui::ClickEvent, w, cx| {
                        ws.choose_pill(pane, Some(i), w, cx);
                    })),
            );
        }
        if end < count {
            strip = strip.child(arrow(
                crate::assets::Icon::ArrowRight,
                t!("sidebar.tabs").into_owned(),
                Some(active + 1),
            ));
        }
        strip = strip.child(arrow(
            crate::assets::Icon::Plus,
            t!("sidebar.new_tab").into_owned(),
            None,
        ));
        strip.into_any_element()
    }

    fn side_close_button(
        pane: Option<usize>,
        index: usize,
        cx: &Context<Self>,
    ) -> crate::components::IconButton {
        let side = pane.unwrap_or(2);
        let label = t!("sidebar.close_tab").into_owned();
        crate::components::IconButton::new(
            (
                if side == 0 {
                    "side-left-close"
                } else {
                    "side-right-close"
                },
                index,
            ),
            crate::assets::Icon::Close,
            label.clone(),
        )
        .size(crate::components::IconButtonSize::Small)
        .selector(pane.map_or_else(
            || format!("workspace-close-{index}"),
            |_| format!("side-close-{side}-{index}"),
        ))
        .icon_color(theme::text_subtle())
        .tooltip(crate::workspace::tooltip(label))
        .key_stop()
        .on_click(cx.listener(move |ws, _: &gpui::ClickEvent, w, cx| {
            cx.stop_propagation();
            if pane.is_none() {
                ws.select_workspace_page(Some(index), true, w, cx);
                return;
            }
            let Some(pane) = ws.tabs[ws.active].panes.get_mut(side) else {
                return;
            };
            let at = pane.group.before.len();
            if index == at {
                ws.side_select(side, None, true, w, cx);
                return;
            }
            // A background tab only owns a path. Removing it must not move focus,
            // interrupt a listing or reset the visible folder's navigation history.
            if index < at {
                pane.group.before.remove(index);
            } else if index - at <= pane.group.after.len() {
                pane.group.after.remove(index - at - 1);
            } else {
                return;
            }
            pane.side_motion.remove(index);
            pane.side_motion.start(false);
            cx.notify();
        }))
    }

    /// Only the visible tab on either side owns a directory service and a watcher.
    pub(crate) fn side_select(
        &mut self,
        side: usize,
        index: Option<usize>,
        close: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tabs[self.active].workspace.is_some() {
            self.select_workspace_page(index, close, window, cx);
            return;
        }
        let Some(pane) = self.tabs[self.active].panes.get(side) else {
            return;
        };
        let view = pane.view.read(cx);
        let owner = pane.view.entity_id();
        // Closing consumes a neighbour without retaining the current location. A
        // special page may have no path and must be released with its owning pane.
        let current = match view.display_path() {
            Some(path) => path.to_owned(),
            None if close => PathBuf::new(),
            None => return,
        };
        if index == Some(pane.group.before.len()) {
            self.activate_pane(self.active, side, window, cx);
            return;
        }
        if view.running.count() > 0
            || view.renaming.is_some()
            || (!close && self.page_icon(owner).is_some())
        {
            return;
        }
        let covered = self.page_icon(owner).is_some();
        let pane = &mut self.tabs[self.active].panes[side];
        let previous = pane.group.before.len();
        let Some(target) = pane.group.select(current, index, close) else {
            return;
        };
        if close {
            pane.side_motion.remove(previous);
        } else if index.is_none() {
            pane.side_motion.insert_after(previous);
        }
        if covered {
            // A page owns separate controls. Closing it also disposes its subscriptions.
            let group = std::mem::take(&mut pane.group);
            self.pages.close_owned_by(owner);
            let mut next = self.make_pane(target, None, Instant::now(), window, cx);
            next.group = group;
            self.tabs[self.active].panes[side] = next;
        } else {
            // Preserve the measured address bar, focus and directory service. This is
            // a new history root, not a synchronized step in the opposite pane.
            pane.last = None;
            pane.early = None;
            pane.view
                .update(cx, |view, cx| view.switch_side_folder(target, cx));
        }
        self.tabs[self.active].panes[side]
            .side_motion
            .start(index.is_none() && !close);
        self.activate_pane(self.active, side, window, cx);
        self.refresh_compare(cx);
    }

    fn render_side_body(
        &self,
        tab: &Tab,
        index: usize,
        width: gpui::Pixels,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let view = &tab.panes[index].view;
        let Some(page) = self
            .home_side(view, cx)
            .or_else(|| self.render_archive_pane_body(view, width, cx))
        else {
            return view.clone().into_any_element();
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .min_w_0()
            .capture_any_mouse_down(cx.listener(move |ws, _: &MouseDownEvent, window, cx| {
                if ws.tabs[ws.active].active_pane != index {
                    ws.activate_pane(ws.active, index, window, cx);
                }
            }))
            .child(page)
            .into_any_element()
    }

    /// While dragging a tab over the content area, the right half is a drop zone for split view (Arc's split gesture).
    pub(super) fn render_split_drop_zone(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let from = self.tab_drag.tab?;
        let into = self.active;
        if !self.can_merge_tabs(from, into) {
            return None;
        }
        let source = self.tabs[from].view().read(cx);
        let target = self.tabs[into].view().read(cx);
        let title = source.tab_title();
        let width = self.panes_width_hint(cx);
        let factor = source
            .preview_motion
            .factor_at(cx.background_executor().now(), source.display.preview_pane);
        let reserve = if source.display.preview_pane || source.preview_motion.is_closing() {
            crate::explorer::shared_preview(
                self.last_viewport_width,
                width,
                0.5,
                [target.bare_list_width(), source.bare_list_width()],
                crate::prefs::preview_width(),
            )
            .map_or(px(0.), |shared| shared.reserve() * factor)
        } else {
            px(0.)
        };
        Some(
            div()
                .id("split-drop-zone")
                .absolute()
                .top(if self.tabs_horizontal(cx) {
                    theme::h_tab_bar() + theme::h_ctx()
                } else {
                    theme::h_bar()
                })
                .bottom(theme::paper_gap())
                .right(theme::paper_gap() + reserve)
                .w(((width - reserve - theme::paper_gap()) / 2.).max(px(0.)))
                .flex()
                .items_center()
                .justify_center()
                .rounded(theme::r_paper())
                .border_2()
                .border_color(theme::signal_line())
                .bg(theme::signal_wash())
                .text_color(theme::text())
                .font_weight(theme::FW_STRONG)
                .child(t!("split.drop_here", name = title).to_string())
                .drag_over::<DraggedTab>(|s, _, _, _| s.border_color(theme::signal()))
                .on_drop(cx.listener(move |this, dragged: &DraggedTab, window, cx| {
                    // The tab may already have moved during the drag; use its current index.
                    let from = this.tab_drag.tab.take().unwrap_or(dragged.ix);
                    this.merge_tabs(from, into, window, cx);
                }))
                .into_any_element(),
        )
    }

    /// Content area width (right of the sidebar), from the last painted viewport width.
    fn panes_width_hint(&self, cx: &gpui::App) -> gpui::Pixels {
        self.last_viewport_width - self.visible_sidebar_width(cx)
    }
}

impl crate::settings::SideGroup {
    pub(super) fn position(&self) -> Option<SharedString> {
        let current = self.before.len() + 1;
        (!self.empty()).then(|| format!("{current}/{}", current + self.after.len()).into())
    }

    fn select(&mut self, current: PathBuf, index: Option<usize>, close: bool) -> Option<PathBuf> {
        let at = self.before.len();
        if close {
            return if self.after.is_empty() {
                self.before.pop()
            } else {
                Some(self.after.remove(0))
            };
        }
        let Some(ix) = index else {
            self.before.push(current.clone());
            return Some(current);
        };
        if ix > at + self.after.len() {
            return None;
        }
        let mut paths = std::mem::take(&mut self.before);
        paths.push(current);
        paths.append(&mut self.after);
        self.after = paths.split_off(ix + 1);
        let target = paths.pop();
        self.before = paths;
        target
    }
}

#[test]
fn side_width_changes_retarget_without_jumping() {
    use std::time::Duration;
    let now = Instant::now();
    let mut width = SideWidth {
        index: 0,
        from: px(76.),
        target: px(76.),
        started: now,
    };
    crate::motion::force_for_test(true);
    let start = width.sample(px(190.), now);
    let mid = now + Duration::from_millis(45);
    let growing = width.sample(px(190.), mid);
    let reverse = width.sample(px(80.), mid);
    let shrinking = width.sample(px(80.), mid + Duration::from_millis(45));
    let end = width.sample(px(80.), mid + Duration::from_millis(190));
    crate::motion::force_for_test(false);
    assert_eq!(start, px(76.));
    assert!(growing > px(80.) && growing < px(190.));
    assert_eq!(reverse, growing);
    assert!(shrinking > end && shrinking < reverse);
    assert_eq!(end, px(80.));
}

#[test]
fn side_highlight_retargets_from_the_last_visible_frame() {
    let mut motion = SideMotion::default();
    let first = (px(4.), px(80.));
    let second = (px(86.), px(160.));
    motion.highlight(first, 1.);
    motion.start(false);
    let halfway = motion.highlight(second, 0.5);
    assert_eq!(halfway, (px(45.), px(120.)));
    motion.start(false);
    assert_eq!(motion.highlight(first, 0.), halfway);
    assert_eq!(motion.highlight(first, 1.), first);
}

#[test]
fn side_tab_layout_only_measures_near_the_active_folder() {
    let mut measured = 0;
    let labels = visible_labels(50, 100, px(240.), |index| {
        measured += 1;
        SideLabel {
            index,
            title: "tab".into(),
            tip: String::new(),
            width: px(60.),
        }
    });
    assert!(labels.iter().any(|l| l.index == 50));
    assert!(
        labels
            .windows(2)
            .all(|pair| pair[0].index + 1 == pair[1].index)
    );
    assert!(measured <= labels.len() + 2 && measured < 10);
}

#[test]
fn switching_one_side_leaves_the_other_group_untouched() {
    use crate::settings::SideGroup;
    let mut left = SideGroup::default();
    let right = SideGroup::default();
    let p = PathBuf::from("alpha");
    let q = PathBuf::from("beta");
    assert_eq!(left.select(p.clone(), None, false), Some(p.clone()));
    assert_eq!(left.position().as_deref(), Some("2/2"));
    assert_eq!(left.select(q.clone(), Some(0), false), Some(p.clone()));
    assert_eq!(left.position().as_deref(), Some("1/2"));
    assert!(right.position().is_none());
    let saved = serde_json::to_string(&left).unwrap();
    let mut restored: SideGroup = serde_json::from_str(&saved).unwrap();
    assert_eq!(restored.select(p, None, true), Some(q));
    assert!(restored.empty() && right.empty());
}
