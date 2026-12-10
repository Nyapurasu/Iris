//! A favorite being dragged: its copy under the pointer, where it is let go, and letting it
//! go outside the sidebar, which takes it off the favorites with Undo on a toast.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, Bounds, Context, DispatchPhase, DragMoveEvent, Entity, MouseButton,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, Window, canvas, div, prelude::*, px,
};
use rust_i18n::t;

use super::{DraggedPin, Sidebar};
use crate::assets::Icon;
use crate::settings::{PinSlot, SettingsStore};
use crate::theme::{self, UiFont as _};
use crate::workspace::Workspace;
use crate::workspace::pindrop;

/// The dragged row and the removal cue when the pointer leaves the sidebar.
pub(super) struct PinPreview {
    pin: DraggedPin,
    workspace: gpui::WeakEntity<Workspace>,
}

/// How opaque a dragged favorite is drawn outside the sidebar, where letting go removes it.
const PIN_OUT_OPACITY: f32 = 0.6;

/// The trash badge on the corner of a dragged favorite that would be removed if let go.
fn remove_badge() -> AnyElement {
    div()
        .debug_selector(|| "pin-remove-cue".to_owned())
        .absolute()
        .top(-theme::s_6())
        .right(-theme::s_6())
        .size(theme::s_20())
        .flex()
        .items_center()
        .justify_center()
        .rounded(theme::R_FULL)
        .bg(theme::overlay())
        .border_1()
        .border_color(theme::danger())
        .shadow(theme::elev_tooltip())
        .child(crate::assets::tinted(
            Icon::Trash,
            theme::icon_sm(),
            theme::danger(),
        ))
        .into_any_element()
}

impl Render for PinPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let out = self
            .workspace
            .upgrade()
            .is_some_and(|ws| ws.read(cx).sidebar.read(cx).favorite_drag.pin_out());
        div()
            .debug_selector(|| "pin-drag-row".to_owned())
            .relative()
            .h(theme::h_row_side())
            .max_w(theme::scaled_px(280.))
            .px(theme::s_8())
            .flex()
            .items_center()
            .gap(theme::s_8())
            .rounded(theme::r_8())
            .bg(theme::overlay())
            .shadow(theme::elev_float())
            .ui_font()
            .text_color(theme::text())
            .child(crate::assets::tinted(
                self.pin.icon,
                theme::icon(),
                theme::text_muted(),
            ))
            .child(div().min_w_0().truncate().child(self.pin.label.clone()))
            .when(out, |row| {
                row.opacity(PIN_OUT_OPACITY).child(remove_badge())
            })
    }
}

/// Starts a pin drag, taken hold of at `grab`: records it (an empty list needs a drop target, and
/// the sidebar watches for it leaving) and returns the drag preview.
pub(super) fn start_pin_drag(
    workspace: &gpui::WeakEntity<Workspace>,
    dragged: &DraggedPin,
    grab: Point<Pixels>,
    cx: &mut App,
) -> Entity<PinPreview> {
    let _ = workspace.update(cx, |ws, cx| {
        let settings = &SettingsStore::global(cx).read(cx).settings;
        let origin = super::super::tabdrag::PinSnapshot {
            favorites: settings.favorites.clone(),
            pinned: settings.pinned.clone(),
        };
        ws.sidebar.update(cx, |s, cx| {
            let drag = &mut s.favorite_drag;
            drag.pin_dragging = true;
            drag.start(dragged.path.clone(), grab);
            drag.origin = Some(origin);
            cx.notify();
        });
        cx.notify();
    });
    cx.new(|_| PinPreview {
        pin: dragged.clone(),
        workspace: workspace.clone(),
    })
}

/// Whether a dragged favorite at `at` is outside the sidebar drawn at `sidebar` (left or right of
/// its column, or out of the window), where letting go removes it.
fn pin_outside(sidebar: Bounds<Pixels>, at: Point<Pixels>, window: gpui::Size<Pixels>) -> bool {
    at.x < sidebar.left() || at.x > sidebar.right() || at.y < px(0.) || at.y > window.height
}

