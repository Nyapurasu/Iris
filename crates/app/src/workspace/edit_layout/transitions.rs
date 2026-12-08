//! Animate the real toolbar geometry while keeping reorder targets in their final slots.

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Element, ElementId, GlobalElementId,
    InspectorElementId, LayoutId, Pixels, Window, canvas, div, prelude::*,
};

const DURATION: Duration = Duration::from_millis(180);

#[derive(Clone, Copy)]
struct Transition {
    revision: u64,
    from: Bounds<Pixels>,
    target: Bounds<Pixels>,
    started: Instant,
}

impl Transition {
    fn sample(self, now: Instant) -> Bounds<Pixels> {
        let t = crate::motion::ease_out_soft(crate::motion::progress(now - self.started, DURATION));
        if t >= 1. {
            return self.target;
        }
        Bounds {
            origin: self.from.origin + (self.target.origin - self.from.origin) * t,
            size: gpui::size(
                self.from.size.width + (self.target.size.width - self.from.size.width) * t,
                self.from.size.height + (self.target.size.height - self.from.size.height) * t,
            ),
        }
    }
}

fn visual_bounds(
    id: &GlobalElementId,
    target: Bounds<Pixels>,
    revision: u64,
    now: Instant,
    window: &mut Window,
) -> Bounds<Pixels> {
    window.with_element_state(id, |previous: Option<Transition>, window| {
        let mut next = Transition {
            revision,
            from: target,
            target,
            started: now,
        };
        if let Some(old) = previous
            && crate::motion::enabled()
        {
            if old.target == target {
                next = Transition { revision, ..old };
            } else if old.revision != revision {
                // A second edit can arrive while the first transition is still on screen.
                next.from = old.sample(now);
            }
        }
        let shown = next.sample(now);
        if shown != target {
            window.request_animation_frame();
        }
        (shown, next)
    })
}

pub(super) fn path_slot(path: AnyElement, revision: u64) -> AnyElement {
    canvas(
        move |target, window, cx| {
            let shown = window.with_global_id("editing-path-width".into(), |id, window| {
                visual_bounds(id, target, revision, cx.background_executor().now(), window)
            });
            // Lay out the breadcrumbs at the interpolated width so their text and icons stay sharp.
            let mut bar = div()
                .flex()
                .w(shown.size.width)
                .h(shown.size.height)
                .child(path)
                .into_any_element();
            bar.prepaint_as_root(
                shown.origin,
                shown.size.map(AvailableSpace::Definite),
                window,
                cx,
            );
            bar
        },
        |_, mut bar, window, cx| bar.paint(window, cx),
    )
    .flex_1()
    .min_w_0()
    .h_full()
    .into_any_element()
}

pub(super) fn sliding_face(child: AnyElement, revision: u64) -> AnyElement {
    SlidingFace { child, revision }.into_any_element()
}

struct SlidingFace {
    child: AnyElement,
    revision: u64,
}

impl Element for SlidingFace {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some("editing-face".into())
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        target: Bounds<Pixels>,
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let shown = id.map_or(target, |id| {
            visual_bounds(
                id,
                target,
                self.revision,
                cx.background_executor().now(),
                window,
            )
        });
        window.with_element_offset(shown.origin - target.origin, |window| {
            self.child.prepaint(window, cx)
        });
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        (): &mut (),
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}
