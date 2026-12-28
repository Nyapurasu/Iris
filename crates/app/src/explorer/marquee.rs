//! Marquee selection: drag from empty list space (below or right of the rows, gaps in the grid) to
//! select everything inside the box, in a folder's list or in search results. With Ctrl the
//! selection from before the drag is kept and the box flips what it reaches, selecting unselected
//! items and unselecting selected ones (#1950); dragging past the edge auto-scrolls.
//! Pressing on an item still starts a file drag, like Explorer.
//!
//! The start point is kept in content coordinates (window minus scroll) so the box grows while
//! scrolling. Drag events are registered with the window during paint so they arrive outside the
//! list.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, Bounds, Context, DispatchPhase, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, ScrollHandle, Size, UniformListScrollHandle, canvas, div, point,
    prelude::*, px,
};

use super::{Explorer, ViewMode};
use crate::theme;

/// Scroll per mouse move when dragged past the edge, as a fraction of the overshoot
const EDGE_SCROLL: f32 = 0.5;

pub(crate) struct Marquee<T = Arc<str>> {
    /// Start point (content coordinates)
    start: Point<Pixels>,
    /// Current cursor (window coordinates)
    current: Point<Pixels>,
    /// Selection before the drag (kept with Ctrl)
    pub(crate) base: Vec<T>,
    /// Which mouse button drives this marquee (left, or right when mouse gestures are off)
    pub(super) button: MouseButton,
    /// Past the threshold: only then draw the box and change the selection
    pub(crate) dragging: bool,
    pub(crate) scrolling: Option<gpui::Task<()>>,
}

pub(super) fn marquee_selection(
    base: Vec<Arc<str>>,
    inside: impl Iterator<Item = Arc<str>>,
    toggle: bool,
) -> Vec<Arc<str>> {
    if !toggle {
        return base.into_iter().chain(inside).collect();
    }
    // In the box's order, as without Ctrl; the sets only answer what is where.
    let inside: Vec<Arc<str>> = inside.collect();
    let in_box: std::collections::HashSet<&Arc<str>> = inside.iter().collect();
    let before: std::collections::HashSet<&Arc<str>> = base.iter().collect();
    let added: Vec<Arc<str>> = inside
        .iter()
        .filter(|name| !before.contains(name))
        .cloned()
        .collect();
    let mut kept: Vec<Arc<str>> = base
        .into_iter()
        .filter(|name| !in_box.contains(name))
        .collect();
    kept.extend(added);
    kept
}

/// Visible list bounds (for marquee and auto-scroll)
pub(crate) type ListBounds = Rc<Cell<Bounds<Pixels>>>;

impl<T> Marquee<T> {
    pub(crate) fn new(
        button: MouseButton,
        position: Point<Pixels>,
        offset: Point<Pixels>,
        base: Vec<T>,
    ) -> Self {
        Self {
            start: position - offset,
            current: position,
            base,
            button,
            dragging: false,
            scrolling: None,
        }
    }

    pub(crate) fn move_to(
        &mut self,
        position: Point<Pixels>,
        view: Bounds<Pixels>,
        handle: &ScrollHandle,
        threshold: Size<Pixels>,
    ) -> bool {
        let offset = handle.offset();
        self.current = position;
        let moved = (position - (self.start + offset)).map(|v| v.abs());
        if !self.dragging && moved.x < threshold.width && moved.y < threshold.height {
            return false;
        }
        self.dragging = true;
        // Dragged outside the list: scroll that way.
        let over = position.y - position.y.clamp(view.top(), view.bottom());
        if over != px(0.) {
            let max = handle.max_offset().y;
            let y = (offset.y - over * EDGE_SCROLL).min(px(0.)).max(-max);
            handle.set_offset(point(offset.x, y));
        }
        true
    }

    pub(crate) fn area(
        &self,
        view: Bounds<Pixels>,
        offset: Point<Pixels>,
        clamp_horizontal: bool,
    ) -> Bounds<Pixels> {
        // Content coordinates, with the origin at the list's top-left when scrolled to the top.
        let mut current = self.current;
        if clamp_horizontal {
            current.x = current.x.clamp(view.left(), view.right());
        }
        drag_bounds(self.start - view.origin, current - view.origin - offset)
    }