/// Whether letting go of a dragged favorite at `at` removes it: outside the sidebar, but not over
/// the tab area (`tabs`), which takes no favorite and where the drag ends as dropped nowhere, so
/// the favorite goes back (#548).
fn pin_removed(
    sidebar: Bounds<Pixels>,
    tabs: Option<Bounds<Pixels>>,
    at: Point<Pixels>,
    window: gpui::Size<Pixels>,
) -> bool {
    pin_outside(sidebar, at, window) && !tabs.is_some_and(|tabs| tabs.contains(&at))
}

/// A favorite dragged out of the sidebar and let go: what Undo puts back.
#[derive(Clone)]
pub(super) struct RemovedFavorite {
    path: PathBuf,
    /// Its slot on the tiles or in the list.
    slot: PinSlot,
    /// The name the user gave it (#259), which removing forgets.
    name: Option<String>,
}

impl Workspace {
    /// Over a row or heading, the drag already placed the favorite as the pointer moved.
    pub(super) fn drop_pin_in_list(&mut self, cx: &mut Context<Self>) {
        self.sidebar.update(cx, |s, _| {
            let drag = &mut s.favorite_drag;
            drag.pin_dragging = false;
            drag.origin = None;
            drag.end();
        });
        pindrop::clear(cx);
        cx.notify();
    }

    /// Moves a pin to `slot` and saves the new order, without ending the drag.
    pub(in crate::workspace) fn move_pin(
        &mut self,
        path: &Path,
        slot: crate::settings::PinSlot,
        cx: &mut Context<Self>,
    ) {
        let places = Arc::clone(&self.active_view().read(cx).places);
        SettingsStore::global(cx).update(cx, |s, cx| {
            s.update(|st| st.place_pin(path, slot, &places), cx);
        });
        cx.notify();
    }

    /// Moves a dragged favorite when it crosses the target row's midpoint.
    /// The Favorites heading and Recycle Bin act as the first and last position.
    pub(super) fn pin_over_list(
        &mut self,
        at: usize,
        e: &DragMoveEvent<DraggedPin>,
        cx: &mut Context<Self>,
    ) {
        self.reorder_favorite(at, false, e, cx);
    }

    pub(super) fn pin_over_row(
        &mut self,
        at: usize,
        e: &DragMoveEvent<DraggedPin>,
        cx: &mut Context<Self>,
    ) {
        self.reorder_favorite(at, true, e, cx);
    }

    fn reorder_favorite(
        &mut self,
        at: usize,
        row: bool,
        e: &DragMoveEvent<DraggedPin>,
        cx: &mut Context<Self>,
    ) {
        if !e.bounds.contains(&e.event.position) || self.sidebar.read(cx).favorite_drag.moved_now()
        {
            return;
        }
        let path = e.drag(cx).path.clone();
        let settings = &SettingsStore::global(cx).read(cx).settings;
        let paths = settings.favorite_rows(&self.active_view().read(cx).places);
        let Some(from) = paths.iter().position(|p| iris_core::path::same(p, &path)) else {
            return;
        };
        let to = at.min(paths.len() - 1);
        if from == to {
            return;
        }
        if row {
            let middle = e.bounds.center().y;
            let y = e.event.position.y;
            if (from < to && y <= middle) || (from > to && y >= middle) {
                return;
            }
        }
        self.sidebar.read(cx).favorite_drag.rows.moving();
        self.move_pin(&path, PinSlot::Row(to), cx);
        self.sidebar.update(cx, |s, _| s.favorite_drag.mark_moved());
        pindrop::clear(cx);
    }

