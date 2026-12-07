//! Tab reordering by drag. Dragging over another tab swaps it immediately and the displaced tabs
//! slide into place, like browsers and Arc, with the favorites' drag (`iris_ui::reorder`): the
//! dragged tab's place stays empty while its copy follows the pointer, and let go over the tabs
//! it glides into its place.
//!
//! - Each tab reports its bounds during the drag (`on_drag_move`); crossing a tab's midline moves the dragged tab there.
//! - Swaps use FLIP: the new layout applies at once and tabs animate from their old positions.
//!   Hit testing uses the outer bounds without the animation offset, so sliding tabs do not cause flicker.
//! - Once the cursor leaves the tab strip (e.g. to drop on the right half for split view) swapping stops.
//! - Pinning by drag: while an unpinned tab is dragged a "Drop here to pin" zone shows at the top of
//!   the tab list (in place of the New tab row, so nothing shifts) or under the start of the
//!   horizontal strip. A pinned tab dragged past the end of the pinned group is unpinned there.
//!
use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, App, Context, DragMoveEvent, IntoElement, Pixels, Point, Styled, Window, div,
    prelude::*, svg,
};
use rust_i18n::t;

use crate::assets::Icon;
use crate::explorer::DropPlace;
use crate::explorer::drop_policy::{Role, Target};
use crate::reorder::Reorder;
use crate::theme;

use super::sidebar::Sidebar;
use super::{DraggedTab, Workspace};

/// The key of tab `id`'s countdown while files rest over it.
fn tab_spring_key(id: u64) -> String {
    format!("tab:{id}")
}

/// Stable tab identity, so animations survive reordering.
pub(super) fn next_tab_id() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Drag state of the tabs.
#[derive(Default)]
pub(super) struct TabDrag {
    /// Tab being dragged; dropping on the right half of the content area splits, like Arc.
    pub(super) tab: Option<usize>,
    /// The tabs' drag to reorder, by tab id: the dragged tab's place stays empty, the others
    /// slide. Shared with the sidebar, which draws the tabs in its list (`TabsSnapshot`).
    pub(super) tabs: std::rc::Rc<Reorder<u64>>,
    /// Already swapped during this mouse move; blocks further swaps until the next frame.
    moved: bool,
    /// The tabs (id, pinned) as they were when a tab drag started: the drag reorders them live,
    /// and Esc puts them back. Dropped when the drag ends.
    pub(super) tabs_origin: Option<Vec<(u64, bool)>>,
}

/// A row being dragged within the sidebar's favorites.
#[derive(Default)]
pub(super) struct FavoriteDrag {
    pub(super) pin_dragging: bool,
    moved: bool,
    pin: Option<PathBuf>,
    pin_out: bool,
    pub(super) origin: Option<PinSnapshot>,
    pub(super) rows: Reorder<PlaceRow>,
}

/// A row of the sidebar's places list, as [`FavoriteDrag::rows`] knows it across a change: a pinned
/// folder (`n`-th row of it, its folders under it when it is expanded), the Recycle Bin, the
/// Shelf's rows and the rows after the favorites, by their place.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum PlaceRow {
    Pinned(PathBuf, usize),
    Recycle,
    Shelf(usize),
    After(usize),
}

/// Both favorites lists, as saved (`Settings::favorites`, `Settings::pinned`).
#[derive(Clone, Debug)]
pub(super) struct PinSnapshot {
    pub(super) favorites: Option<Vec<std::path::PathBuf>>,
    pub(super) pinned: Vec<std::path::PathBuf>,
}

impl TabDrag {
    /// Called on each frame, before the tabs are built, so the next mouse move may swap again.
    pub(super) fn frame(&mut self) {
        self.moved = false;
        self.tabs.frame(self.tab.is_some());
    }
}

impl FavoriteDrag {
    /// Called on each frame, before the favorites are built, so the next mouse move may move
    /// one again.
    pub(super) const fn frame(&mut self) {
        self.moved = false;
    }

