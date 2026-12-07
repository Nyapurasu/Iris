//! The Favorites section: its heading, the tiles' grid and the list under it with the
//! Recycle Bin, the places there that take dropped files, and renaming a favorite (#259).

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnimationExt, AnyElement, App, Bounds, ClickEvent, Context, DragMoveEvent, Entity,
    Focusable as _, MouseButton, MouseDownEvent, Pixels, SharedString, Subscription, Window,
    anchored, canvas, deferred, div, point, prelude::*, svg,
};
use rust_i18n::t;

use super::pin_drag::start_pin_drag;
use super::sections::{section_id, section_rule};
use super::tiles::{TileLayout, tile_height, tile_icon_size};
use super::{
    DraggedPin, FileDropTarget as _, MoreFavoritesMode, Sidebar, SidebarAction, display_name,
    place_icon,
};
use crate::a11y::A11yExt as _;
use crate::assets::Icon;
use crate::explorer::drop_policy::{Role, Target as DropTarget};
use crate::explorer::{Added, DropPlace, Edges, Look, TakesDrops as _};
use crate::settings::{PinSlot, SettingsStore, SidebarSection};
use crate::shell::Place;
use crate::text_input::{InputEvent, TextInput};
use crate::theme;
use crate::workspace::pindrop::{self, PinArea, PinDrops as _};
use crate::workspace::tabdrag::PlaceRow;
use crate::workspace::{DraggedTab, Workspace};

/// Fixed 2 rows x 3 columns: up to 5 favorites plus the 6th "more" bookmark directory tile.
const MAX_GRID_TILES: usize = 5;
const HOVER_TILE: u8 = 1;
const HOVER_BRIDGE: u8 = 2;
const HOVER_MENU: u8 = 4;
const HOVER_SUBMENU: u8 = 8;

impl Sidebar {
    /// Pinned list row: draggable, flashes when just added. A folder or tab dragged over its top or
    /// bottom edge goes in above or below it (`workspace/pindrop.rs`).
    fn pin_list_row(
        &self,
        ix: usize,
        path: &Path,
        label: String,
        row: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let workspace = self.workspace.clone();
        let dragged = DraggedPin {
            path: path.to_path_buf(),
            label: label.into(),
            icon: Icon::Folder,
            from_tile: false,
            look: None,
        };
        // Over this row, or over the "Pinned" heading (first in the list).
        let mark = match (self.pin_target.slot(), self.pin_target.mark()) {
            (Some(_), Some(m)) if m.area == PinArea::List && m.ix == ix => {
                Some(pindrop::insertion_mark(false, m.before))
            }
            (Some(PinSlot::List(0)), None) if ix == 0 => Some(pindrop::insertion_mark(false, true)),
            _ => None,
        };
        // The favorite being dragged, a list entry now: its row is the gap where it would land.
        let gap = self.favorite_drag.pin_dragging
            && cx.has_active_drag()
            && !self.favorite_drag.is_tile_now()
            && self.favorite_drag.dragged_pin() == Some(path);
        let row = div()
            .id(SharedString::from(format!("pin-row-{}", path.display())))
            .debug_selector(move || format!("pin-row-{ix}"))
            .relative()
            .rounded(theme::r_8())
            .when(gap, |d| {
                // Where it lands, drawn like the block that showed the list takes it.
                // A row's height with its border, so the rows under it don't move when it opens.
                d.debug_selector(|| "pin-row-gap".to_owned())
                    .h(theme::h_row_side())
                    .overflow_hidden()
                    .mx(theme::s_4())
                    .border_1()
                    .border_dashed()
                    .border_color(theme::signal_line())
                    .bg(theme::signal_wash())
            })
            .child(if gap {
                div().invisible().child(row).into_any_element()
            } else {
                row
            })
            .children(mark)
            .with_file_drop(Workspace::favorite_drop_place(path, false, ix, self.workspace.clone()), cx)
            .on_drag_move(
                self.on_window(move |this, e: &DragMoveEvent<DraggedTab>, _, cx| {
                    this.pin_hover(PinArea::List, ix, e, cx);
                }),
            )
            // A favorite dragged over the list (a tile taken out of the grid, or another entry)
            // takes this row's place at once, the rows making room: no insertion line.
            .on_drag_move(
                self.on_window(move |this, e: &DragMoveEvent<DraggedPin>, _, cx| {
                    this.pin_over_row(ix, e, cx);
                }),
            )
            .with_pin_drops(&self.workspace)
            .on_drag(dragged, move |dragged, grab, _, cx| {
                start_pin_drag(&workspace, dragged, grab, cx)
            })
            .on_drop(self.on_window(move |this, dragged: &DraggedPin, window, cx| {
                this.drop_pin_in_list(dragged, ix, window, cx);
            }));
        match crate::workspace::pin_flash(path) {
            // Just pinned here: background fades out from the accent color.
            Some(serial) => row
                .with_animation(
                    ("pin-flash", serial as usize),
                    crate::motion::transition(crate::motion::FLASH),
                    |el, t| el.bg(theme::blend(theme::signal_wash(), theme::clear(), t)),
                )
                .into_any_element(),
            None => row.into_any_element(),
        }
    }

    /// While a tile is dragged: a block under the Favorites heading, where it goes into the list.
    fn list_drop_block(&self, _cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("pin-list-drop")
            .debug_selector(|| "pin-list-drop".to_owned())
            // A row's height, as the gap it turns into: not squeezed by the list.
            .flex_none()
            .h(theme::h_row_side())
            .mx(theme::s_4())
            .flex()
            .items_center()
            .justify_center()
            .rounded(theme::r_8())
            .border_1()
            .border_dashed()
            .border_color(theme::signal_line())
            .bg(theme::signal_wash())
            .text_size(theme::fs_12())
            .text_color(theme::text())
            .child(t!("sidebar.drop_to_list").into_owned())
            .on_drag_move(self.on_window(|this, e: &DragMoveEvent<DraggedPin>, _, cx| {
                this.pin_over_list(0, e, cx);
            }))
            .on_drop(self.on_window(|this, dragged: &DraggedPin, window, cx| {
                this.drop_pin_in_list(dragged, 0, window, cx);
            }))
            .into_any_element()
    }

