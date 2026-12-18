//! A single hover card follows the pointer across inactive tabs in this window.

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Bounds, Context, Div, Pixels, SharedString, Task, Window, div, point, prelude::*,
    size,
};
use iris_core::{Entry, filetype::file_kind};
use rust_i18n::t;

use super::{Pane, Workspace};
use crate::explorer::{Explorer, kind_icon, shown_name};
use crate::theme::{self, UiFont as _};

const SHOW_AFTER: Duration = Duration::from_millis(400);
const TAB_GAP_GRACE: Duration = Duration::from_millis(100);
const TRANSITION: Duration = Duration::from_millis(220);
const FILE_ROWS: usize = 8;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Target {
    id: u64,
    rail: bool,
}

#[derive(Default)]
pub(super) struct TabPreview {
    hovered: Option<Target>,
    shown: Option<Target>,
    timer: Option<Task<()>>,
    placement: Option<Placement>,
}

pub(super) struct Pose {
    pub(super) bounds: Bounds<Pixels>,
    pub(super) opacity: f32,
}

pub(super) struct Placement {
    open: bool,
    from: Pose,
    to: Bounds<Pixels>,
    started: Instant,
}

impl Placement {
    /// Start only once. When the pointer changes rows, continue from the current pose.
    pub(super) fn follow(
        slot: &mut Option<Self>,
        target: Bounds<Pixels>,
        offset: gpui::Point<Pixels>,
        open: bool,
        window: &Window,
        cx: &gpui::App,
    ) -> Pose {
        let now = cx.background_executor().now();
        let to = if open { target } else { target + offset };
        let placement = slot.get_or_insert_with(|| Self {
            from: Pose {
                bounds: target + offset,
                opacity: 0.,
            },
            to,
            open,
            started: now,
        });
        if placement.to != to || placement.open != open {
            *placement = Self {
                from: placement.at(now).0,
                to,
                open,
                started: now,
            };
        }
        let (pose, moving) = placement.at(now);
        if moving {
            window.request_animation_frame();
        }
        pose
    }

    fn at(&self, now: Instant) -> (Pose, bool) {
        let progress = crate::motion::progress(
            now.saturating_duration_since(self.started),
            if self.open {
                TRANSITION
            } else {
                crate::motion::EXIT
            },
        );
        let opacity = if self.open { 1. } else { 0. };
        if progress >= 1. {
            return (
                Pose {
                    bounds: self.to,
                    opacity,
                },
                false,
            );
        }
        let t = crate::motion::ease_out_soft(progress);
        let mix = |a: Pixels, b: Pixels| a + (b - a) * t;
        let from = &self.from.bounds;
        let origin = point(
            mix(from.left(), self.to.left()),
            mix(from.top(), self.to.top()),
        );
        (
            Pose {
                bounds: Bounds::new(
                    origin,
                    size(
                        mix(from.size.width, self.to.size.width),
                        mix(from.size.height, self.to.size.height),
                    ),
                ),
                opacity: self.from.opacity + (opacity - self.from.opacity) * t,
            },
            true,
        )
    }
}