    pub(super) fn start(&mut self, path: PathBuf, grab: Point<Pixels>) {
        self.pin = Some(path);
        self.pin_out = false;
        self.rows.watch(grab);
    }

    pub(super) fn end(&mut self) {
        self.pin = None;
        self.pin_out = false;
        self.rows.end();
    }

    /// Whether something already moved on this mouse move.
    pub(super) const fn moved_now(&self) -> bool {
        self.moved
    }

    /// Something moved: no other move until the next frame.
    pub(super) const fn mark_moved(&mut self) {
        self.moved = true;
    }

    /// The favorite being dragged, if any.
    pub(super) fn dragged_pin(&self) -> Option<&Path> {
        self.pin.as_deref()
    }

    /// Whether the dragged favorite is outside the sidebar, where letting go removes it.
    pub(super) const fn pin_out(&self) -> bool {
        self.pin_out
    }

    /// The pointer went outside the sidebar or back over it; returns whether that changed.
    pub(super) const fn set_pin_out(&mut self, out: bool) -> bool {
        let changed = self.pin.is_some() && self.pin_out != out;
        if changed {
            self.pin_out = out;
        }
        changed
    }
}

/// Whether dragging `from` past `over` (start and length along the strip) at `pos` should move it.
/// The cursor has to cross the midline in either direction so touching an edge does not swap.
fn crosses(from: usize, over: usize, pos: f32, start: f32, len: f32) -> bool {
    let mid = start + len / 2.;
    (from < over && pos > mid) || (from > over && pos < mid)
}

impl Workspace {
    /// A tab reports its bounds during a drag: the dragged tab moves here once its midline is
    /// crossed.
    fn on_tab_drag_move(&mut self, id: u64, e: &DragMoveEvent<DraggedTab>, cx: &mut Context<Self>) {
        let Some(from) = self.tab_drag.tab else {
            return;
        };
        let Some(over) = self.tabs.iter().position(|t| t.id == id) else {
            return;
        };
        if over == from || self.tab_drag.moved {
            return;
        }
        let horizontal = self.tabs_horizontal(cx);
        let p = e.event.position;
        let b = e.bounds;
        // The cursor must be on the tab strip (within this tab on the cross axis), and among the
        // tabs: on its way up to the favorites over the sidebar, the tab stays where it is.
        let among_tabs = self
            .tab_layout
            .borrow()
            .area()
            .is_none_or(|area| area.contains(&p));
        let inside = among_tabs
            && if horizontal {
                p.y >= b.top() && p.y <= b.bottom()
            } else {
                p.x >= b.left() && p.x <= b.right()
            };
        let (pos, start, len) = if horizontal {
            (p.x, b.left(), b.size.width)
        } else {
            (p.y, b.top(), b.size.height)
        };
        if !inside || !crosses(from, over, pos.into(), start.into(), len.into()) {
            return;
        }
        self.reorder_dragged_tab(from, over, cx);
    }

    /// A tab drag starts: the tabs' order as it is, for Esc to put back.
    pub(super) fn note_tabs_origin(&mut self) {
        // Give the pointer fixed reorder targets as soon as the tab is lifted.
        self.tab_lifecycle.finish_opening();
        self.tab_drag.tabs_origin = Some(self.tabs.iter().map(|t| (t.id, t.pinned)).collect());
    }

    /// Esc during a tab drag: the tabs go back to the order (and pinned group) they had when it
    /// started, the active tab staying the active one.
    pub(super) fn restore_tabs_origin(&mut self, cx: &mut Context<Self>) {
        let Some(order) = self.tab_drag.tabs_origin.take() else {
            return;
        };
        let active = self.tabs.get(self.active).map(|t| t.id);
        let mut left = std::mem::take(&mut self.tabs);
        let mut tabs = Vec::with_capacity(left.len());
        for (id, pinned) in order {
            if let Some(ix) = left.iter().position(|t| t.id == id) {
                let mut tab = left.remove(ix);
                if tab.pinned != pinned {
                    self.animate_tab_pin(tab.id, cx);
                }
                tab.pinned = pinned;
                tabs.push(tab);
            }
        }
        // Opened while it was dragged (none can be, but none is lost either).
        tabs.extend(left);
        self.tabs = tabs;
        if let Some(ix) = active.and_then(|id| self.tabs.iter().position(|t| t.id == id)) {
            self.active = ix;
        }
        // They slide back from where they are drawn.
        self.tab_drag.tabs.moving();
        cx.notify();
    }

