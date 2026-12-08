//! Marquee selection over the Recycle Bin's virtualized, possibly filtered rows.

use gpui::{DispatchPhase, MouseMoveEvent, MouseUpEvent};

use super::*;
use crate::explorer::marquee::Marquee;

impl RecycleBin {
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
        let base = if event.modifiers.control {
            self.selected.iter().copied().collect()
        } else {
            let point = event.position - bounds.origin - offset;
            let y = point.y - theme::s_4();
            let over_row = point.x >= theme::s_8()
                && point.x <= bounds.size.width - theme::s_8()
                && y >= px(0.)
                && (y / theme::h_row()) < self.row_count() as f32;
            if !over_row {
                self.selected.clear();
                self.cursor = None;
                self.notice = None;
            }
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
            let row_at = |y: Pixels| ((y - theme::s_4()) / theme::h_row()).floor() as usize;
            let range = row_at(area.top())
                ..row_at(area.bottom())
                    .saturating_add(1)
                    .min(self.row_count());
            for ix in range.filter_map(|row| self.item_at(row)) {
                selected.insert(ix);
                cursor = Some(ix);
            }
        }
        self.selected = selected;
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
        // Paint before the rows so their click handlers see whether the mouse-up ends a drag.
        canvas(
            move |b, _, _| bounds.set(b),
            move |_, (), window, _| {
                let target = bin.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        let _ = target.update(cx, |this, cx| {
                            if event.pressed_button == Some(MouseButton::Left) {
                                this.move_marquee(event.position, cx);
                            } else {
                                this.end_marquee(cx);
                            }
                        });
                    }
                });
                let target = bin.clone();
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble && event.button == MouseButton::Left {
                        let _ = target.update(cx, RecycleBin::end_marquee);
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
