//! Marquee selection over the Recycle Bin's virtualized, possibly filtered rows.

use gpui::{DispatchPhase, MouseMoveEvent, MouseUpEvent};

use super::*;
use crate::explorer::marquee::Marquee;

impl RecycleBin {
    fn cell_size(&self) -> (Pixels, Pixels) {
        let tile = self.icon_size.tile();
        if self.view == ViewMode::Icons {
            (tile.w, tile.h)
        } else {
            (
                (self.list_bounds.get().size.width - theme::s_8() * 2.).max(px(1.)),
                theme::h_row(),
            )
        }
    }

    pub(super) fn start_marquee(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let bounds = self.list_bounds.get();
        if self.ask.is_open() || self.menu.is_some() || !bounds.contains(&event.position) {
            return;
        }
        window.focus(&self.focus, cx);
        let offset = self.scroll.0.borrow().base_handle.offset();
        let point = event.position - bounds.origin - offset;
        let y = point.y - theme::s_4();
        let (width, height) = self.cell_size();
        let col = ((point.x - theme::s_8()) / width).floor() as usize;
        let row = (y / height).floor() as usize;
        let hit = (point.x >= theme::s_8()
            && point.x <= bounds.size.width - theme::s_8()
            && y >= px(0.)
            && col < self.columns)
            .then(|| self.item_at(row * self.columns + col))
            .flatten();
        if let Some(ix) = hit
            && !event.modifiers.control
        {
            if self.view == ViewMode::Icons || self.selected.contains(&ix) || event.modifiers.shift
            {
                return;
            }
            let checks = if self.show_checks {
                theme::icon() + theme::s_12()
            } else {
                px(0.)
            };
            let label = crate::explorer::text_width(
                window,
                &self.items[ix].name,
                theme::fs_14(),
                gpui::FontWeight::NORMAL,
            );
            if point.x <= theme::s_8() + theme::s_12() * 3. + self.picture_size() + checks + label {
                return;
            }
        }
        let base = if event.modifiers.control {
            self.selected.iter().copied().collect()
        } else {
            self.selected.clear();
            self.selected_bytes.take();
            self.selection_anchor = None;
            self.cursor = None;
            self.notice = None;
            Vec::new()
        };
        self.marquee = Some(Marquee::new(
            MouseButton::Left,
            event.position,
            offset,
            base,
        ));
        cx.notify();
    }

    fn move_marquee(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let bounds = self.list_bounds.get();
        let handle = self.scroll.0.borrow().base_handle.clone();
        let Some(marquee) = self.marquee.as_mut() else {
            return;
        };
        if !marquee.move_to(position, bounds, &handle, cx.drag_threshold()) {
            return;
        }
        let area = marquee.area(bounds, handle.offset(), true);
        let mut selected: BTreeSet<_> = marquee.base.iter().copied().collect();
        let mut cursor = selected.last().copied();
        if area.right() >= theme::s_8()
            && area.left() <= bounds.size.width - theme::s_8()
            && area.bottom() >= theme::s_4()
        {
            let (width, height) = self.cell_size();
            let row_at = |y: Pixels| ((y - theme::s_4()) / height).floor() as usize;
            let col_at = |x: Pixels| ((x - theme::s_8()) / width).floor() as usize;
            let cols = col_at(area.left())..(col_at(area.right()) + 1).min(self.columns);
            let range = row_at(area.top())
                ..row_at(area.bottom())
                    .saturating_add(1)
                    .min(self.row_count().div_ceil(self.columns));
            for ix in range
                .flat_map(|r| cols.clone().map(move |c| (r, c)))
                .filter_map(|(r, c)| self.item_at(r * self.columns + c))
            {
                if selected.insert(ix) {
                    cursor = Some(ix);
                } else {
                    selected.remove(&ix);
                }
            }
        }
        if cursor.is_some_and(|ix| !selected.contains(&ix)) {
            cursor = selected.last().copied();
        }
        self.selected = selected;
        self.selected_bytes.take();
        self.selection_anchor = cursor;
        self.cursor = cursor;
        self.notice = None;
        cx.notify();
    }

    fn end_marquee(&mut self, cx: &mut Context<Self>) {
        if self.marquee.take().is_some() {
            cx.notify();
        }
    }

    pub(super) fn track_marquee(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let bounds = Rc::clone(&self.list_bounds);
        let bin = cx.weak_entity();
        let id = cx.entity_id();
        // Paint before the rows so their click handlers see whether the mouse-up ends a drag.
        canvas(
            move |b, _, cx| {
                if bounds.replace(b).size.width != b.size.width {
                    cx.notify(id);
                }
            },
            move |_, (), window, _| {
                let target = bin.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        let _ = target.update(cx, |this, cx| {
                            if event.pressed_button == Some(MouseButton::Left) {
                                this.move_marquee(event.position, cx);
                                if this.marquee.as_ref().is_some_and(|m| m.dragging) {
                                    cx.stop_propagation();
                                }
                            } else {
                                this.end_marquee(cx);
                            }
                        });
                    }
                });
                let target = bin;
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble && event.button == MouseButton::Left {
                        let _ = target.update(cx, Self::end_marquee);
                    }
                });
            },
        )
        .absolute()
        .size_full()
    }

    pub(super) fn marquee_outline(&self) -> Option<AnyElement> {
        let bounds = self.list_bounds.get();
        self.marquee.as_ref()?.outline(
            bounds,
            bounds.origin,
            self.scroll.0.borrow().base_handle.offset(),
        )
    }
}