    fn reorder_dragged_tab(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        // A pinned tab dragged onto the tabs below the pinned group leaves the group there.
        // Otherwise pinned tabs only reorder among themselves, the others below them.
        let unpin = self.tabs.get(from).is_some_and(|t| t.pinned)
            && self.tabs.get(to).is_some_and(|t| !t.pinned);
        if unpin {
            let id = self.tabs[from].id;
            self.animate_tab_pin(id, cx);
            self.tabs[from].pinned = false;
            cx.notify();
        }
        let to = self.clamp_move(from, to);
        if to == from {
            return;
        }
        // The tabs that move slide from where they are drawn (a tab still sliding from the last
        // swap goes on from where it is).
        self.tab_drag.tabs.moving();
        self.move_tab(from, to, cx);
        self.tab_drag.tab = Some(to);
        self.tab_drag.moved = true;
    }

    /// The folder files dropped on tab `ix` go into: what its active side shows, unless a page
    /// (Home, Settings, the Recycle Bin) covers it.
    pub(super) fn tab_drop_folder(&self, ix: usize, cx: &App) -> Option<PathBuf> {
        let view = self.tabs.get(ix)?.view();
        if self.page_icon(view.entity_id()).is_some() {
            return None;
        }
        view.read(cx).current_path().map(Path::to_path_buf)
    }

    /// While an unpinned tab is being dragged: the drop zone that pins it. The caller places it.
    pub(super) fn pin_drop_zone(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        let from = self.tab_drag.tab?;
        if self.tabs.get(from).is_none_or(|t| t.pinned) {
            return None;
        }
        Some(pin_zone(cx.listener(
            |this, dragged: &DraggedTab, _, cx| {
                this.drop_tab_to_pin(dragged, cx);
            },
        )))
    }

    /// A tab dropped on the pin zone: pins it (at the end of the pinned group).
    fn drop_tab_to_pin(&mut self, dragged: &DraggedTab, cx: &mut Context<Self>) {
        // The tab may already have moved during the drag; use its current index.
        let from = self.tab_drag.tab.take().unwrap_or(dragged.ix);
        if self.tabs.get(from).is_some_and(|t| !t.pinned) {
            self.toggle_pin(from, cx);
        }
        cx.notify();
    }
}

