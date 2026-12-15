//! Dual pane: splitting a tab and merging two, the panes' layout, and drawing the area under the
//! title row with the divider between the panes and their shared preview.

use std::path::{Path, PathBuf};
use std::time::Instant;

use gpui::{AnyElement, Context, MouseDownEvent, MouseMoveEvent, Window, div, prelude::*, px};
use rust_i18n::t;

use super::{DraggedTab, Tab, Workspace};
use crate::explorer::PaneInfo;
use crate::splitter::{DragEnd, Splitter};
use crate::theme;

/// Minimum width of each side in dual pane.
fn pane_min() -> gpui::Pixels {
    crate::theme::scaled_px(420.)
}

impl Workspace {
    fn can_split_tab(&self, ix: usize) -> bool {
        self.tabs.get(ix).is_some_and(|tab| !tab.is_split())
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

    /// Unsplits, keeping `keep` and closing the other side, as closing a tab does: Ctrl+Shift+T
    /// brings it back as a tab of its own. Splitting and unsplitting over and over doesn't pile
    /// up tabs (#796).
    pub(super) fn unsplit(
        &mut self,
        tab_ix: usize,
        keep: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tabs.get(tab_ix).is_none_or(|t| !t.is_split()) {
            return;
        }
        self.close_pane(tab_ix, 1 - keep.min(1), window, cx);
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
        if from == into || !self.can_split_tab(from) || !self.can_split_tab(into) {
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
        let toolbar_at_top = !self.tabs_horizontal(cx)
            && (split || !self.page_shown() || self.layout_editor.is_some());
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
                peer: if split {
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
    pub(super) fn render_panes(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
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
    fn render_pane_area(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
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
                    .top(if self.tabs_horizontal(cx) {
                        theme::h_ctx()
                    } else {
                        px(0.)
                    })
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
            .child(self.render_split_pane(tab, 1, width, cx));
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
        index: usize,
        width: gpui::Pixels,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let view = &tab.panes[index].view;
        if !self.tabs_horizontal(cx) {
            let Some(page) = self.render_archive_pane_body(view, width, cx) else {
                return view.clone().into_any_element();
            };
            return div()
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
                .into_any_element();
        }
        let Some((toolbar, page)) = self.render_archive_pane(view, width, cx) else {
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
            .child(toolbar)
            .child(page)
            .into_any_element()
    }

    /// While dragging a tab over the content area, the right half is a drop zone for split view (Arc's split gesture).
    pub(super) fn render_split_drop_zone(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let from = self.tab_drag.tab?;
        let into = self.active;
        if from == into || !self.can_split_tab(from) || !self.can_split_tab(into) {
            return None;
        }
        let title = self.tabs[from].view().read(cx).tab_title();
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
                .right(theme::paper_gap())
                .w((self.panes_width_hint(cx) - theme::paper_gap()) / 2.)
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