    pub(crate) fn outline(
        &self,
        view: Bounds<Pixels>,
        origin: Point<Pixels>,
        offset: Point<Pixels>,
    ) -> Option<AnyElement> {
        self.dragging.then(|| {
            let clip = |p: Point<Pixels>| {
                point(
                    p.x.clamp(view.left(), view.right()),
                    p.y.clamp(view.top(), view.bottom()),
                ) - origin
            };
            let area = drag_bounds(clip(self.start + offset), clip(self.current));
            div()
                .absolute()
                .left(area.left())
                .top(area.top())
                .w(area.size.width)
                .h(area.size.height)
                .rounded(theme::r_4())
                .bg(theme::signal_wash())
                .border_1()
                .border_color(theme::signal_line())
                .into_any_element()
        })
    }
}

fn drag_bounds(a: Point<Pixels>, b: Point<Pixels>) -> Bounds<Pixels> {
    Bounds::from_corners(
        point(a.x.min(b.x), a.y.min(b.y)),
        point(a.x.max(b.x), a.y.max(b.y)),
    )
}

impl Explorer {
    /// The list the marquee is over: the search results, or the folder's.
    pub(super) const fn marquee_list(&self) -> &UniformListScrollHandle {
        if self.search.mode {
            &self.search.scroll
        } else {
            &self.scroll
        }
    }

    pub(super) fn scroll_offset(&self) -> Point<Pixels> {
        self.marquee_list().0.borrow().base_handle.offset()
    }

    /// In Columns only the current-folder list participates.
    pub(super) fn marquee_allowed(&self) -> bool {
        (self.model.is_some() || self.archive_location.is_some()) && self.renaming.is_none()
    }

    pub(super) fn marquee_bounds(&self) -> Bounds<Pixels> {
        let mut bounds = self.list_bounds.get();
        if self.columns_active() {
            let inset = point(
                self.parent_column_drawn().min(bounds.size.width),
                theme::s_4(),
            );
            bounds.origin += inset;
            bounds.size.width -= inset.x;
            bounds.size.height = (bounds.size.height - inset.y).max(px(0.));
        }
        bounds
    }

    pub(super) fn arm_marquee_on_item(
        &mut self,
        position: Point<Pixels>,
        base: Vec<Arc<str>>,
        cx: &mut Context<Self>,
    ) {
        self.marquee = Some(Marquee::new(
            MouseButton::Left,
            position,
            self.scroll_offset(),
            base,
        ));
        cx.notify();
    }

    fn start_list_marquee(
        &mut self,
        button: MouseButton,
        position: Point<Pixels>,
        additive: bool,
        cx: &mut Context<Self>,
    ) {
        let base = if self.search.mode {
            self.search_marquee_base(additive)
        } else {
            if !additive {
                self.selection.clear();
                self.cursor = None;
            }
            self.selection.names().cloned().collect()
        };
        self.marquee = Some(Marquee::new(button, position, self.scroll_offset(), base));
        cx.notify();
    }