    /// A favorite taken from the list is dragged: the tiles show they take it.
    pub(super) fn list_invites_tiles(&self, cx: &App) -> bool {
        self.favorite_drag.pin_dragging
            && cx.has_active_drag()
            && self.favorite_drag.pin_from_list()
            && !self.favorite_drag.started_on_tile()
    }

    /// The places of the window's active pane, which the favorites are named and drawn from.
    pub(super) fn places<'a>(&self, cx: &'a App) -> &'a [Place] {
        self.props
            .view
            .as_ref()
            .map_or(&[][..], |view| &*view.read(cx).places)
    }

    /// The favorites shown as tiles: the user's list, or six common folders by default.
    pub(in crate::workspace) fn favorites(&self, cx: &App) -> Vec<(PathBuf, String, Icon)> {
        // Read only: the settings exist by the time the sidebar draws (memory-only in tests).
        let store = SettingsStore::try_global(cx);
        let default = crate::settings::Settings::default();
        let settings = store.as_ref().map_or(&default, |s| &s.read(cx).settings);
        tiles_of(settings, self.places(cx))
    }

    /// Pins section: the "Favorites" heading, then what it owns (#648): the draggable tiles, and
    /// the list below them: favorites whose name doesn't fit on a tile (#174), then the pinned
    /// folders.
    #[expect(
        clippy::too_many_lines,
        reason = "the heading, the tiles and the list, each with its drops, read top to bottom"
    )]
    pub(super) fn render_pins(
        &self,
        current: Option<&Path>,
        cx: &mut Context<Self>,
    ) -> (Vec<AnyElement>, Option<usize>) {
        let settings = &SettingsStore::global(cx).read(cx).settings;
        let pinned = settings.pinned.clone();
        let recycle_pinned = settings.recycle_pinned;
        let home_hidden = settings.is_hidden(SidebarSection::Home);
        // Collapsed, Favorites keeps only its heading: the tiles go with the list (#648).
        let collapsed = settings.is_collapsed(SidebarSection::Favorites);
        // Hidden (#323, #463): Favorites takes its tiles and its list (with the Recycle Bin) with
        // it; hiding Home only removes the Home row. The Shelf has its own switch.
        let list_hidden = settings.is_hidden(SidebarSection::Favorites);
        let favorites = if list_hidden {
            Vec::new()
        } else {
            self.favorites(cx)
        };
        // A tile being dragged: the list shows it can go down there (a block under the tiles,
        // the heading shown for it even with nothing listed). Over the list it becomes a row, its
        // gap drawn like the block. A list entry dragged up onto the tiles shows nothing here:
        // the list only closes its gap.
        let tile_dragged = !list_hidden
            && self.favorite_drag.pin_dragging
            && cx.has_active_drag()
            && self.favorite_drag.is_tile_now()
            && self.favorite_drag.started_on_tile();
        let has_groups = !settings.favorite_groups.is_empty();
        // Nothing to head (no tile, no row, nothing dragged to the list): no heading, and no
        // placeholder text. "Add to favorites" makes it appear.
        let heading = !list_hidden
            && (!favorites.is_empty()
                || has_groups
                || !pinned.is_empty()
                || recycle_pinned
                || tile_dragged);
        // Collapsed to its heading: the tiles, the list and the Shelf under it are not drawn.
        let folded = heading && collapsed;
        // The current folder is a favorite on show: its own row or tile is the selected one (#424).
        let at_favorite = !list_hidden
            && !folded
            && current.is_some_and(|here| {
                favorites
                    .iter()
                    .take(MAX_GRID_TILES)
                    .any(|(p, ..)| p.as_path() == here)
                    || pinned.iter().any(|p| p.as_path() == here)
            });
        self.fav_here.set(at_favorite);
        // Slots count every favorite, tiles or rows: drops and the saved order use them.
        let tile_count = favorites.len().min(MAX_GRID_TILES);
        let layout = self.tile_layout(MAX_GRID_TILES + 1);
        let mut tiles: Vec<AnyElement> = Vec::new();
        // Folded away, the tiles aren't drawn, nor their custom icons asked for.
        if !folded && heading {
            let shown: Vec<_> = favorites.into_iter().take(MAX_GRID_TILES).collect();
            let custom = self.favorite_icons(&shown, tile_icon_size(layout.large()), cx);
            for (ix, ((path, label, icon), custom)) in shown.into_iter().zip(custom).enumerate() {
                let here = current == Some(path.as_path());
                let cell = tiles.len();
                let tile = self.render_tile(ix, &path, label, (icon, custom), here, layout, cx);
                tiles.push(self.tile_drag_shell(ix, cell, &path, tile, cx));
            }
            while tiles.len() < MAX_GRID_TILES {
                tiles.push(div().h(tile_height(layout.large())).into_any_element());
            }
            tiles.push(self.render_favorites_more_tile(layout, cx));
        }
        let mut pinned_rows = Vec::new();
        let mut pinned_keys: Vec<PlaceRow> = Vec::new();
        let listed: &[PathBuf] = if list_hidden || folded { &[] } else { &pinned };
        // Named and drawn as on a tile: a drive is "Local Disk (C:)" with its icon, not "C:\"
        // with a folder's (#371). Named first, with the places and the names borrowed rather than
        // copied on every frame: drawing the rows needs `cx` to itself.
        let looks: Vec<(String, Option<Icon>)> = {
            let settings = &SettingsStore::global(cx).read(cx).settings;
            let places = self.places(cx);
            listed
                .iter()
                .map(|path| {
                    let label = settings
                        .favorite_names
                        .get(&crate::place_names::key(path))
                        .cloned()
                        .unwrap_or_else(|| favorite_default(&settings.place_names, places, path));
                    let icon = places
                        .iter()
                        .find(|p| p.path == *path)
                        .map(|p| place_icon(p.kind));
                    (label, icon)
                })
                .collect()
        };
        for (ix, (path, (label, icon))) in listed.iter().zip(looks).enumerate() {
            let row_at = pinned_rows.len();
            self.render_tree(
                path,
                label.clone(),
                None,
                icon,
                0,
                None,
                current,
                true,
                &mut pinned_rows,
                cx,
            );
            // The list row itself (not its expanded children) is draggable: reorder or drop onto tiles.
            let row = pinned_rows.remove(row_at);
            pinned_rows.insert(row_at, self.pin_list_row(ix, path, label, row, cx));
            pinned_keys
                .extend((0..pinned_rows.len() - row_at).map(|n| PlaceRow::Pinned(path.clone(), n)));
        }
        let mut out = Vec::new();
        // The Recycle Bin is pinned by default and always sits last; it cannot be dragged. A
        // favorite or folder dragged over it goes in last in the list, just above it.
        if recycle_pinned && !list_hidden && !folded {
            let end = pinned.len();
            // Its own mark, or none: a pinned row's bottom edge marks that row instead.
            let marked = self.pin_target.slot() == Some(PinSlot::List(end))
                && self
                    .pin_target
                    .mark()
                    .is_none_or(|m| m.area == PinArea::List && m.ix == end);
            pinned_rows.push(
                div()
                    .id("recycle-drop")
                    .debug_selector(|| "recycle-drop".to_owned())
                    .relative()
                    .child(self.render_recycle_row(cx))
                    .when(marked, |d| d.child(pindrop::insertion_mark(false, true)))
                    // Files let go on it are recycled (Shift: deleted); folders at its edges join
                    // the favorites above it.
                    .with_file_drop(Workspace::recycle_drop_place(end, self.workspace.clone()), cx)
                    .on_drag_move(
                        self.on_window(move |this, e: &DragMoveEvent<DraggedPin>, _, cx| {
                            this.pin_over_list(end, e, cx);
                        }),
                    )
                    .on_drag_move(
                        self.on_window(move |this, e: &DragMoveEvent<DraggedTab>, _, cx| {
                            this.pin_hover_at(PinSlot::List(end), e, cx);
                        }),
                    )
                    .with_pin_drops(&self.workspace)
                    .on_drop(self.on_window(move |this, dragged: &DraggedPin, window, cx| {
                        this.drop_pin_in_list(dragged, end, window, cx);
                    }))
                    .into_any_element(),
            );
            pinned_keys.push(PlaceRow::Recycle);
        }
        if heading {
            // Under the Home row a rule sets Favorites apart from it, as above the other sections;
            // with Home hidden nothing is above the heading, so no rule.
            if !home_hidden {
                out.push(section_rule(section_id(SidebarSection::Favorites).0));
            }
            out.push(
                self.section_header(SidebarSection::Favorites, collapsed, Vec::new(), cx)
                    // A folder or tab goes first in the list; with the list collapsed, or no
                    // folder pinned and no Recycle Bin row to show the spot above, the heading
                    // itself shows it (one mark, where it lands).
                    .when(
                        (collapsed || (pinned.is_empty() && !recycle_pinned))
                            && self.pin_target.slot() == Some(PinSlot::List(0)),
                        |d| d.child(pindrop::insertion_mark(false, false)),
                    )
                    .on_drag_move(self.on_window(|this, e: &DragMoveEvent<DraggedTab>, _, cx| {
                        this.pin_hover_at(PinSlot::List(0), e, cx);
                    }))
                    .drop_target(Workspace::favorites_gap_place(
                        PinSlot::List(0),
                        "fav-heading", self.workspace.clone()))
                    .on_drag_move(self.on_window(|this, e: &DragMoveEvent<DraggedPin>, _, cx| {
                        this.pin_over_list(0, e, cx);
                    }))
                    .with_pin_drops(&self.workspace)
                    // Dropping on the heading puts it first in the list.
                    .on_drop(self.on_window(|this, dragged: &DraggedPin, window, cx| {
                        this.drop_pin_in_list(dragged, 0, window, cx);
                    }))
                    .into_any_element(),
            );
        }
        // Collapsed to its heading: the tiles, the list and the Shelf under it go. The block
        // stays, under the heading, for a tile taken before it folded.
        if folded {
            // No grid to keep still or snap to; drawn again, it starts afresh.
            self.tile_rows.set(0);
            self.grid_height.set(None);
            if tile_dragged {
                out.push(self.list_drop_block(cx));
            }
            return (out, None);
        }
        // What the heading owns from here on: expanded, it drops in under it.
        let start = out.len();
        if list_hidden {
            // No grid to keep still or snap to; drawn again, it starts afresh.
            self.tile_rows.set(0);
            self.grid_height.set(None);
        } else {
            // Set before drawing the grid, which keeps the rows under it still by its index.
            self.tiles_item.set(start);
            out.push(self.render_tile_grid(tiles, tile_count, layout, cx));
        }
        // Where a tile dropped into the list lands (first of the pinned folders), so the block
        // turns into its gap in place when it gets there.
        if tile_dragged {
            out.push(self.list_drop_block(cx));
        }
        // A parent for each pinned row, so a folder pinned and also shown under This PC doesn't
        // repeat an element id (the screen reader tree needs them unique). Each row stays its own
        // item of the scrolling list, so one cut off at its bottom is dimmed alone.
        out.extend(
            pinned_rows
                .into_iter()
                .zip(pinned_keys)
                .enumerate()
                .map(|(ix, (row, key))| {
                    self.favorite_drag.rows.item(
                        key,
                        div()
                            .id(("pinned", ix))
                            .flex()
                            .flex_col()
                            .child(row)
                            .into_any_element(),
                    )
                }),
        );
        (out, Some(start))
    }

    /// Physical size a favorite's custom icon, drawn `size` wide, is asked for at: by the
    /// window's scale, not the active view's, which a Home or Settings page leaves at 1 and so
    /// had the icons asked for too small and stretched (#761).
    #[cfg(test)]
    pub(crate) fn favorite_icon_px(&self, size: Pixels) -> u32 {
        crate::media::icon_source_px(f32::from(size), self.window_scale.get())
    }

    /// Windows icons for the favorite tiles and their collapsed counterparts. Use the icon for
    /// the folder or drive itself when available, and the Windows type icon otherwise.
    pub(in crate::workspace) fn favorite_icons(
        &self,
        favorites: &[(PathBuf, String, Icon)],
        size: Pixels,
        cx: &mut Context<Self>,
    ) -> Vec<Option<Arc<gpui::RenderImage>>> {
        let Some(view) = self.props.view.clone() else {
            return vec![None; favorites.len()];
        };
        let media = view.read(cx).media.clone();
        let keys: Vec<_> = favorites
            .iter()
            .map(|(path, _, icon)| {
                crate::media::MediaKey::windows_place(
                    path,
                    *icon,
                    f32::from(size),
                    self.window_scale.get(),
                )
            })
            .collect();
        let owner = self.workspace.entity_id();
        media.update(cx, |media, cx| media.window_icons(owner, &keys, cx))
    }

    pub(in crate::workspace) fn window_place_icon(
        &self,
        path: &Path,
        icon: Icon,
        size: Pixels,
        cx: &mut Context<Self>,
    ) -> Option<Arc<gpui::RenderImage>> {
        let media = self.props.view.as_ref()?.read(cx).media.clone();
        let key = crate::media::MediaKey::windows_place(
            path,
            icon,
            f32::from(size),
            self.window_scale.get(),
        );
        let owner = self.workspace.entity_id();
        media.update(cx, |media, cx| {
            media.window_icons(owner, &[key], cx).pop().flatten()
        })
    }

    /// Pinned-list row for the Recycle Bin. Click opens it here (Ctrl: new tab; middle click: a new tab behind).
    fn render_recycle_row(&self, _cx: &mut Context<Self>) -> AnyElement {
        let open = self.props.recycle_open;
        let menu = vec![
            (
                t!("sidebar.open_in_new_tab").to_string().into(),
                SidebarAction::OpenRecycleInNewTab,
            ),
            (
                t!("sidebar.remove_favorite").to_string().into(),
                SidebarAction::SetRecyclePinned(false),
            ),
        ];
        let row_menu = menu.clone();
        let row = div()
            .id("open-recycle")
            .debug_selector(|| "open-recycle".to_owned())
            .a11y(gpui::Role::TreeItem, t!("recycle.title"))
            .aria_selected(open)
            .h(theme::h_row_side())
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::s_4())
            .pl(theme::s_4())
            .pr(theme::s_8())
            .rounded(theme::r_8())
            .cursor_pointer()
            // Shown in the active tab: marked like the current folder in the tree above.
            .relative()
            .when(open, |d| d.bg(theme::selection()))
            .when(!open, |d| d.hover(|s| s.bg(theme::wash())))
            // Same width as a tree chevron, so the icon lines up with the folders above.
            .child(div().size(theme::s_20()).flex_none())
            .child(
                svg()
                    .path(Icon::Trash.path())
                    .size(theme::icon())
                    .flex_none()
                    .text_color(theme::text_muted()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .pl(theme::s_4())
                    .child(t!("recycle.title").into_owned()),
            )
            .on_click(self.on_window(move |this, e: &ClickEvent, window, cx| {
                let kind = super::super::pages::PageKind::Recycle;
                if !this.ctrl_clicked_page(kind, e.modifiers(), window, cx) {
                    this.open_recycle(false, window, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Middle,
                self.on_window(|this, e: &MouseDownEvent, window, cx| {
                    this.open_page_in_background(super::super::pages::PageKind::Recycle, e.modifiers.control, window, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                self.on_window(move |this, e: &MouseDownEvent, _, cx| {
                    this.open_sidebar_menu(e.position, menu.clone(), cx);
                }),
            );
        self.nav_row(
            row,
            gpui::SharedString::from("recycle"),
            open,
            move || super::super::sidebar_keys::NavRow {
                depth: 1,
                expanded: None,
                open: std::rc::Rc::new(|this, window, cx| this.open_recycle(false, window, cx)),
                expand: None,
                menu: Some(std::rc::Rc::new(move |_, _| row_menu.clone())),
            },
            self.workspace.clone(),
        )
        .into_any_element()
    }

    /// The box to draw for `path` while it is the favorite being renamed.
    pub(crate) fn favorite_rename_box(&self, path: &Path) -> Option<Entity<TextInput>> {
        self.favorite_rename
            .as_ref()
            .filter(|r| r.path == path)
            .map(|r| r.input.clone())
    }

    fn schedule_more_favorites_close(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !self.more_favorites.is_open()
            || self.more_favorites.is_pinned()
            || self.more_favorites.hover_mask != 0
        {
            return;
        }
        self.more_favorites.close_task = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(280))
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.more_favorites.close_task = None;
                if this.more_favorites.is_open()
                    && !this.more_favorites.is_pinned()
                    && this.more_favorites.hover_mask == 0
                    && !this.more_favorites.pointer_inside(window.mouse_position())
                {
                    this.close_more_favorites(false, true, cx);
                }
            });
        }));
    }

    fn set_more_hover(&mut self, bit: u8, hovered: bool, window: &Window, cx: &mut Context<Self>) {
        if hovered {
            self.more_favorites.hover_mask |= bit;
            self.more_favorites.close_task = None;
            if bit == HOVER_TILE {
                self.more_favorites.closing = None;
                if !self.more_favorites.is_open() {
                    self.more_favorites.mode = MoreFavoritesMode::HoverOpen;
                    self.more_favorites.serial += 1;
                    cx.notify();
                }
            }
        } else {
            self.more_favorites.hover_mask &= !bit;
            self.schedule_more_favorites_close(window, cx);
        }
    }

    fn close_more_favorites(
        &mut self,
        close_locations: bool,
        animate: bool,
        cx: &mut Context<Self>,
    ) {
        self.more_favorites.close_task = None;
        let was_open = self.more_favorites.is_open();
        self.more_favorites.mode = MoreFavoritesMode::Closed;
        self.more_favorites.hover_mask = 0;
        self.more_favorites.group = None;
        self.more_favorites.menu_bounds.set(Bounds::default());
        self.more_favorites.submenu_bounds.set(Bounds::default());
        if close_locations {
            self.more_locations = false;
        }
        if was_open && animate {
            let anchor = self.more_favorites.anchor.get();
            crate::motion::Leaving::start(
                self,
                anchor,
                |this| &mut this.more_favorites.closing,
                cx,
            );
        } else {
            self.more_favorites.closing = None;
            cx.notify();
        }
    }

    /// Sixth slot of the 2x3 favorites grid: hovering or clicking opens the Chrome-style
    /// bookmark directory popover with groups and overflow favorites.
    fn render_favorites_more_tile(&self, layout: TileLayout, cx: &mut Context<Self>) -> AnyElement {
        let large = layout.large();
        let active = self.more_favorites.is_open();
        let anchor = Rc::clone(&self.more_favorites.anchor);
        let label = t!("sidebar.favorites_more").into_owned();
        div()
            .id("favorites-more-tile")
            .debug_selector(|| "favorites-more-tile".to_owned())
            .a11y_button(label.clone())
            .aria_expanded(active)
            .relative()
            .h(tile_height(large))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(if large { theme::s_4() } else { theme::s_2() })
            .rounded(theme::r_8())
            .cursor_pointer()
            .text_size(theme::fs_12())
            .text_color(if active {
                theme::text()
            } else {
                theme::text_muted()
            })
            .when(active, |d| d.bg(theme::wash_strong()))
            .when(!active, |d| {
                d.hover(|s| s.bg(theme::wash_strong()).text_color(theme::text()))
            })
            .child(crate::assets::tinted(
                Icon::More,
                tile_icon_size(large),
                if active {
                    theme::signal()
                } else {
                    theme::text_muted()
                },
            ))
            .child(div().max_w_full().px(theme::s_4()).truncate().child(label))
            .child(
                canvas(
                    move |bounds, _, _| {
                        anchor.set(bounds);
                    },
                    |_, (), _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .on_hover(cx.listener(|this, &hovered, window, cx| {
                this.set_more_hover(HOVER_TILE, hovered, window, cx);
            }))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.more_favorites.close_task = None;
                if this.more_favorites.is_pinned() {
                    this.close_more_favorites(false, true, cx);
                } else {
                    if !this.more_favorites.is_open() {
                        this.more_favorites.serial += 1;
                    }
                    this.more_favorites.closing = None;
                    this.more_favorites.mode = MoreFavoritesMode::Pinned;
                    cx.notify();
                }
            }))
            .into_any_element()
    }

    fn more_menu_overflow(
        settings: &crate::settings::Settings,
        places: &[Place],
    ) -> Vec<(PathBuf, String, Icon)> {
        let mut overflow: Vec<(PathBuf, String, Icon)> = tiles_of(settings, places)
            .into_iter()
            .skip(MAX_GRID_TILES)
            .collect();
        for path in &settings.pinned {
            if !overflow
                .iter()
                .any(|(existing, ..)| iris_core::path::same(existing, path))
            {
                overflow.push(favorite_entry(settings, places, path.clone()));
            }
        }
        overflow
    }

    fn build_more_menu_panel(
        &self,
        settings: &crate::settings::Settings,
        places: &[Place],
        active_group: Option<&crate::settings::FavoriteGroup>,
        max_list_h: Pixels,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let overflow = Self::more_menu_overflow(settings, places);
        let groups = &settings.favorite_groups;
        let mut rows: Vec<AnyElement> = Vec::new();
        for (ix, group) in groups.iter().enumerate() {
            let active = active_group.is_some_and(|g| g.name == group.name);
            rows.push(Self::render_more_group_row(
                ix,
                group.name.clone(),
                group.parsed_color(),
                active,
                cx,
            ));
        }
        if !groups.is_empty() && !overflow.is_empty() {
            rows.push(
                div()
                    .my(theme::s_4())
                    .mx(theme::s_8())
                    .h(gpui::px(1.))
                    .bg(theme::line())
                    .into_any_element(),
            );
        }
        for (ix, (path, label, icon)) in overflow.into_iter().enumerate() {
            rows.push(self.render_more_folder_row(("fav-more-item", ix), path, label, icon, cx));
        }
        if rows.is_empty() {
            rows.push(
                div()
                    .px(theme::s_12())
                    .py(theme::s_8())
                    .text_size(theme::fs_12())
                    .text_color(theme::text_subtle())
                    .child(t!("sidebar.favorites_more_empty").into_owned())
                    .into_any_element(),
            );
        }
        let menu_bounds = Rc::clone(&self.more_favorites.menu_bounds);
        div()
            .id("favorites-more-menu")
            .debug_selector(|| "favorites-more-menu".to_owned())
            .relative()
            .w(theme::scaled_px(240.))
            .py(theme::s_4())
            .map(|d| theme::frosted_surface(d, theme::r_12(), theme::elev_menu(), true))
            .occlude()
            .on_hover(cx.listener(|this, &hovered, window, cx| {
                this.set_more_hover(HOVER_MENU, hovered, window, cx);
            }))
            .child(
                canvas(
                    move |bounds, _, _| {
                        menu_bounds.set(bounds);
                    },
                    |_, (), _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .child(
                div()
                    .relative()
                    .child(
                        div()
                            .id("favorites-more-scroll")
                            .max_h(max_list_h)
                            .overflow_y_scroll()
                            .track_scroll(&self.more_favorites.menu_scroll)
                            .flex()
                            .flex_col()
                            .children(rows),
                    )
                    .child(crate::scrollbar::scrollbar(
                        self.more_favorites.menu_scroll.clone(),
                        Rc::clone(&self.more_favorites.menu_bar),
                    )),
            )
    }

    /// Chrome-style bookmark directory anchored next to the 6th "more" favorites tile.
    pub(super) fn render_favorites_more_menu(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let leaving = if self.more_favorites.is_open() {
            None
        } else {
            let ghost = self.more_favorites.closing.as_ref()?;
            Some((ghost.value, ghost.id("favorites-more-leave")))
        };
        let anchor = leaving
            .as_ref()
            .map_or_else(|| self.more_favorites.anchor.get(), |(b, _)| *b);
        let viewport = window.viewport_size();
        let max_list_h = (viewport.height - theme::s_32() - theme::s_16())
            .min(theme::scaled_px(480.))
            .max(theme::scaled_px(140.));
        let settings = SettingsStore::global(cx).read(cx).settings.clone();
        let places = self.places(cx).to_vec();
        let active_group = self
            .more_favorites
            .is_open()
            .then(|| {
                self.more_favorites
                    .group
                    .as_deref()
                    .and_then(|name| settings.favorite_groups.iter().find(|g| g.name == name))
            })
            .flatten();
        let main_card =
            self.build_more_menu_panel(&settings, &places, active_group, max_list_h, cx);
        // Zero-gap hover bridge: starts right at `anchor.right()` with `pl(s_6())` inside the hit box.
        let pos = point(anchor.right(), anchor.top());
        let shell = if let Some((_, leave_id)) = leaving {
            div()
                .pl(theme::s_6())
                .child(crate::motion::leave(
                    main_card,
                    leave_id,
                    -crate::motion::NUDGE,
                    0.,
                ))
                .into_any_element()
        } else {
            let main_card = crate::motion::appear(
                main_card,
                ("favorites-more-appear", self.more_favorites.serial),
                -crate::motion::NUDGE,
                0.,
            );
            if active_group.is_none() {
                self.more_favorites.submenu_bounds.set(Bounds::default());
            }
            let flip_left = anchor.right() + theme::scaled_px(240. + 224. + 24.) > viewport.width;
            let slide_dx = if flip_left {
                crate::motion::NUDGE
            } else {
                -crate::motion::NUDGE
            };
            let submenu = active_group.map(|group| {
                let sub = self.render_more_group_submenu(group, &settings, &places, max_list_h, cx);
                crate::motion::appear(
                    div().child(sub),
                    SharedString::from(format!("favorites-more-sub-{}", group.name)),
                    slide_dx,
                    0.,
                )
            });
            div()
                .id("favorites-more-shell")
                .pl(theme::s_6())
                .flex()
                .when(flip_left, gpui::Styled::flex_row_reverse)
                .items_start()
                .gap(theme::s_4())
                .on_hover(cx.listener(|this, &hovered, window, cx| {
                    this.set_more_hover(HOVER_BRIDGE, hovered, window, cx);
                }))
                .on_mouse_down_out(cx.listener(|this, e: &MouseDownEvent, _, cx| {
                    if !this.more_favorites.anchor.get().contains(&e.position) {
                        this.close_more_favorites(false, true, cx);
                    }
                }))
                .child(main_card)
                .children(submenu)
                .into_any_element()
        };
        Some(
            deferred(
                anchored()
                    .position(pos)
                    .snap_to_window_with_margin(theme::s_8())
                    .child(shell),
            )
            .with_priority(3)
            .into_any_element(),
        )
    }

    fn render_more_group_row(
        ix: usize,
        name: String,
        color: Option<u32>,
        active: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hover_name = name.clone();
        let click_name = name.clone();
        let group_icon = if let Some(rgb) = color {
            crate::explorer::colored_folder_icon(rgb, theme::icon())
        } else {
            crate::assets::tinted(
                Icon::Folder,
                theme::icon(),
                if active {
                    theme::signal()
                } else {
                    theme::text_muted()
                },
            )
        };
        div()
            .id(("fav-more-group", ix))
            .debug_selector(move || format!("favorites-more-group-{ix}"))
            .h(theme::h_row_side())
            .mx(theme::s_4())
            .px(theme::s_8())
            .flex()
            .items_center()
            .gap(theme::s_8())
            .rounded(theme::r_8())
            .cursor_pointer()
            .text_size(theme::fs_13())
            .text_color(theme::text())
            .when(active, |d| d.bg(theme::wash_strong()))
            .when(!active, |d| d.hover(|s| s.bg(theme::wash())))
            .child(group_icon)
            .child(div().flex_1().min_w_0().truncate().child(name))
            .child(crate::assets::tinted(
                Icon::ChevronRight,
                theme::icon_sm(),
                theme::text_subtle(),
            ))
            .on_hover(cx.listener(move |this, &hovered, _, cx| {
                if hovered && this.more_favorites.group.as_deref() != Some(hover_name.as_str()) {
                    this.more_favorites.group = Some(hover_name.clone());
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.more_favorites.group = Some(click_name.clone());
                cx.notify();
            }))
            .into_any_element()
    }

    fn render_more_group_submenu(
        &self,
        group: &crate::settings::FavoriteGroup,
        settings: &crate::settings::Settings,
        places: &[Place],
        max_list_h: Pixels,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut items: Vec<AnyElement> = group
            .folders
            .iter()
            .enumerate()
            .map(|(ix, path)| {
                let (path, label, icon) = favorite_entry(settings, places, path.clone());
                self.render_more_folder_row(("fav-more-sub", ix), path, label, icon, cx)
            })
            .collect();
        if items.is_empty() {
            items.push(
                div()
                    .px(theme::s_12())
                    .py(theme::s_8())
                    .text_size(theme::fs_12())
                    .text_color(theme::text_subtle())
                    .child(t!("sidebar.favorites_more_empty").into_owned())
                    .into_any_element(),
            );
        }
        let submenu_bounds = Rc::clone(&self.more_favorites.submenu_bounds);
        div()
            .id("favorites-more-submenu")
            .debug_selector(|| "favorites-more-submenu".to_owned())
            .relative()
            .w(theme::scaled_px(224.))
            .py(theme::s_4())
            .map(|d| theme::frosted_surface(d, theme::r_12(), theme::elev_menu(), true))
            .occlude()
            .on_hover(cx.listener(|this, &hovered, window, cx| {
                this.set_more_hover(HOVER_SUBMENU, hovered, window, cx);
            }))
            .child(
                canvas(
                    move |bounds, _, _| {
                        submenu_bounds.set(bounds);
                    },
                    |_, (), _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .child(
                div()
                    .relative()
                    .child(
                        div()
                            .id("favorites-more-sub-scroll")
                            .max_h(max_list_h)
                            .overflow_y_scroll()
                            .track_scroll(&self.more_favorites.submenu_scroll)
                            .flex()
                            .flex_col()
                            .children(items),
                    )
                    .child(crate::scrollbar::scrollbar(
                        self.more_favorites.submenu_scroll.clone(),
                        Rc::clone(&self.more_favorites.submenu_bar),
                    )),
            )
            .into_any_element()
    }

    fn render_more_folder_row(
        &self,
        id: (&'static str, usize),
        path: PathBuf,
        label: String,
        icon: Icon,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let folder_icon = if let Some(rgb) = crate::prefs::favorite_color(&path) {
            crate::explorer::colored_folder_icon(rgb, theme::icon())
        } else {
            crate::assets::tinted(icon, theme::icon(), theme::text_muted())
        };
        let open = path.clone();
        let tab_path = path.clone();
        let menu_path = path;
        let ws_open = self.workspace.clone();
        let ws_mid = self.workspace.clone();
        let ws_menu = self.workspace.clone();
        div()
            .id(id)
            .h(theme::h_row_side())
            .mx(theme::s_4())
            .px(theme::s_8())
            .flex()
            .items_center()
            .gap(theme::s_8())
            .rounded(theme::r_8())
            .cursor_pointer()
            .text_size(theme::fs_13())
            .text_color(theme::text())
            .hover(|s| s.bg(theme::wash()))
            .child(folder_icon)
            .child(div().flex_1().min_w_0().truncate().child(label))
            .on_hover(cx.listener(move |this, &hovered, _, cx| {
                if hovered && id.0 == "fav-more-item" && this.more_favorites.group.is_some() {
                    this.more_favorites.group = None;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                this.close_more_favorites(true, false, cx);
                let _ = ws_open.update(cx, |ws, cx| {
                    ws.open_clicked(open.clone(), e.modifiers(), window, cx);
                });
            }))
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                    this.close_more_favorites(true, false, cx);
                    let _ = ws_mid.update(cx, |ws, cx| {
                        ws.open_middle_clicked(tab_path.clone(), e.modifiers, window, cx);
                    });
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    this.close_more_favorites(false, false, cx);
                    let _ = ws_menu.update(cx, |ws, cx| {
                        let menu = ws.favorite_menu(&menu_path, cx);
                        ws.open_sidebar_menu(e.position, menu, cx);
                    });
                }),
            )
            .into_any_element()
    }
}

/// What a favorite on the tiles is called without a name of its own: the place's name (a mapped
/// drive's custom one included), or the folder's.
fn favorite_default(names: &crate::place_names::Names, places: &[Place], path: &Path) -> String {
    places.iter().find(|p| p.path == path).map_or_else(
        || display_name(path),
        |p| crate::place_names::place_label(names, p),
    )
}

/// A favorite being renamed in place, and the box it is typed in.
pub(in crate::workspace) struct FavoriteRename {
    path: PathBuf,
    /// Its name without one of its own; typing it (or nothing) brings it back.
    default: String,
    input: Entity<TextInput>,
    _subscriptions: [Subscription; 2],
}

/// The favorites with their names and icons, in order: the sidebar's tiles and Home's cards
/// (#173) show the same list.
pub(in crate::workspace) fn favorite_tiles(
    places: &[Place],
    cx: &mut App,
) -> Vec<(PathBuf, String, Icon)> {
    let store = SettingsStore::global(cx);
    tiles_of(&store.read(cx).settings, places)
}

pub(in crate::workspace) type FavoriteGroupItems = (String, Vec<(PathBuf, String, Icon)>);

/// The user's named favorite groups with each folder resolved to its display name and icon.
pub(in crate::workspace) fn favorite_groups_resolved(
    places: &[Place],
    cx: &App,
) -> Vec<FavoriteGroupItems> {
    let Some(store) = SettingsStore::try_global(cx) else {
        return Vec::new();
    };
    let settings = &store.read(cx).settings;
    settings
        .favorite_groups
        .iter()
        .map(|group| {
            let items = group
                .folders
                .iter()
                .map(|path| favorite_entry(settings, places, path.clone()))
                .collect();
            (group.name.clone(), items)
        })
        .collect()
}

fn favorite_entry(
    settings: &crate::settings::Settings,
    places: &[Place],
    path: PathBuf,
) -> (PathBuf, String, Icon) {
    // A name the user gave the favorite (#259) comes first.
    let label = settings
        .favorite_names
        .get(&crate::place_names::key(&path))
        .cloned()
        .unwrap_or_else(|| favorite_default(&settings.place_names, places, &path));
    let icon = match places.iter().find(|p| p.path == path) {
        Some(p) => place_icon(p.kind),
        // Neither a known folder nor a listed drive: drive roots (e.g. an unplugged USB
        // stick) get the drive icon, the rest a folder.
        None if path.parent().is_none() => Icon::Drive,
        None => Icon::Folder,
    };
    (path, label, icon)
}

/// [`favorite_tiles`] from the settings, for a caller that holds the places borrowed.
fn tiles_of(
    settings: &crate::settings::Settings,
    places: &[Place],
) -> Vec<(PathBuf, String, Icon)> {
    settings
        .tiles(places)
        .into_iter()
        .map(|path| favorite_entry(settings, places, path))
        .collect()
}

impl Workspace {
    /// The favorite at `path`, item `ix` of the tiles (`tile`) or of the list, as a place that
    /// takes file drags: into its folder, or, at its thin edges, the dragged folders join the
    /// favorites beside it.
    pub(super) fn favorite_drop_place(
        path: &Path,
        tile: bool,
        ix: usize,
        ws: gpui::WeakEntity<Self>,
    ) -> DropPlace {
        let (list, edges, area) = if tile {
            (pindrop::TILES, Edges::LeftRight, PinArea::Tiles)
        } else {
            (pindrop::LIST, Edges::TopBottom, PinArea::List)
        };
        let side = if tile { "tile" } else { "row" };
        DropPlace::folder(path, Role::Favorite, Self::tab_target(&ws))
            .edges(edges)
            .item(list, ix)
            .key(format!("fav-{side}-{ix}:{}", path.display()))
            .on_add(move |added, _, cx| {
                if let Added::Favorites { folders, at } = added {
                    let slot = pindrop::slot_at(area, ix, at);
                    let _ = ws.update(cx, |ws, cx| ws.pin_paths(&folders, slot, cx));
                }
            })
    }

    /// A place where dragged folders join the favorites at `slot` and nothing else is dropped
    /// (the Favorites heading, the "Add to favorites" slot, the tiles' gaps).
    pub(super) fn favorites_gap_place(
        slot: PinSlot,
        key: &str,
        ws: gpui::WeakEntity<Self>,
    ) -> DropPlace {
        let (list, ix) = match slot {
            PinSlot::Tile(ix) => (pindrop::TILES, ix),
            PinSlot::List(ix) => (pindrop::LIST, ix),
        };
        DropPlace::new(DropTarget::FavoritesGap, Self::tab_target(&ws))
            .key(key.to_owned())
            .item(list, ix)
            .look(Look::Not)
            .on_add(move |added, _, cx| {
                if let Added::Favorites { folders, .. } = added {
                    let _ = ws.update(cx, |ws, cx| ws.pin_paths(&folders, slot, cx));
                }
            })
    }

    /// The Recycle Bin row as a place that takes file drags: recycled; at its edges, dragged
    /// folders join the favorites above it (`end`, the last slot of the list).
    pub(super) fn recycle_drop_place(end: usize, ws: gpui::WeakEntity<Self>) -> DropPlace {
        DropPlace::new(DropTarget::RecycleBin, Self::tab_target(&ws))
            .edges(Edges::TopBottom)
            .item(pindrop::LIST, end)
            .key("recycle-row")
            .on_add(move |added, _, cx| {
                if let Added::Favorites { folders, .. } = added {
                    let _ = ws.update(cx, |ws, cx| ws.pin_paths(&folders, PinSlot::List(end), cx));
                }
            })
    }

    /// Favorite tiles: the user's list, or six common folders by default.
    pub(in crate::workspace) fn favorites(
        &self,
        cx: &mut Context<Self>,
    ) -> Vec<(PathBuf, String, Icon)> {
        // The places borrowed, not copied: the sidebar asks for these on every frame.
        let store = SettingsStore::global(cx);
        tiles_of(
            &store.read(cx).settings,
            &self.active_view().read(cx).places,
        )
    }

    /// The favorites drawn as tiles, in order: the grid the tiles reorder and slide on.
    pub(in crate::workspace) fn tile_favorites(&self, cx: &mut Context<Self>) -> Vec<PathBuf> {
        self.favorites(cx)
            .into_iter()
            .map(|(path, ..)| path)
            .collect()
    }

    // --- Renaming favorites (#259) ---

    /// Starts renaming a favorite in its tile or row. The name is Iris's own and shows only for
    /// the favorite; the folder keeps its name everywhere else.
    pub(super) fn start_favorite_rename(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let places = Arc::clone(&self.active_view().read(cx).places);
        let settings = &SettingsStore::global(cx).read(cx).settings;
        // The box is drawn in the full sidebar, so it has to show.
        if settings.sidebar_is_collapsed() && !self.sidebar.read(cx).peek.is_open() {
            return;
        }
        let on_tiles = settings.tiles(&places).iter().any(|p| p == path);
        let default = if on_tiles {
            favorite_default(&settings.place_names, &places, path)
        } else if settings.pinned.iter().any(|p| p == path) {
            display_name(path)
        } else {
            return;
        };
        let text = settings
            .favorite_name(path)
            .map_or_else(|| default.clone(), str::to_owned);
        let input = cx.new(|cx| {
            let mut input = TextInput::new("", cx);
            input.set_text(text, cx);
            input.select_all_text(cx);
            input
        });
        let focus = input.read(cx).focus_handle(cx);
        let subscriptions =
            [
                cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
                    match event {
                        InputEvent::Confirm => this.commit_favorite_rename(window, cx),
                        InputEvent::Cancel => this.cancel_favorite_rename(window, cx),
                        InputEvent::Changed => {}
                    }
                }),
                // Clicking elsewhere keeps what was typed, like renaming a file.
                cx.on_blur(&focus, window, |this, window, cx| {
                    this.commit_favorite_rename(window, cx);
                }),
            ];
        self.sidebar.update(cx, |s, _| {
            s.favorite_rename = Some(FavoriteRename {
                path: path.to_path_buf(),
                default,
                input,
                _subscriptions: subscriptions,
            });
        });
        window.focus(&focus, cx);
        cx.notify();
    }

    fn commit_favorite_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(rename) = self.sidebar.update(cx, |s, _| s.favorite_rename.take()) else {
            return;
        };
        let typed = rename.input.read(cx).committed_text();
        SettingsStore::global(cx).update(cx, |s, cx| {
            s.update(
                |st| st.rename_favorite(&rename.path, &typed, &rename.default),
                cx,
            );
        });
        self.focus_active(window, cx);
        cx.notify();
    }

    fn cancel_favorite_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .sidebar
            .update(cx, |s, _| s.favorite_rename.take().is_some())
        {
            self.focus_active(window, cx);
            cx.notify();
        }
    }
}