    /// The dragged favorite was let go outside the sidebar: it leaves the favorites.
    fn drop_pin_outside(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self
            .sidebar
            .read(cx)
            .favorite_drag
            .dragged_pin()
            .map(Path::to_path_buf)
        else {
            return;
        };
        self.sidebar
            .update(cx, |s, _| s.favorite_drag.pin_dragging = false);
        self.sidebar.update(cx, |s, _| s.favorite_drag.end());
        pindrop::clear(cx);
        // It may have become a list entry or a tile on its way out, moving others: the order
        // goes back to how it was, so Undo puts it back where the drag started.
        self.restore_pins(cx);
        self.remove_favorite(&path, cx);
    }

    /// The drag ended where nothing took it (This PC, the tabs, a folder outside the sidebar): the
    /// favorite goes back where it was when the drag started.
    fn end_pin_drag_nowhere(&mut self, cx: &mut Context<Self>) {
        if !self.sidebar.read(cx).favorite_drag.pin_dragging {
            return;
        }
        self.sidebar
            .update(cx, |s, _| s.favorite_drag.pin_dragging = false);
        self.sidebar.update(cx, |s, _| s.favorite_drag.end());
        pindrop::clear(cx);
        self.restore_pins(cx);
        cx.notify();
    }

    /// Puts the favorites back the way they were when the drag started (`FavoriteDrag::origin`).
    pub(in crate::workspace) fn restore_pins(&mut self, cx: &mut Context<Self>) {
        let Some(origin) = self
            .sidebar
            .update(cx, |s, _| s.favorite_drag.origin.take())
        else {
            return;
        };
        // The rows slide back with it.
        self.sidebar.read(cx).favorite_drag.rows.moving();
        SettingsStore::global(cx).update(cx, |s, cx| {
            s.update(
                |st| {
                    st.favorites = origin.favorites;
                    st.pinned = origin.pinned;
                },
                cx,
            );
        });
        cx.notify();
    }

    /// Takes `path` off the favorites (tiles or list) and offers Undo on a toast for a while.
    fn remove_favorite(&mut self, path: &Path, cx: &mut Context<Self>) {
        let places = Arc::clone(&self.active_view().read(cx).places);
        let (slot, name) = {
            let settings = &SettingsStore::global(cx).read(cx).settings;
            let slot = settings
                .tiles(&places)
                .iter()
                .position(|p| p == path)
                .map(PinSlot::Tile)
                .or_else(|| {
                    settings
                        .pinned
                        .iter()
                        .position(|p| p == path)
                        .map(PinSlot::List)
                });
            let name = settings.favorite_name(path).map(str::to_owned);
            (slot, name)
        };
        let Some(slot) = slot else {
            return;
        };
        SettingsStore::global(cx).update(cx, |s, cx| {
            s.update(|st| st.unpin(path, &places), cx);
        });
        // The toast shows where all the others do, with Undo (the file list's notice).
        let removed = RemovedFavorite {
            path: path.to_path_buf(),
            slot,
            name,
        };
        let workspace = cx.entity().downgrade();
        let text = t!("sidebar.favorite_removed").into_owned();
        self.active_view().update(cx, |view, cx| {
            view.notice.text = Some(text.clone());
            view.notice.actions = vec![crate::explorer::NoticeAction {
                text,
                label: t!("toast.undo").into_owned().into(),
                run: std::rc::Rc::new(move |cx| {
                    let _ = workspace.update(cx, |ws, cx| ws.undo_favorite_removal(&removed, cx));
                }),
            }];
            cx.notify();
        });
        cx.notify();
    }

    /// Undo on the toast: the favorite goes back to its slot, with its name.
    fn undo_favorite_removal(&mut self, removed: &RemovedFavorite, cx: &mut Context<Self>) {
        let places = Arc::clone(&self.active_view().read(cx).places);
        SettingsStore::global(cx).update(cx, |s, cx| {
            s.update(
                |st| {
                    st.insert_pin(&removed.path, removed.slot, &places);
                    if let Some(name) = removed.name.clone() {
                        st.favorite_names
                            .insert(crate::place_names::key(&removed.path), name);
                    }
                },
                cx,
            );
        });
        cx.notify();
    }
}