/// The drop zone that pins a dragged tab (`on_drop` pins it), in place of the Tabs heading or
/// floating under the strip on top.
fn pin_zone(
    on_drop: impl Fn(&DraggedTab, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id("tab-pin-drop")
        .debug_selector(|| "tab-pin-drop".to_owned())
        .h(theme::h_row_side())
        .flex()
        .flex_none()
        .items_center()
        .gap(theme::s_8())
        .px(theme::s_8())
        .rounded(theme::r_8())
        .border_1()
        .border_dashed()
        .border_color(theme::signal_line())
        .bg(theme::signal_wash())
        .text_color(theme::text())
        .child(
            svg()
                .path(Icon::Pin.path())
                .size(theme::icon())
                .flex_none()
                .text_color(theme::signal()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(t!("sidebar.drop_to_pin_tab").into_owned()),
        )
        .drag_over::<DraggedTab>(|s, _, _, _| s.border_color(theme::signal()))
        .on_drop(on_drop)
}

/// The tabs in the sidebar: the drag that reorders them and the drops they take. The tabs' order
/// and drag stay with the window, which the strip on top shares.
impl Sidebar {
    /// Tab `ix` as a place that takes file drags (from Iris or from Windows): a tab showing a
    /// folder drops into it, as a folder does, and one showing a page takes nothing. Either comes
    /// forward after a pause when it isn't the active tab, so the list shows where they go.
    pub(super) fn tab_drop_place(&self, ix: usize) -> DropPlace {
        let tabs = &self.props.tabs;
        let active = ix == tabs.active;
        let tab = &tabs.rows[ix];
        let runs = crate::spring::Target::Tab {
            workspace: self.workspace.clone(),
            view: tab.view.clone(),
        };
        let place = match tab.drop_folder.clone() {
            Some(dest) => DropPlace::folder(dest, Role::Tab { active }, runs),
            None => DropPlace::new(Target::TabPage { active }, runs),
        };
        place.key(tab_spring_key(tab.id)).tab_id(tab.id)
    }

    /// While an unpinned tab is being dragged: the drop zone that pins it, in place of the Tabs
    /// heading.
    pub(super) fn pin_drop_zone(&self) -> Option<gpui::Stateful<gpui::Div>> {
        let tabs = &self.props.tabs;
        let from = tabs.dragged?;
        if tabs.rows.get(from).is_none_or(|t| t.pinned) {
            return None;
        }
        Some(pin_zone(self.on_window(
            |this, dragged: &DraggedTab, _, cx| {
                this.drop_tab_to_pin(dragged, cx);
            },
        )))
    }

    /// Wraps a tab: reports drag bounds, slides recently moved tabs from their old position, and
    /// leaves the dragged tab's place empty (its copy follows the pointer), as the favorites do.
    pub(super) fn tab_drag_shell(
        &self,
        ix: usize,
        row: impl IntoElement + Styled + 'static,
    ) -> AnyElement {
        let tabs = &self.props.tabs;
        let id = tabs.rows[ix].id;
        let lifted = tabs.reorder.is_lifted(&id);
        // Sliding from its old place: only the drawing moves, so the row is the same element
        // while it slides and afterwards (a click across the end of the slide still lands), and
        // the slot around it reports where the tab is laid out.
        let inner = tabs.reorder.item(
            id,
            crate::reorder::draggable(row, lifted).into_any_element(),
        );
        div()
            .id(("tab-slot", ix))
            .relative()
            .child(super::tabmove::slot_recorder(&tabs.layout, id))
            .on_drag_move(self.on_window(
                move |this, e: &DragMoveEvent<DraggedTab>, _: &mut Window, cx| {
                    this.on_tab_drag_move(id, e, cx);
                },
            ))
            // Let go over the tabs: its position was already updated during the drag, so it only
            // glides into its place. Taken by the slot, which is there for its own tab too (the
            // dragged tab is hidden, and a hidden tab takes no drop).
            .on_drop(self.on_window(|this, _: &DraggedTab, window, cx| {
                if let Some(tab) = this.tab_drag.tab.take().and_then(|ix| this.tabs.get(ix)) {
                    this.tab_drag
                        .tabs
                        .settle(tab.id, window.mouse_position(), 1.);
                }
                cx.notify();
            }))
            .child(inner)
            .into_any_element()
    }
}

#[cfg(test)]
impl Workspace {
    /// Where tab `ix` slides in from (its offset from its place), while it slides.
    pub(crate) fn tab_slide_from_for_test(&self, ix: usize) -> Option<(f32, f32)> {
        self.tab_drag.tabs.sliding_from(&self.tabs.get(ix)?.id)
    }

    /// Whether tab `ix` is the one lifted by a drag (its place left empty).
    pub(crate) fn tab_lifted_for_test(&self, ix: usize) -> bool {
        self.tabs
            .get(ix)
            .is_some_and(|tab| self.tab_drag.tabs.is_lifted(&tab.id))
    }
}

#[cfg(test)]
mod tests {
    use super::crosses;

    #[test]
    fn swaps_only_past_the_midline() {
        // Dragging forward swaps only past the next tab's midline.
        assert!(!crosses(0, 1, 40., 32., 30.));
        assert!(crosses(0, 1, 48., 32., 30.));
        // Dragging backward swaps only past the previous tab's midline.
        assert!(!crosses(2, 1, 50., 32., 30.));
        assert!(crosses(2, 1, 46., 32., 30.));
    }
}