impl Workspace {
    pub(super) fn hover_tab_preview(
        &mut self,
        id: u64,
        rail: bool,
        hovered: bool,
        cx: &mut Context<Self>,
    ) {
        let target = Target { id, rail };
        if !hovered {
            if self.tab_preview.hovered != Some(target) {
                return;
            }
            self.tab_preview.hovered = None;
            self.tab_preview.timer = None;
            if self.tab_preview.shown.is_some() {
                self.tab_preview.timer = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(TAB_GAP_GRACE).await;
                    let _ = this.update(cx, Self::hide_tab_preview);
                }));
            }
            return;
        }

        if cx.has_active_drag()
            || self.menu.is_some()
            || self.tabs.get(self.active).is_none_or(|tab| tab.id == id)
        {
            self.hide_tab_preview(cx);
            return;
        }
        if self.tab_preview.hovered == Some(target) {
            return;
        }
        self.tab_preview.hovered = Some(target);
        self.tab_preview.timer = None;
        if self.tab_preview.shown.is_some() {
            self.tab_preview.shown = Some(target);
            cx.notify();
        } else {
            self.tab_preview.timer = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(SHOW_AFTER).await;
                let _ = this.update(cx, |this, cx| {
                    if this.tab_preview.hovered == Some(target) {
                        this.tab_preview.shown = Some(target);
                        cx.notify();
                    }
                });
            }));
        }
    }

    pub(super) fn hide_tab_preview(&mut self, cx: &mut Context<Self>) {
        let visible = self.tab_preview.shown.is_some();
        self.tab_preview = TabPreview::default();
        if visible {
            cx.notify();
        }
    }

    /// Called before the tab layout cache is cleared for this frame.
    #[expect(
        clippy::too_many_lines,
        reason = "positions and draws the tab preview in one pass"
    )]
    pub(super) fn render_tab_preview(
        &mut self,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let target = self.tab_preview.shown?;
        let Some((index, tab)) = self
            .tabs
            .iter()
            .enumerate()
            .find(|(_, tab)| tab.id == target.id)
        else {
            self.tab_preview = TabPreview::default();
            return None;
        };
        if index == self.active {
            self.tab_preview = TabPreview::default();
            return None;
        }
        let horizontal = self.tabs_horizontal(cx);
        let anchor = {
            let tab_layout = self.tab_layout.borrow();
            if target.rail {
                tab_layout.rail_bounds(target.id)
            } else {
                tab_layout.tab_bounds(target.id)
            }
        }?;
        let margin = theme::s_8();
        let gap = theme::s_12();
        let viewport = window.viewport_size();
        let side = anchor.right() + gap;
        let below = anchor.bottom() + gap;
        let max_width = viewport.width - margin - if horizontal { margin } else { side };
        let width = theme::scaled_px(288.).min(max_width);
        let max_height = viewport.height - margin - if horizontal { below } else { margin };
        let row_height = theme::scaled_px(24.);
        if width < theme::scaled_px(120.) || max_height < row_height + margin * 2. {
            return None;
        }

        let mut row_count = 0;
        let sections = tab
            .panes
            .iter()
            .map(|pane| {
                let (section, rows) =
                    self.tab_preview_pane(pane, FILE_ROWS / tab.panes.len(), row_height, cx);
                row_count += rows;
                section
            })
            .collect::<Vec<_>>();
        let height =
            (row_height * row_count as f32 + margin * (sections.len() + 1) as f32).min(max_height);
        let origin = if horizontal {
            point(
                anchor.left().clamp(margin, viewport.width - width - margin),
                below,
            )
        } else {
            point(
                side,
                anchor
                    .top()
                    .clamp(margin, viewport.height - height - margin),
            )
        };
        let to = Bounds::new(origin, size(width, height));
        let offset = if horizontal {
            point(Pixels::ZERO, -gap)
        } else {
            point(-gap, Pixels::ZERO)
        };
        let pose = Placement::follow(
            &mut self.tab_preview.placement,
            to,
            offset,
            true,
            window,
            cx,
        );
        let bounds = pose.bounds;

        let card = div()
            .debug_selector(|| "tab-preview".to_owned())
            .w(bounds.size.width)
            .h(bounds.size.height)
            .overflow_hidden()
            .flex()
            .flex_col()
            .gap(margin)
            .p(margin)
            .map(theme::popover_surface)
            .ui_font()
            .text_size(theme::fs_13())
            .text_color(theme::text())
            .opacity(pose.opacity)
            .children(sections);
        Some(
            gpui::deferred(
                gpui::anchored()
                    .position(bounds.origin)
                    .snap_to_window()
                    .child(card),
            )
            .with_priority(2)
            .into_any_element(),
        )
    }

    fn tab_preview_pane(
        &self,
        pane: &Pane,
        limit: usize,
        row_height: Pixels,
        cx: &Context<Self>,
    ) -> (Div, usize) {
        let view = pane.view.read(cx);
        let virtual_page = self.page_title(pane.view.entity_id());
        let title = virtual_page
            .as_ref()
            .map_or_else(|| view.tab_title(), |(title, _)| title.clone().into());
        let mut section = div().flex().flex_col().flex_none().child(
            preview_line(row_height)
                .font_weight(theme::FW_STRONG)
                .child(div().truncate().child(title.clone())),
        );
        if virtual_page.is_some() {
            return (section, 1);
        }
        let path = view
            .display_path()
            .map(|path| path.to_string_lossy())
            .filter(|p| p != title.as_ref());
        let heading_rows = if let Some(path) = path {
            section = section.child(preview_note(row_height, path.into_owned().into()));
            2
        } else {
            1
        };
        let rows = file_rows(view, row_height, limit);
        let count = heading_rows + rows.len();
        (section.children(rows), count)
    }
}

fn preview_line(height: Pixels) -> Div {
    div()
        .h(height)
        .w_full()
        .flex()
        .flex_none()
        .items_center()
        .gap(theme::s_6())
}

fn preview_note(height: Pixels, text: SharedString) -> AnyElement {
    preview_line(height)
        .text_color(theme::text_muted())
        .text_size(theme::fs_12())
        .child(div().truncate().child(text))
        .into_any_element()
}

fn file_rows(view: &Explorer, height: Pixels, limit: usize) -> Vec<AnyElement> {
    let items = |entries: &mut dyn Iterator<Item = &Entry>, total: usize, empty: SharedString| {
        let mut rows: Vec<_> = entries
            .take(limit)
            .map(|entry| {
                let file = std::sync::Arc::clone(&entry.name);
                let label = shown_name(entry, view.display.show_extensions);
                preview_line(height)
                    .debug_selector(move || format!("tab-preview-file-{file}"))
                    .child(kind_icon(file_kind(entry), theme::icon_sm()))
                    .child(div().min_w_0().truncate().child(label))
                    .into_any_element()
            })
            .collect();
        let remaining = total.saturating_sub(rows.len());
        if remaining > 0 {
            rows.push(preview_note(
                height,
                t!("preview.more_items", count = remaining)
                    .into_owned()
                    .into(),
            ));
        } else if rows.is_empty() {
            rows.push(preview_note(height, empty));
        }
        rows
    };
    let loading = || t!("info.loading").into_owned().into();
    if view.search.mode {
        if let Some(results) = &view.search.results {
            let empty = if results.searching {
                loading()
            } else {
                t!("list.no_match").into_owned().into()
            };
            return items(
                &mut results.hits.iter().map(|hit| &hit.entry),
                results.matched as usize,
                empty,
            );
        }
    } else if let Some(entries) = view.view().filter(|_| {
        view.archive_location.is_some()
            || (view.current_path() == view.display_path() && view.failed.is_none())
    }) {
        let empty = if view.model.as_ref().is_some_and(|model| !model.complete)
            && view.archive_location.is_none()
        {
            loading()
        } else if view.query.trim().is_empty() || view.archive_location.is_some() {
            t!("list.empty").into_owned().into()
        } else {
            t!("list.no_match").into_owned().into()
        };
        return items(&mut entries.iter(), entries.len(), empty);
    }
    let status = if view.failed.is_some() || view.error.is_some() {
        t!("list.cannot_show").into_owned().into()
    } else {
        loading()
    };
    vec![preview_note(height, status)]
}