impl Sidebar {
    /// While a favorite is dragged: watches the pointer anywhere in the window. Outside the
    /// sidebar (`bounds`, this element's) the dragged copy shows it would be removed, and letting
    /// go there removes it, unless it is over a place that takes drops (any folder, the list's
    /// background, the shelf, Back: the drop policy's [`crate::explorer::favorite_leaves_at`]).
    /// Removing it there would look like the drop went wrong (#16), so it goes back where it was
    /// instead. Nothing takes a dragged favorite, so that is all a drop outside does.
    pub(super) fn pin_out_watch(&self, cx: &App) -> Option<AnyElement> {
        if !self.favorite_drag.pin_dragging || !cx.has_active_drag() {
            return None;
        }
        let workspace = self.workspace.clone();
        let layout = Rc::clone(&self.props.tabs.layout);
        Some(
            canvas(
                |_, _, _| (),
                move |sidebar, (), window, _| {
                    // The mouse stays captured by the window during a drag: moves and the release
                    // past its edge arrive here too. Heard in the capture phase, before anything
                    // under the pointer could keep the event to itself.
                    let mover = workspace.clone();
                    let ender = workspace.clone();
                    let tabs = Rc::clone(&layout);
                    window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                        if phase != DispatchPhase::Capture {
                            return;
                        }
                        let area = layout.borrow().area();
                        let out = pin_removed(sidebar, area, e.position, window.viewport_size());
                        // The folders under the pointer report themselves during this same move,
                        // after this listener: once it has been handled, it is known whether one
                        // is there.
                        let (mover, at) = (mover.clone(), e.position);
                        cx.defer(move |cx| {
                            let out = out && crate::explorer::favorite_leaves_at(at, cx);
                            let _ = mover.update(cx, |ws, cx| {
                                if ws
                                    .sidebar
                                    .update(cx, |s, _| s.favorite_drag.set_pin_out(out))
                                {
                                    cx.notify();
                                }
                            });
                        });
                    });
                    window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
                        // A cancelled press (`press_guard.rs`) was released nowhere.
                        if phase != DispatchPhase::Capture
                            || e.button != MouseButton::Left
                            || crate::press_guard::is_cancel(e)
                            || !pin_removed(
                                sidebar,
                                tabs.borrow().area(),
                                e.position,
                                window.viewport_size(),
                            )
                            // Over a place that takes drops (as the last move found): the
                            // favorite stays, as the drop policy says.
                            || !crate::explorer::favorite_leaves_at(e.position, cx)
                        {
                            return;
                        }
                        let _ = workspace.update(cx, Workspace::drop_pin_outside);
                    });
                    // Let go anywhere else (in the sidebar, not on a place that takes it): once
                    // the drops have run, the favorite goes back where it was and nothing the drag
                    // showed stays behind.
                    window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                        if phase != DispatchPhase::Capture || e.button != MouseButton::Left {
                            return;
                        }
                        let ender = ender.clone();
                        cx.defer(move |cx| {
                            let _ = ender.update(cx, Workspace::end_pin_drag_nowhere);
                        });
                    });
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_favorite_is_out_once_past_the_sidebars_column() {
        let sidebar = Bounds::new(gpui::point(px(0.), px(80.)), gpui::size(px(240.), px(700.)));
        let window = gpui::size(px(1200.), px(900.));
        let at = |x: f32, y: f32| gpui::point(px(x), px(y));
        assert!(
            !pin_outside(sidebar, at(120., 400.), window),
            "over the sidebar"
        );
        assert!(
            !pin_outside(sidebar, at(120., 20.), window),
            "over the rows above it (Home), in its column"
        );
        assert!(
            pin_outside(sidebar, at(241., 400.), window),
            "over the content"
        );
        assert!(
            pin_outside(sidebar, at(-5., 400.), window),
            "left of the window"
        );
        assert!(
            pin_outside(sidebar, at(120., 910.), window),
            "below the window"
        );
    }
}