    /// Left press on the list. Items handle their own presses; empty space starts a marquee.
    pub(super) fn on_list_left_down(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.press.row)
            || cx.has_global::<super::RightDrag>()
            || !self.marquee_allowed()
            || !self.marquee_bounds().contains(&event.position)
        {
            return;
        }
        self.start_list_marquee(
            MouseButton::Left,
            event.position,
            event.modifiers.control,
            cx,
        );
    }

    /// Right press on empty list space when mouse gestures are disabled: drags select a marquee,
    /// while a click without dragging opens the folder context menu on release.
    pub(super) fn begin_right_marquee(
        &mut self,
        event: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.marquee_allowed() || !self.marquee_bounds().contains(&event.position) {
            return false;
        }
        self.start_list_marquee(
            MouseButton::Right,
            event.position,
            event.modifiers.control,
            cx,
        );
        true
    }

    fn marquee_move(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        // Read from the list before the marquee is borrowed.
        let handle = self.marquee_list().0.borrow().base_handle.clone();
        let view = self.marquee_bounds();
        if !self
            .marquee
            .as_mut()
            .is_some_and(|marquee| marquee.move_to(position, view, &handle, cx.drag_threshold()))
        {
            return;
        }
        self.apply_marquee();
        if let Some(m) = self.marquee.as_mut() {
            let outside = position.y < view.top() || position.y > view.bottom();
            if !outside {
                m.scrolling = None;
            } else if m.scrolling.is_none() {
                m.scrolling = Some(cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor()
                            .timer(super::dnd::SCROLL_TICK)
                            .await;
                        let moved = this.update(cx, |this, cx| {
                            let Some(m) = this.marquee.as_ref() else {
                                return false;
                            };
                            let pos = m.current;
                            let before = this.scroll_offset();
                            this.marquee_move(pos, cx);
                            if before == this.scroll_offset() {
                                if let Some(m) = this.marquee.as_mut() {
                                    m.scrolling = None;
                                }
                                return false;
                            }
                            true
                        });
                        if !matches!(moved, Ok(true)) {
                            break;
                        }
                    }
                }));
            }
        }
        cx.notify();
    }

    fn marquee_up(&mut self, cx: &mut Context<Self>) {
        if self.marquee.take().is_some() {
            cx.notify();
        }
    }

    /// Update the selection from the box.
    fn apply_marquee(&mut self) {
        let Some(marquee) = &self.marquee else {
            return;
        };
        let area = marquee.area(
            self.marquee_bounds(),
            self.scroll_offset(),
            self.columns_active(),
        );
        let base = marquee.base.clone();
        let toggle = !base.is_empty();
        if self.search.mode {
            self.apply_search_marquee(area, base, toggle);
            return;
        }
        let Some(view) = self.view() else {
            return;
        };
        let len = view.len();
        let hits = if self.view_mode == ViewMode::Icons {
            self.marquee_tiles(area, len)
        } else {
            // Grouped rows include headers: resolve groups once outside the row loop.
            let groups = self.groups();
            let row_len = groups.as_ref().map_or(len, |g| g.rows.len());
            self.marquee_rows(area, len, row_len, |row| match &groups {
                None => Some(row),
                Some(g) => match g.rows.get(row)? {
                    super::groups::Row::Item(ix) => Some(*ix),
                    super::groups::Row::Header { .. } => None,
                },
            })
        };
        // The selection before the drag (kept with Ctrl) and the items in the box: added, or with
        // Ctrl flipped (#1950).
        let inside = hits
            .iter()
            .filter_map(|&ix| view.get(ix).map(|e| Arc::clone(&e.name)));
        self.selection
            .select_names(marquee_selection(base, inside, toggle));
        if let Some(&last) = hits.last() {
            self.cursor = Some(last);
            self.selection
                .set_cursor_name(view.get(last).map(|e| Arc::clone(&e.name)));
        }
    }

    /// Tiles the box (`area`, list content coordinates) reaches into, of `len` items.
    fn marquee_tiles(&self, area: Bounds<Pixels>, len: usize) -> Vec<usize> {
        let (x0, x1, y0, y1) = (area.left(), area.right(), area.top(), area.bottom());
        let cols = self.measured.grid_cols.max(1);
        let top = theme::s_4();
        let left = self.measured.grid_left;
        let tile = self.tile();
        let row = |y: Pixels| ((y - top) / tile.h).floor();
        let gap = self.measured.grid_gap;
        let col = |x: Pixels| ((x - left) / (tile.w + gap)).floor();
        let (r0, r1) = (row(y0).max(0.), row(y1));
        // Starting in a gap skips the preceding tile. Ending there skips the next.
        let (c0, c1) = (col(x0 + gap).max(0.), col(x1).min((cols - 1) as f32));
        let mut hits: Vec<usize> = Vec::new();
        // Grouped grid works per cell: find the cell rows that overlap the box.
        if let Some(groups) = self.grid_groups() {
            let slot_h = super::groups::slot_height(tile.h);
            let slot = |y: Pixels| ((y - top) / slot_h).floor().max(0.);
            let (s0, s1) = (slot(y0) as usize, slot(y1) as usize);
            if c1 >= c0 {
                let (c0, c1) = (c0 as usize, c1 as usize);
                for range in groups.rows_in_slots(s0, s1) {
                    hits.extend(
                        (range.start + c0..=range.start + c1).filter(|ix| range.contains(ix)),
                    );
                }
            }
        } else if r1 >= r0 && c1 >= c0 {
            for r in (r0 as usize)..=(r1 as usize) {
                for c in (c0 as usize)..=(c1 as usize) {
                    let ix = r * cols + c;
                    if ix < len {
                        hits.push(ix);
                    }
                }
            }
        }
        hits
    }

    /// Items whose rows the box (`area`, list content coordinates) reaches into, of `len` items.
    /// `item` maps a list row to its item: `None` for a group header or "Similar results".
    pub(super) fn marquee_rows(
        &self,
        area: Bounds<Pixels>,
        len: usize,
        row_len: usize,
        item: impl Fn(usize) -> Option<usize>,
    ) -> Vec<usize> {
        let height = self.row_height();
        let (r0, r1) = (
            (area.top() / height).floor().max(0.),
            (area.bottom() / height).floor(),
        );
        // Rows start after the list's left inset and end with the last column (in the column
        // view they span the list); the box has to reach into them.
        let left = theme::list_inset();
        let overlaps = area.right() >= left
            && self
                .measured
                .cols
                .is_none_or(|c| area.left() <= left + c.row);
        if !overlaps || r1 < r0 || row_len == 0 {
            return Vec::new();
        }
        let last_row = (r1 as usize).min(row_len - 1);
        (r0 as usize..=last_row)
            .filter_map(item)
            .take_while(|&ix| ix < len)
            .collect()
    }

    /// Tests: list bounds (set after the first paint).
    #[cfg(test)]
    pub(crate) fn list_bounds_for_test(&self) -> Bounds<Pixels> {
        self.list_bounds.get()
    }

    /// Tests: the space left of the grid's first column.
    #[cfg(test)]
    pub(crate) const fn grid_left_for_test(&self) -> Pixels {
        self.measured.grid_left
    }

    /// Tests: a marquee selection has started (pressed on empty space).
    #[cfg(test)]
    pub(crate) const fn marquee_started_for_test(&self) -> bool {
        self.marquee.is_some()
    }

    /// Tests: current list scroll offset.
    #[cfg(test)]
    pub(crate) fn list_scroll_for_test(&self) -> Point<Pixels> {
        self.scroll.0.borrow().base_handle.offset()
    }

    /// Tests: how far the list can scroll each way.
    #[cfg(test)]
    pub(crate) fn list_scroll_max_for_test(&self) -> Point<Pixels> {
        self.scroll.0.borrow().base_handle.max_offset()
    }

    /// Tests: the sideways scroll the header was drawn at (`None`: no header).
    #[cfg(test)]
    pub(crate) fn header_offset_for_test(&self) -> Option<Pixels> {
        self.measured.header_x.get()
    }

    /// Tests: scrolls the list as the wheel would (`top` pixels down from the start).
    #[cfg(test)]
    pub(crate) fn set_list_scroll_for_test(&self, top: Pixels) {
        let state = self.scroll.0.borrow();
        state
            .base_handle
            .set_offset(gpui::point(Pixels::ZERO, -top));
    }

    /// Marquee layer over the list: measures the list, registers drag events, draws the box.
    pub(super) fn render_marquee(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let bounds = Rc::clone(&self.list_bounds);
        let grid = self.grid_active();
        let this = cx.entity();
        let capture = canvas(
            move |b, window, _| {
                let old = bounds.replace(b);
                if grid && old.size.width != b.size.width {
                    window.on_next_frame(|window, _| window.refresh());
                }
            },
            move |_, (), window, _| {
                let target = this.clone();
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        target.update(cx, |this, cx| {
                            let Some(button) = this.marquee.as_ref().map(|m| m.button) else {
                                return;
                            };
                            if e.pressed_button == Some(button) {
                                this.marquee_move(e.position, cx);
                            } else {
                                this.marquee_up(cx);
                            }
                        });
                    }
                });
                let target = this;
                window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble {
                        target.update(cx, |this, cx| {
                            let Some(button) = this.marquee.as_ref().map(|m| m.button) else {
                                return;
                            };
                            if e.button != button {
                                return;
                            }
                            let open_menu = this
                                .marquee
                                .as_ref()
                                .is_some_and(|m| m.button == MouseButton::Right && !m.dragging);
                            this.marquee_up(cx);
                            if open_menu {
                                this.open_context_menu(e.position, window, cx);
                            }
                        });
                    }
                });
            },
        )
        .absolute()
        .size_full()
        .into_any_element();
        let mut out = vec![capture];
        out.extend(self.marquee.as_ref().and_then(|marquee| {
            marquee.outline(
                self.marquee_bounds(),
                self.list_bounds.get().origin,
                self.scroll_offset(),
            )
        }));
        out
    }
}
