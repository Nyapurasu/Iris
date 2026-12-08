//! Mouse selection in Quick Look's rendered text. Text layout supplies the UTF-8 positions,
//! while the preview body supplies the text to copy, including lines outside the viewport.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    AnyElement, Bounds, Pixels, Point, SharedString, StyledText, TextLayout, canvas, div, fill,
    point, prelude::*, px, size,
};

use crate::theme;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct TextPoint {
    pub(super) row: usize,
    pub(super) byte: usize,
}

struct Region {
    text: SharedString,
    layout: TextLayout,
}

#[derive(Default)]
struct State {
    regions: BTreeMap<usize, Region>,
    draft: Option<(TextPoint, TextPoint)>,
    dragging: bool,
    next: usize,
}

#[derive(Clone, Default)]
pub(crate) struct TextSelection(Rc<RefCell<State>>);

impl TextSelection {
    pub(super) fn begin_frame(&self) {
        let mut state = self.0.borrow_mut();
        state.regions.clear();
        state.next = 0;
    }

    pub(super) fn reset(&self) {
        *self.0.borrow_mut() = State::default();
    }

    pub(crate) fn styled(&self, text: SharedString, styled: StyledText) -> AnyElement {
        let layout = styled.layout().clone();
        self.track(None, text, layout, styled.into_any_element())
    }

    pub(crate) fn track(
        &self,
        row: Option<usize>,
        text: SharedString,
        layout: TextLayout,
        face: AnyElement,
    ) -> AnyElement {
        let row = row.unwrap_or_else(|| {
            let mut state = self.0.borrow_mut();
            let row = state.next;
            state.next += 1;
            row
        });
        let selection = self.clone();
        let highlight = self.range();
        div()
            .relative()
            .min_w_0()
            .cursor(gpui::CursorStyle::IBeam)
            .debug_selector(move || format!("quick-look-text-{row}"))
            .child(face)
            .child(
                canvas(
                    move |_, _, _| {
                        selection.0.borrow_mut().regions.insert(
                            row,
                            Region {
                                text: text.clone(),
                                layout: layout.clone(),
                            },
                        );
                        highlight
                            .clone()
                            .and_then(|range| {
                                let bytes = selected_bytes(row, &text, &range)?;
                                Some(rectangles(&layout, bytes))
                            })
                            .unwrap_or_default()
                    },
                    |_, rects, window, _| {
                        let color = gpui::Rgba {
                            a: 0.28,
                            ..theme::signal()
                        };
                        for rect in rects {
                            window.paint_quad(fill(rect, color));
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
            .into_any_element()
    }

    pub(super) fn press(&self, position: Point<Pixels>, extend: bool) -> bool {
        let mut state = self.0.borrow_mut();
        let Some(at) = hit(&state.regions, position, false) else {
            state.dragging = false;
            return state.draft.take().is_some();
        };
        let start = if extend {
            state.draft.map_or(at, |(start, _)| start)
        } else {
            at
        };
        state.draft = Some((start, at));
        state.dragging = true;
        true
    }

    pub(super) fn drag(&self, position: Point<Pixels>) -> bool {
        let mut state = self.0.borrow_mut();
        if state.dragging
            && let Some((start, end)) = state.draft
            && let Some(at) = hit(&state.regions, position, true)
            && at != end
        {
            state.draft = Some((start, at));
            return true;
        }
        false
    }

    pub(super) fn release(&self) {
        self.0.borrow_mut().dragging = false;
    }

    pub(super) fn select_all(&self, last: Option<usize>) {
        let mut state = self.0.borrow_mut();
        if let Some(last) = last.or_else(|| state.regions.last_key_value().map(|(&ix, _)| ix)) {
            state.draft = Some((
                TextPoint { row: 0, byte: 0 },
                TextPoint {
                    row: last,
                    byte: usize::MAX,
                },
            ));
        }
    }

    pub(super) fn range(&self) -> Option<Range<TextPoint>> {
        let (a, b) = self.0.borrow().draft?;
        (a != b).then(|| a.min(b)..a.max(b))
    }

    pub(super) fn plain_text(&self, range: &Range<TextPoint>) -> String {
        let state = self.0.borrow();
        let lines = state
            .regions
            .range(range.start.row..=range.end.row)
            .filter_map(|(&row, region)| {
                selected_bytes(row, &region.text, range).map(|bytes| &region.text[bytes])
            });
        join_lines(lines)
    }
}

fn hit(regions: &BTreeMap<usize, Region>, pos: Point<Pixels>, nearest: bool) -> Option<TextPoint> {
    let (&row, region) = regions
        .iter()
        .filter_map(|(row, region)| {
            let b = region.layout.bounds();
            let dx = (b.left() - pos.x).max(pos.x - b.right()).max(px(0.));
            let dy = (b.top() - pos.y).max(pos.y - b.bottom()).max(px(0.));
            (nearest || b.contains(&pos)).then_some((row, region, dy * 4. + dx))
        })
        .min_by(|a, b| f32::from(a.2).total_cmp(&f32::from(b.2)))
        .map(|(row, region, _)| (row, region))?;
    let byte = region
        .layout
        .index_for_position(pos)
        .unwrap_or_else(|index| index);
    Some(TextPoint {
        row,
        byte: region.text.floor_char_boundary(byte.min(region.text.len())),
    })
}

/// Intersect the selection with a UTF-8 string, preserving empty lines across a multi-line range.
pub(super) fn selected_bytes(
    row: usize,
    text: &str,
    range: &Range<TextPoint>,
) -> Option<Range<usize>> {
    if !(range.start.row..=range.end.row).contains(&row) {
        return None;
    }
    let first = if row == range.start.row {
        range.start.byte
    } else {
        0
    };
    let last = if row == range.end.row {
        range.end.byte
    } else {
        text.len()
    };
    Some(
        text.floor_char_boundary(first.min(text.len()))
            ..text.floor_char_boundary(last.min(text.len())),
    )
}

pub(super) fn join_lines<'a>(lines: impl Iterator<Item = &'a str>) -> String {
    let mut text = String::new();
    for (ix, line) in lines.enumerate() {
        if ix != 0 {
            text.push('\n');
        }
        text.push_str(line);
    }
    text
}

fn rectangles(layout: &TextLayout, bytes: Range<usize>) -> Vec<Bounds<Pixels>> {
    if bytes.is_empty() {
        return Vec::new();
    }
    let (Some(start), Some(end)) = (
        layout.position_for_index(bytes.start),
        layout.position_for_index(bytes.end),
    ) else {
        return Vec::new();
    };
    let line = layout.line_height();
    if line <= px(0.) {
        return Vec::new();
    }
    let bounds = layout.bounds();
    let mut result = Vec::new();
    let mut top = start.y;
    while top <= end.y {
        let left = if top == start.y {
            start.x
        } else {
            bounds.left()
        };
        let right = if top + line > end.y {
            end.x
        } else {
            bounds.right()
        };
        if right != left {
            result.push(Bounds::new(
                point(left.min(right), top),
                size((right - left).abs(), line),
            ));
        }
        top += line;
    }
    result
}
