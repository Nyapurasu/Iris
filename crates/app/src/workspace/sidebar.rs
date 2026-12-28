//! Sidebar: favorite tiles, pins, This PC (an expandable folder tree), and tabs.
//!
//! Tree children are listed on a background thread (`Fs::read_dir`); the UI thread only renders results.
//! The tree under This PC follows the active pane's folder (#241): the folders down to it expand
//! by themselves and close again once it moves elsewhere.
//! Favorites, This PC, Network and Tabs each collapse to their heading (remembered); Home doesn't.
//! Home, Favorites, the Shelf, This PC and Network can be hidden from their heading's menu (Home's
//! and the Shelf's from their rows') and
//! shown again from the menu of the sidebar's empty space (#323). The tiles belong to Favorites,
//! under its heading (#648): hiding Home leaves them, hiding or collapsing Favorites takes them
//! too (#463). Tiles drag like
//! app icons on a phone (`workspace/tabdrag.rs`). A favorite (tile or list entry) dragged out of
//! the sidebar and let go there leaves the favorites, like an app dragged off the macOS Dock, with
//! Undo on a toast.
//! The context menu is the sidebar's own small menu (open in new tab, pin, favorites, ...).

use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, Context, Div, Entity, Pixels, Point, ScrollHandle, SharedString,
    Subscription, Window, div, prelude::*,
};

use super::pindrop;
use super::sidebar_keys::NavRow;
use super::{Tab, Workspace};
use crate::assets::Icon;
use crate::explorer::drop_policy::Target as DropTarget;
use crate::explorer::{Added, DropPlace, Explorer, TakesDrops as _};
use crate::redraw::Stores;
use crate::settings::SidebarSection;
use crate::shell::{KnownFolder, PlaceKind};
use crate::text_input::TextInput;
use crate::theme;

use favorites::FavoriteRename;
use tree::Tree;

#[cfg(test)]
use super::tabdrag::PlaceRow;
#[cfg(test)]
use gpui::px;

mod actions;
pub(super) mod favorites;
mod fusion;
mod layout;
mod menu;
mod pin_drag;
pub(super) mod sections;
mod tabs;
mod tree;

pub(super) use favorites::{favorite_groups_resolved, favorite_tiles};
pub(super) use layout::scrolling;
pub(super) use menu::{MenuFor, SidebarMenu, file_menu};
pub(super) use sections::{section_hidden, section_menu};
pub(super) use tree::place_default_name;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SidebarAction {
    OpenInNewTab(PathBuf),
    OpenInSplit(PathBuf),
    OpenInNewWindow(PathBuf),
    CopyFolder(PathBuf),
    TogglePin(PathBuf),
    SetHomeFilePinned(PathBuf, bool),
    SetRecentExcluded {
        path: PathBuf,
        folder: bool,
        excluded: bool,
    },
    /// Move a tile down to the pinned list.
    MoveToList(PathBuf),
    /// Move a pinned list entry up to the tiles.
    MoveToTiles(PathBuf),
    /// A folder picked in the back or forward button's menu: `steps` down that pane's history,
    /// where `loc` was when the menu opened.
    HistoryJump {
        pane: gpui::EntityId,
        back: bool,
        steps: usize,
        loc: iris_core::Location,
    },
    /// The top row of a back or forward menu when the button goes to another tab first: one
    /// step across tabs, to pane `to` (showing `loc`).
    TimelineStep {
        back: bool,
        to: gpui::EntityId,
        loc: iris_core::Location,
    },
    CloseTab(usize),
    DuplicateTab(usize),
    CloseOtherTabs(usize),
    CloseTabsAfter(usize),
    CloseDuplicateTabs,
    CloseAllTabs,
    TogglePinTab(usize),
    ReopenClosedTab,
    SplitTab(usize),
    Unsplit(usize),
    /// Close a split tab's active side (Ctrl+W).
    CloseSide(usize),
    /// Windows "Map network drive" dialog.
    MapDrive,
    /// Windows "Disconnect network drive" dialog.
    DisconnectDrive(PathBuf),
    /// Eject a removable drive.
    EjectDrive(PathBuf),
    /// Rename a mapped drive or network place in place (the name is Iris's own).
    RenamePlace(PathBuf),
    /// Give a favorite a name of its own, shown on its tile or row (#259).
    RenameFavorite(PathBuf),
    /// Remove from the sidebar Network section.
    ForgetShare(PathBuf),
    /// Remove a saved SFTP/WebDAV location (and its saved password).
    ForgetRemote(PathBuf),
    /// Take back the plain-http sign-in allowed for a WebDAV location (#252).
    RequireSecure(PathBuf),
    /// Add to or remove from global search's network locations.
    ToggleSearchNetwork(PathBuf),
    /// Window menu (right click on the title bar).
    WindowMinimize,
    WindowMaximize,
    WindowRestore,
    WindowClose,
    OpenSettings,
    OpenRecycleInNewTab,
    SetRecyclePinned(bool),
    /// The collapsed sidebar opens over the content on hover (#122).
    SetSidebarPeek(bool),
    SetTabLayout(crate::settings::TabLayout, bool),
    HistoryCurrent,
    /// Hide a section of the sidebar (its heading's menu, #323).
    HideSection(SidebarSection),
    /// A section's row in the menu of the sidebar's empty space, checked while it is shown
    /// (`true`): picked, it is hidden or shown again (#323).
    ShowSection(SidebarSection, bool),
    ShowHomeSection(crate::settings::HomeSection, bool),
    FilterHomeFiles(crate::home::QuickFilter, bool),
    /// "Expand to open folder" in the menu of the sidebar's empty space, checked while the tree
    /// follows the current folder (`true`): picked, it is turned off or on (#416).
    ToggleFollow(bool),
    /// Copy or move the shelf's items into the active tab's folder.
    ShelfToHere {
        is_move: bool,
    },
    ShelfClear,
    ShelfRemove(PathBuf),
    /// Go to a shelf item's folder and select it.
    ShelfReveal(PathBuf),
    /// A file (a recent file on Home): open it, go to it in its folder, copy its path, show its
    /// properties.
    OpenFile(PathBuf),
    RevealFile(PathBuf),
    CopyPath(PathBuf),
    /// Properties of a folder (`true`: no need to ask the disk) or a file.
    Properties(PathBuf, bool),
    /// A drive (or any folder): Windows Terminal there, File Explorer there.
    OpenTerminal(PathBuf),
    OpenInExplorer(PathBuf),
    /// Windows' Format dialog for a drive.
    FormatDrive(PathBuf),
    /// Windows' Disk Cleanup for a drive.
    DiskCleanup(PathBuf),
}

/// One row of a sidebar or Home menu.
pub(super) type SidebarRow = (SharedString, SidebarAction);

fn row(label: std::borrow::Cow<'_, str>, action: SidebarAction) -> SidebarRow {
    (label.into_owned().into(), action)
}

/// A favorite folder being dragged in the sidebar.
#[derive(Clone)]
pub(crate) struct DraggedPin {
    pub(super) path: PathBuf,
    label: SharedString,
    icon: Icon,
}

/// What the sidebar draws from the window's state, which the window keeps current
/// ([`Sidebar::set_props`]).
#[derive(Clone, Default, PartialEq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each page flag mirrors one page the window can show; the sidebar compares them, not a state machine"
)]
pub(super) struct SidebarProps {
    pub(super) edit_sections: Option<(
        Vec<SidebarSection>,
        Vec<SidebarSection>,
        super::edit_layout::LayoutFeedback,
    )>,
    pub(super) fusion_width: gpui::Pixels,
    pub(super) vertical: bool,
    pub(super) dock_offset: Option<gpui::Pixels>,
    pub(super) dock_rail_mix: f32,
    pub(super) dock_visual: Option<(gpui::Pixels, f32)>,
    pub(super) peek_width: Option<gpui::Pixels>,
    pub(super) collapsed: bool,
    pub(super) use_drawer: bool,
    /// Pointer callbacks can run inside Workspace::update, so the sidebar cannot read it back.
    pub(super) menu_open: bool,
    /// Home is showing: a place being renamed is renamed there, not in the sidebar.
    pub(super) home_open: bool,
    /// The Recycle Bin is showing in the active tab: its row is marked like the current folder.
    pub(super) recycle_open: bool,
    /// Settings is showing in the active tab: its button is marked, and clicking it closes it.
    pub(super) settings_open: bool,
    /// What's New is showing in the active tab: Back closes it.
    pub(super) whats_new_open: bool,
    #[cfg(feature = "plugins")]
    pub(super) plugin_tab_open: bool,
    #[cfg(feature = "plugins")]
    pub(super) plugin_panels: Vec<Rc<crate::plugins::views::Panel>>,
    /// The window's active pane, whose places the sidebar lists and whose icons it draws.
    pub(super) view: Option<Entity<Explorer>>,
    /// The saved workspace this window shows, named after the Tabs heading (#269).
    pub(super) workspace_name: Option<String>,
    /// The window's tabs.
    pub(super) tabs: TabsSnapshot,
}

impl SidebarProps {
    /// A page (Home, Settings, the Recycle Bin, What's New) covers the active tab: the folder
    /// under it isn't where the user is (#98).
    pub(super) const fn page_shown(&self) -> bool {
        #[cfg(feature = "plugins")]
        if self.plugin_tab_open {
            return true;
        }
        self.home_open || self.settings_open || self.recycle_open || self.whats_new_open
    }
}

/// Each pane supplies its own icon and badge even when the other pane has focus.
#[derive(Clone, PartialEq)]
pub(super) struct TabGlyph {
    pub(super) page: Option<Icon>,
    pub(super) location_icon: Icon,
    pub(super) folder: Option<PathBuf>,
}

impl TabGlyph {
    fn for_view(view: &Explorer, page: Option<Icon>) -> Self {
        let folder = if page.is_none() {
            view.current_path()
        } else {
            None
        };
        let location_icon = folder.map_or(Icon::Folder, |path| {
            view.places
                .iter()
                .find(|place| iris_core::path::same(&place.path, path))
                .map_or_else(
                    || {
                        if path.has_root() && path.parent().is_none() {
                            Icon::Drive
                        } else {
                            Icon::Folder
                        }
                    },
                    |place| place_icon(place.kind),
                )
        });
        Self {
            page: page.or_else(|| view.search_place().map(|_| Icon::Search)),
            location_icon,
            folder: folder.map(Path::to_path_buf),
        }
    }
}

/// One tab as the sidebar's list, the column of icons and the strip on top draw it.
#[derive(Clone, PartialEq)]
pub(super) struct TabRow {
    /// The tab's identity: its row, its slide and its countdown are keyed by it.
    pub(super) id: u64,
    /// Each pane's title: the page's name over it (Home, Settings...) or its folder's.
    pub(super) titles: Vec<SharedString>,
    pub(super) positions: [Option<SharedString>; 2],
    pub(super) glyph: TabGlyph,
    pub(super) other_glyph: Option<Box<TabGlyph>>,
    pub(super) pinned: bool,
    /// The side of a split tab that has the keyboard.
    pub(super) active_pane: usize,
    pub(super) pane_position: f32,
    pub(super) split_progress: f32,
    pub(super) preferred_width: gpui::Pixels,
    pub(super) left_share: f32,
    pub(super) split_exit: Option<super::tab_lifecycle::SplitExit>,
    /// The full path of its folders, on hover (`Workspace::tip_of`).
    pub(super) tip: Option<String>,
    /// The serial of the flash it plays when asked for again in the background.
    pub(super) flash: Option<u32>,
    pub(super) drop_recycle: bool,
    /// Its active pane, which a drag resting on the tab brings forward.
    pub(super) view: gpui::WeakEntity<Explorer>,
}

impl TabRow {
    pub(super) fn pane_glyph(&self, side: usize) -> &TabGlyph {
        if let Some(exit) = &self.split_exit {
            if side == exit.side {
                return exit.glyph.as_ref().unwrap_or(&self.glyph);
            }
        } else if side != self.active_pane {
            return self.other_glyph.as_deref().unwrap_or(&self.glyph);
        }
        &self.glyph
    }

    /// Two panes side by side.
    pub(super) const fn is_split(&self) -> bool {
        self.titles.len() > 1
    }
}

/// The window's tabs as the sidebar draws them (`Workspace::sidebar_props`). The drag of a tab
/// and the layout the tabs report stay with the window, which the strip on top shares: the
/// sidebar reaches them through the handles here.
#[derive(Clone, Default)]
pub(super) struct TabsSnapshot {
    pub(super) rows: Vec<TabRow>,
    pub(super) slots: Vec<super::tab_lifecycle::TabSlot>,
    /// The active tab.
    pub(super) active: usize,
    /// The tab being dragged (`TabDrag::tab`).
    pub(super) dragged: Option<usize>,
    /// The tabs' slides (`TabDrag::tabs`).
    pub(super) reorder: Rc<crate::reorder::Reorder<u64>>,
    /// Where the tabs are drawn (`Workspace::tab_layout`).
    pub(super) layout: Rc<std::cell::RefCell<super::tabmove::TabLayoutCache>>,
}

impl PartialEq for TabsSnapshot {
    fn eq(&self, other: &Self) -> bool {
        self.rows == other.rows
            && self.slots == other.slots
            && self.active == other.active
            && self.dragged == other.dragged
            && Rc::ptr_eq(&self.reorder, &other.reorder)
            && Rc::ptr_eq(&self.layout, &other.layout)
    }
}

/// Open mode of the Chrome-style "more" bookmark directory.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum MoreFavoritesMode {
    #[default]
    Closed,
    HoverOpen,
    Pinned,
}

/// State of the Chrome-style "more" bookmark directory opened from the 6th favorites tile.
#[derive(Default)]
pub(super) struct MoreFavoritesState {
    pub(super) mode: MoreFavoritesMode,
    /// Bitmask of hovered surfaces: tile (1), bridge (2), main menu (4), submenu (8).
    pub(super) hover_mask: u8,
    pub(super) serial: u64,
    pub(super) group: Option<String>,
    pub(super) rail: bool,
    pub(super) anchor: Rc<std::cell::Cell<Bounds<Pixels>>>,
    pub(super) menu_bounds: Rc<std::cell::Cell<Bounds<Pixels>>>,
    pub(super) submenu_bounds: Rc<std::cell::Cell<Bounds<Pixels>>>,
    pub(super) menu_scroll: ScrollHandle,
    pub(super) menu_bar: crate::scrollbar::ScrollbarDrag,
    pub(super) submenu_scroll: ScrollHandle,
    pub(super) submenu_bar: crate::scrollbar::ScrollbarDrag,
    pub(super) close_task: Option<gpui::Task<()>>,
    pub(super) closing: Option<crate::motion::Leaving<Bounds<Pixels>>>,
}

impl MoreFavoritesState {
    fn new() -> Self {
        Self {
            anchor: Rc::new(std::cell::Cell::new(Bounds::default())),
            menu_bounds: Rc::new(std::cell::Cell::new(Bounds::default())),
            submenu_bounds: Rc::new(std::cell::Cell::new(Bounds::default())),
            menu_scroll: ScrollHandle::new(),
            submenu_scroll: ScrollHandle::new(),
            ..Default::default()
        }
    }

    pub(super) const fn is_open(&self) -> bool {
        !matches!(self.mode, MoreFavoritesMode::Closed)
    }

    pub(super) const fn is_pinned(&self) -> bool {
        matches!(self.mode, MoreFavoritesMode::Pinned)
    }

    /// Geometric fallback: whether `pos` lies inside the tile, the bridge gap, the main menu, or
    /// the expanded submenu.
    pub(super) fn pointer_inside(&self, pos: Point<Pixels>) -> bool {
        let tile = self.anchor.get();
        let menu = self.menu_bounds.get();
        let sub = self.submenu_bounds.get();
        let has = |b: Bounds<Pixels>| b.size.width > gpui::px(0.) && b.size.height > gpui::px(0.);
        if has(tile) && tile.contains(&pos) {
            return true;
        }
        if has(menu) {
            let expanded = Bounds::from_corners(
                gpui::point(menu.left() - theme::s_8(), menu.top()),
                gpui::point(menu.right() + theme::s_6(), menu.bottom()),
            );
            if expanded.contains(&pos) {
                return true;
            }
        }
        has(sub) && sub.contains(&pos)
    }
}

/// State of the unified in-flow "More locations" section in vertical tab mode.
#[derive(Default)]
pub(super) struct MoreLocationsState {
    pub(super) open: bool,
    /// Bitmask of hovered surfaces: bottom fold zone (1), locations area (2).
    pub(super) hover_mask: u8,
    pub(super) from_h: Pixels,
    pub(super) closing_scroll: std::cell::Cell<Option<Pixels>>,
    pub(super) drawn_h: Rc<std::cell::Cell<Pixels>>,
    pub(super) anim_started: Option<std::time::Instant>,
    pub(super) anim_until: Option<std::time::Instant>,
    pub(super) area_bounds: Rc<std::cell::Cell<Bounds<Pixels>>>,
    pub(super) fold_bounds: Rc<std::cell::Cell<Bounds<Pixels>>>,
    pub(super) peek_open_pos: Option<Point<Pixels>>,
    pub(super) open_task: Option<gpui::Task<()>>,
    pub(super) close_task: Option<gpui::Task<()>>,
    pub(super) drag_task: Option<gpui::Task<()>>,
}

impl MoreLocationsState {
    fn new() -> Self {
        Self {
            drawn_h: Rc::new(std::cell::Cell::new(gpui::px(0.))),
            area_bounds: Rc::new(std::cell::Cell::new(Bounds::default())),
            fold_bounds: Rc::new(std::cell::Cell::new(Bounds::default())),
            ..Default::default()
        }
    }

    pub(super) fn is_animating(&self, cx: &App) -> bool {
        self.anim_until
            .is_some_and(|end| cx.background_executor().now() < end)
    }

    pub(super) fn has_live_state(&self) -> bool {
        self.open
            || self.hover_mask != 0
            || self.anim_started.is_some()
            || self.anim_until.is_some()
            || self.open_task.is_some()
            || self.close_task.is_some()
            || self.drag_task.is_some()
            || self.peek_open_pos.is_some()
            || self.area_bounds.get().size.height > gpui::px(0.)
            || self.fold_bounds.get().size.height > gpui::px(0.)
    }

    /// Whether `pos` lies inside the in-flow locations area.
    pub(super) fn pointer_inside(&self, pos: Point<Pixels>) -> bool {
        let area = self.area_bounds.get();
        area.size.width > gpui::px(0.) && area.size.height > gpui::px(0.) && area.contains(&pos)
    }
}

/// The sidebar's own state: its folder trees, scroll positions, keyboard, renames, highlights,
/// the favorites' drag and the collapsed sidebar's peek, apart from the window's tabs and panes.
/// A view of its own, which the workspace holds and puts in its left column: it draws from
/// [`SidebarProps`], and what it asks of the window comes as [`SidebarEvent`]s or runs on the
/// window ([`Sidebar::on_window`]).
pub(crate) struct Sidebar {
    /// The window this sidebar is in: drops and the rows' keyboard actions go to it.
    pub(super) workspace: gpui::WeakEntity<Workspace>,
    /// What the sidebar draws from the window's state, kept current by the window.
    pub(super) props: SidebarProps,
    /// The active pane, which the sidebar draws from (its places, its folder, Back and
    /// Forward): the sidebar redraws when it changes.
    view_watch: Option<(gpui::EntityId, Subscription)>,
    /// The same for the shared state it draws from: the settings, the shelf, the saved
    /// workspaces and the update badge.
    _stores_watch: Vec<Subscription>,
    /// The folder trees: open folders and listed children.
    pub(super) tree: Tree,
    /// The full sidebar open over the collapsed one (`rail.rs` keeps it).
    pub(super) peek: super::rail::Peek,
    /// The sidebar has the keyboard (F6, `sidebar_keys`).
    pub(super) focus: gpui::FocusHandle,
    /// Where dragged folders would be added to the sidebar, as of this frame (`pindrop.rs` keeps
    /// it).
    pub(super) pin_target: pindrop::PinTarget,
    /// The line between the places and the tabs is dragged: where the pointer took it and how
    /// tall the places were then (pixels), and how tall they are now.
    pub(super) places_divider: Option<(Pixels, Pixels, Pixels)>,
    /// The favorite being dragged, and the animation and hit testing that reorder the tiles and
    /// the list (`tabdrag.rs` keeps it).
    pub(super) favorite_drag: super::tabdrag::FavoriteDrag,
    /// The shelf's items are shown in the sidebar.
    pub(super) shelf_open: bool,
    /// The lists that scroll on their own: places (pins, This PC, Network) and tabs, in the full
    /// sidebar and in the column of icons.
    pub(super) places_scroll: gpui::ScrollHandle,
    pub(super) tabs_scroll: gpui::ScrollHandle,
    fusion_tabs: gpui::ScrollHandle,
    pub(super) more_locations: MoreLocationsState,
    /// The menu for favorites that do not fit and for named groups.
    pub(super) more_favorites: MoreFavoritesState,
    /// The places list's scrollbar (#427): the tab list's, on the list above it.
    pub(super) places_bar: crate::scrollbar::ScrollbarDrag,
    /// The vertical tab list's scrollbar (#323), and the tab last scrolled into view there (the
    /// active one, once each time it changes or the list changes height).
    pub(super) tabs_bar: crate::scrollbar::ScrollbarDrag,
    pub(super) tabs_revealed: std::cell::Cell<Option<(usize, gpui::Pixels)>>,
    pub(super) rail_places_scroll: gpui::ScrollHandle,
    pub(super) rail_places_bar: crate::scrollbar::ScrollbarDrag,
    pub(super) rail_places_glide: crate::motion::Glide<PlaceHighlight>,
    pub(super) favorite_fit: favorites::FavoriteFit,
    pub(super) rail_favorite_fit: favorites::FavoriteFit,
    /// The mapped drive or network place being renamed in place.
    pub(super) place_rename: Option<super::place_rename::PlaceRename>,
    /// The favorite being renamed in place (#259).
    pub(super) favorite_rename: Option<FavoriteRename>,
    /// The folder the tree last followed, and how many places This PC had then.
    pub(super) followed: Option<(PathBuf, usize)>,
    /// A follow is already scheduled for after this frame (the sidebar draws from `&self`).
    pub(super) follow_pending: std::cell::Cell<bool>,
    /// Set to stop the previous follow's listing when the current folder changes again.
    pub(super) follow_cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    /// The current folder's row is to be scrolled into view the next time it is drawn.
    pub(super) reveal: std::cell::Cell<bool>,
    /// The current folder is a favorite shown in the sidebar (a tile or a row of the list), drawn
    /// last frame: that favorite is the selected one, not the folder's row under This PC, and
    /// following has nothing to open for it (#424).
    pub(super) fav_here: std::cell::Cell<bool>,
    /// The window's scale factor as of the last frame: what a favorite's icon is asked for at
    /// (#761). The active view's own is only set while it draws a list, which a page hides.
    pub(super) window_scale: std::cell::Cell<f32>,
    /// Tests: how many follows were scheduled after a frame.
    #[cfg(test)]
    pub(super) follows_scheduled: std::cell::Cell<usize>,
    #[cfg(test)]
    pub(super) rendered_place_icons: std::cell::RefCell<std::collections::HashSet<PathBuf>>,
    #[cfg(test)]
    pub(super) rendered_home_win_icon: std::cell::Cell<bool>,
    #[cfg(test)]
    pub(super) rendered_this_pc_win_icon: std::cell::Cell<bool>,
    #[cfg(test)]
    pub(super) rendered_recycle_win_icon: std::cell::Cell<bool>,
    /// Index among the places of the current folder's row under This PC, while drawing it.
    pub(super) here_row: std::cell::Cell<Option<usize>>,
    /// A section heading was just clicked: its chevron turns and, expanding, its rows drop in.
    pub(super) section_cue: (Option<crate::settings::SidebarSection>, crate::motion::Cue),
    /// The Shelf row was just clicked: the same for its items.
    pub(super) shelf_cue: crate::motion::Cue,
    /// A cue drawn in the sidebar is still playing: the sidebar's `render` asks for the next
    /// frame once it is drawn (the functions that draw its rows have no `Window`; see
    /// `Sidebar::cue_progress`).
    pub(super) frame_wanted: std::cell::Cell<bool>,
    /// The keyboard in the sidebar (`sidebar_keys`).
    pub(super) keys: super::sidebar_keys::SidebarKeys,
    /// The highlight of the current folder among the places (a tile or a row) travels to the
    /// new one when it changes (#605).
    pub(super) places_glide: crate::motion::Glide<PlaceHighlight>,
    /// The highlight of the active tab, in the sidebar's list or on the strip, the same way.
    pub(super) tabs_glide: crate::motion::Glide<u64>,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) enum PlaceHighlight {
    Home,
    Folder(PathBuf),
}

impl Sidebar {
    pub(super) fn new(workspace: gpui::WeakEntity<Workspace>, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        Self {
            workspace,
            props: SidebarProps::default(),
            view_watch: None,
            _stores_watch: crate::redraw::follow(
                Stores::SETTINGS | Stores::SHELF | Stores::WORKSPACES | Stores::UPDATE,
                cx,
            ),
            tree: Tree::default(),
            peek: super::rail::Peek::default(),
            focus,
            pin_target: pindrop::PinTarget::default(),
            places_divider: None,
            favorite_drag: super::tabdrag::FavoriteDrag::default(),
            shelf_open: false,
            places_scroll: ScrollHandle::new(),
            tabs_scroll: ScrollHandle::new(),
            fusion_tabs: gpui::ScrollHandle::new(),
            more_locations: MoreLocationsState::new(),
            more_favorites: MoreFavoritesState::new(),
            places_bar: crate::scrollbar::ScrollbarDrag::default(),
            tabs_bar: crate::scrollbar::ScrollbarDrag::default(),
            tabs_revealed: std::cell::Cell::new(None),
            rail_places_scroll: ScrollHandle::new(),
            rail_places_bar: crate::scrollbar::ScrollbarDrag::default(),
            rail_places_glide: crate::motion::Glide::default(),
            favorite_fit: favorites::FavoriteFit::default(),
            rail_favorite_fit: favorites::FavoriteFit::default(),
            place_rename: None,
            favorite_rename: None,
            followed: None,
            follow_pending: std::cell::Cell::new(false),
            follow_cancel: None,
            reveal: std::cell::Cell::new(false),
            fav_here: std::cell::Cell::new(false),
            window_scale: std::cell::Cell::new(1.),
            #[cfg(test)]
            follows_scheduled: std::cell::Cell::new(0),
            #[cfg(test)]
            rendered_place_icons: std::cell::RefCell::new(std::collections::HashSet::new()),
            #[cfg(test)]
            rendered_home_win_icon: std::cell::Cell::new(false),
            #[cfg(test)]
            rendered_this_pc_win_icon: std::cell::Cell::new(false),
            #[cfg(test)]
            rendered_recycle_win_icon: std::cell::Cell::new(false),
            here_row: std::cell::Cell::new(None),
            section_cue: (None, crate::motion::Cue::default()),
            shelf_cue: crate::motion::Cue::default(),
            frame_wanted: std::cell::Cell::new(false),
            keys: super::sidebar_keys::SidebarKeys::default(),
            places_glide: crate::motion::Glide::default(),
            tabs_glide: crate::motion::Glide::default(),
        }
    }

    /// The input of the rename in progress, if it is for `path`.
    pub(crate) fn place_rename_input(&self, path: &Path) -> Option<Entity<TextInput>> {
        self.place_rename
            .as_ref()
            .filter(|r| crate::place_names::key(&r.path) == crate::place_names::key(path))
            .map(|r| r.input.clone())
    }

    /// Scrolls the places so the cursor's row (drawn at `row` last frame) is in view.
    pub(super) fn reveal_row(&self, row: Bounds<Pixels>) {
        let scroll = &self.places_scroll;
        let view = scroll.bounds();
        let offset = scroll.offset();
        let shift = if row.top() < view.top() {
            view.top() - row.top()
        } else if row.bottom() > view.bottom() {
            view.bottom() - row.bottom()
        } else {
            return;
        };
        let y = (offset.y + shift)
            .min(Pixels::ZERO)
            .max(-scroll.max_offset().y);
        scroll.set_offset(gpui::point(offset.x, y));
    }

    /// The row under the cursor, if it is still drawn.
    pub(super) fn cursor_row(&self) -> Option<NavRow> {
        let keys = &self.keys;
        let cursor = keys.cursor.borrow().clone()?;
        keys.row(&cursor)
    }

    /// Linear progress of `cue` for the sidebar's drawing code, which has no `Window`: while it
    /// plays, the frame being drawn asks for the next one (see the sidebar's `render`).
    pub(super) fn cue_progress(&self, cue: &crate::motion::Cue) -> Option<f32> {
        let t = cue.progress();
        if t.is_some() {
            self.frame_wanted.set(true);
        }
        t
    }

    /// A listener that runs on the window, as `cx.listener` does in the window's own drawing:
    /// what is dragged over or dropped on a favorite reorders the window's favorites and tabs.
    pub(super) fn on_window<E: ?Sized>(
        &self,
        listener: impl Fn(&mut Workspace, &E, &mut Window, &mut Context<Workspace>) + 'static,
    ) -> impl Fn(&E, &mut Window, &mut App) + 'static {
        let ws = self.workspace.clone();
        move |event: &E, window: &mut Window, cx: &mut App| {
            let _ = ws.update(cx, |this, cx| listener(this, event, window, cx));
        }
    }

    /// The window's state the sidebar draws from changed, or may have: redraws only if it did.
    pub(super) fn set_props(&mut self, props: SidebarProps, cx: &mut Context<Self>) {
        let view = props.view.as_ref().map(Entity::entity_id);
        if self.view_watch.as_ref().map(|(id, _)| *id) != view {
            self.view_watch = props
                .view
                .as_ref()
                .map(|v| (v.entity_id(), cx.observe(v, |_, _, cx| cx.notify())));
        }
        // Transfer the visible tab offset only on handoff. The two lists can both
        // be mounted during a transition, so each needs its own scroll handle.
        let rail = |p: &SidebarProps| p.collapsed && !p.use_drawer && p.peek_width.is_none();
        if props.vertical != self.props.vertical {
            self.rail_places_scroll.set_offset(gpui::Point::default());
        } else if props.vertical && rail(&props) != rail(&self.props) {
            let (from, to) = if rail(&props) {
                (&self.fusion_tabs, &self.rail_places_scroll)
            } else {
                (&self.rail_places_scroll, &self.fusion_tabs)
            };
            to.set_offset(crate::media::clamped_scroll_offset(from));
        }
        if self.props != props {
            self.props = props;
            cx.notify();
        }
        if (!self.props.vertical
            || self.props.dock_offset.is_some()
            || (self.props.collapsed && !self.props.use_drawer && !self.peek.is_open()))
            && self.more_locations.has_live_state()
        {
            self.reset_more_locations_state();
        }
    }

    /// The box to draw in the tree for `path`, while it is the place being renamed (Home draws
    /// it instead when it shows).
    fn place_rename_box(&self, path: &Path) -> Option<Entity<TextInput>> {
        if self.props.home_open {
            return None;
        }
        self.place_rename_input(path)
    }
}

/// What tests read of the sidebar, as they would read it of the sidebar's view.
#[cfg(test)]
impl Sidebar {
    /// The sidebar's folder trees.
    pub(crate) const fn tree(&self) -> &Tree {
        &self.tree
    }

    /// The current folder's row under the favorites is the one drawn selected (the one under This
    /// PC isn't).
    pub(crate) fn favorite_selected(&self) -> bool {
        self.fav_here.get()
    }

    pub(crate) fn location_highlight_origin(&self) -> Option<Bounds<Pixels>> {
        self.places_glide.moving_from()
    }

    pub(crate) fn rail_highlight_origin(&self) -> Option<Bounds<Pixels>> {
        self.rail_places_glide.moving_from()
    }

    /// How many times following the folder was scheduled after a frame.
    pub(crate) fn follows_scheduled(&self) -> usize {
        self.follows_scheduled.get()
    }

    /// How far the places scroll past what is shown.
    pub(crate) fn places_overflow(&self) -> Pixels {
        self.places_scroll.max_offset().y
    }

    /// How far the places are scrolled.
    pub(crate) fn places_offset(&self) -> Pixels {
        self.places_scroll.offset().y
    }

    /// How far the vertical tab list scrolls past what is shown, and how far it is scrolled.
    pub(crate) fn tabs_scroll(&self) -> (Pixels, Pixels) {
        (self.fusion_tabs.max_offset().y, self.fusion_tabs.offset().y)
    }

    /// Key of the row under the sidebar's cursor.
    pub(crate) fn cursor(&self) -> Option<String> {
        self.keys.cursor.borrow().as_ref().map(ToString::to_string)
    }

    /// Where the pinned folder `path`'s row slides in from (its offset from where it is laid
    /// out, down), while it slides; `None` for the Recycle Bin's row.
    pub(crate) fn list_row_slide_from(&self, path: Option<&Path>) -> Option<f32> {
        let key = path.map_or(PlaceRow::Recycle, |p| PlaceRow::Pinned(p.to_path_buf(), 0));
        self.favorite_drag.rows.sliding_from(&key).map(|(_, dy)| dy)
    }

    /// Whether the full sidebar is open over the collapsed one.
    pub(crate) const fn peek_open(&self) -> bool {
        self.peek.is_open()
    }

    /// Sets the cue of the section heading last clicked playing or not.
    pub(crate) fn set_section_cue_playing(&mut self, playing: bool) {
        self.section_cue.1.set_playing_for_test(playing);
    }

    /// Where the active tab's highlight is travelling from, while it travels (#605).
    pub(crate) fn tab_glide(&self) -> Option<Bounds<Pixels>> {
        self.tabs_glide.moving_from()
    }

    /// Scrolls the places `y` down from the top.
    pub(crate) fn scroll_places(&mut self, y: Pixels, cx: &mut Context<Self>) {
        self.places_scroll.set_offset(gpui::point(px(0.), -y));
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn has_rendered_place_win_icon(&self, path: &Path) -> bool {
        self.rendered_place_icons.borrow().contains(path)
    }

    #[cfg(test)]
    pub(crate) const fn has_rendered_home_win_icon(&self) -> bool {
        self.rendered_home_win_icon.get()
    }

    #[cfg(test)]
    pub(crate) const fn has_rendered_this_pc_win_icon(&self) -> bool {
        self.rendered_this_pc_win_icon.get()
    }

    #[cfg(test)]
    pub(crate) const fn has_rendered_recycle_win_icon(&self) -> bool {
        self.rendered_recycle_win_icon.get()
    }

    #[cfg(test)]
    pub(crate) fn reset_rendered_recycle_win_icon(&self) {
        self.rendered_recycle_win_icon.set(false);
    }
}

/// What the sidebar asks of the window it is in: it can't open tabs, navigate, expand a folder
/// (which lists it with the window's services) or build a menu that names tabs itself. The
/// workspace subscribes to these. More come as more of the sidebar draws itself.
pub(super) enum SidebarEvent {
    /// A row of `path` was clicked (`modifiers`: Ctrl opens it in a new tab).
    Open {
        path: PathBuf,
        modifiers: gpui::Modifiers,
    },
    /// A row of `path` was middle clicked: it opens in a new tab, or flashes the one it is in.
    OpenMiddle {
        path: PathBuf,
        modifiers: gpui::Modifiers,
    },
    /// The folder `path` of the tree under the favorites (`favorite`) or This PC is to expand
    /// or collapse.
    ToggleFolder { path: PathBuf, favorite: bool },
    /// One of the sidebar's actions, as a menu row would run it.
    Action(SidebarAction),
    /// A menu the sidebar built (a heading's) opens at `position`.
    OpenMenu {
        position: Point<Pixels>,
        items: Vec<SidebarRow>,
    },
    /// A tree row was right clicked at `position`: its menu (a favorite's at depth 0 under the
    /// favorites, a folder's otherwise).
    FolderMenu {
        path: PathBuf,
        depth: usize,
        favorite: bool,
        position: Point<Pixels>,
    },
}

impl gpui::EventEmitter<SidebarEvent> for Sidebar {}

/// Display name: the folder name, or the full path for a drive root (C:\).
pub(super) fn display_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// Name of a history entry: its folder's name, or the page's title.
pub(crate) fn location_name(loc: &iris_core::Location) -> String {
    match loc {
        iris_core::Location::Folder(path) => display_name(path),
        iris_core::Location::Page(iris_core::NavPage::Home) => {
            rust_i18n::t!("home.title").into_owned()
        }
        iris_core::Location::Page(iris_core::NavPage::RecycleBin) => {
            rust_i18n::t!("recycle.title").into_owned()
        }
    }
}

/// Icon for known folders and drives, shared by the sidebar and Ctrl+T.
pub(crate) const fn place_icon(kind: PlaceKind) -> Icon {
    match kind {
        PlaceKind::Folder(kf) => known_icon(kf),
        PlaceKind::Drive { remote: true, .. } => Icon::NetDrive,
        PlaceKind::Drive { locked: true, .. } => Icon::Lock,
        PlaceKind::Drive { .. } => Icon::Drive,
        PlaceKind::Wsl => Icon::Terminal,
        PlaceKind::Phone => Icon::Phone,
        PlaceKind::Cloud => Icon::Cloud,
    }
}

pub(super) const fn known_icon(kf: KnownFolder) -> Icon {
    match kf {
        // A person, not the house: the house is the Home page.
        KnownFolder::Profile => Icon::KfUser,
        KnownFolder::Desktop => Icon::KfDesktop,
        KnownFolder::Downloads => Icon::KfDownload,
        KnownFolder::Documents => Icon::KfDocuments,
        KnownFolder::Pictures => Icon::KfPictures,
        KnownFolder::Music => Icon::KfMusic,
        KnownFolder::Videos => Icon::KfVideos,
    }
}

/// Lets sidebar items take dropped files, from Iris or from Windows Explorer, as the drop policy
/// says for `place`, with its countdown's bar.
trait FileDropTarget: Sized {
    fn with_file_drop(self, place: DropPlace, cx: &App) -> Self;
}

impl FileDropTarget for gpui::Stateful<gpui::Div> {
    fn with_file_drop(self, place: DropPlace, cx: &App) -> Self {
        self.relative()
            .children(place.spring_bar(cx))
            .drop_target(place)
    }
}

impl Workspace {
    /// The spring-loading target for a drag resting on a place of window `ws`: its current tab.
    pub(super) fn tab_target(ws: &gpui::WeakEntity<Self>) -> crate::spring::Target {
        crate::spring::Target::Workspace(ws.clone())
    }

    /// The shelf (its sidebar row, the rail's button) as a place that takes file drags: they join
    /// it.
    pub(super) fn shelf_drop_place(key: &str, ws: gpui::WeakEntity<Self>) -> DropPlace {
        DropPlace::new(DropTarget::Shelf, Self::tab_target(&ws))
            .key(key.to_owned())
            .on_add(move |added, _, cx| {
                if let Added::Shelf(items) = added {
                    let _ = ws.update(cx, |ws, cx| ws.add_to_shelf_from_drop(items, cx));
                }
            })
    }
}

impl Workspace {
    /// A tab row's element id, keyed by the tab's identity rather than its place: GPUI keeps the
    /// hover and tooltip state per id, so a place-based id left a moved tab with the tooltip of
    /// the tab that used to sit there.
    #[cfg(test)]
    pub(crate) fn tab_row_id(&self, ix: usize) -> gpui::ElementId {
        ("tab", self.tabs.get(ix).map_or(u64::MAX, |t| t.id)).into()
    }

    /// What a tab shows on hover: the full path of its folder (one line per side of a split
    /// tab); a page's own name for Home, Settings and the like.
    #[cfg(test)]
    pub(crate) fn tab_tip(&self, ix: usize, cx: &App) -> Option<String> {
        let tab = self.tabs.get(ix)?;
        Self::tip_of(tab, &self.pane_pages(tab), cx)
    }

    /// The page over each of `tab`'s panes, as [`Self::page_title`] gives it. A tab's row asks
    /// for them once, for its titles, its tooltip and its icon.
    pub(super) fn pane_pages(&self, tab: &Tab) -> Vec<Option<(String, Icon)>> {
        tab.panes
            .iter()
            .map(|p| self.page_title(p.view.entity_id()))
            .collect()
    }

    /// [`Self::tab_tip`] from `pages`, the [`Self::pane_pages`] of `tab`.
    pub(super) fn tip_of(tab: &Tab, pages: &[Option<(String, Icon)>], cx: &App) -> Option<String> {
        let lines: Vec<String> = tab
            .panes
            .iter()
            .zip(pages)
            .filter_map(|(p, page)| {
                let title = match page {
                    Some((title, _)) => Some(title.clone()),
                    None => p
                        .view
                        .read(cx)
                        .display_path()
                        .map(|path| path.display().to_string()),
                }?;
                Some(if let Some(position) = p.group.position() {
                    format!("{position}  {title}")
                } else {
                    title
                })
            })
            .collect();
        (!lines.is_empty()).then(|| {
            lines.join(
                "
",
            )
        })
    }
}

impl Workspace {
    /// What the sidebar draws from the window's state this frame: the pages over the active tab,
    /// the active pane, the tabs. The sidebar redraws only when it changed.
    pub(super) fn sidebar_props(&self, cx: &mut App) -> SidebarProps {
        let mut rows = Vec::with_capacity(self.tabs.len());
        for (ix, tab) in self.tabs.iter().enumerate() {
            // Tabs showing Home, Settings or the Recycle Bin use that page's name and icon.
            let pages = self.pane_pages(tab);
            let group = tab.workspace.as_ref();
            let split = tab.is_split() && group.is_none();
            let active = if split { tab.active_pane } else { 0 };
            let titles: Vec<SharedString> = if let Some(group) = group {
                vec![group.state.name.clone().into()]
            } else {
                tab.panes
                    .iter()
                    .zip(&pages)
                    .map(|(p, page)| {
                        page.as_ref().map_or_else(
                            || p.view.read(cx).tab_title(),
                            |(title, _)| title.clone().into(),
                        )
                    })
                    .collect()
            };
            let glyph = |side: usize| {
                if group.is_some() {
                    return TabGlyph {
                        page: Some(Icon::Workspaces),
                        location_icon: Icon::Workspaces,
                        folder: None,
                    };
                }
                let view = tab.panes[side].view.read(cx);
                let page = pages[side].as_ref().map(|&(_, icon)| icon);
                TabGlyph::for_view(view, page)
            };
            let (split_progress, split_exit) = if group.is_some() {
                (0., None)
            } else {
                self.tab_lifecycle.split_visual(tab.id, split, cx)
            };
            rows.push(TabRow {
                id: tab.id,
                glyph: glyph(active),
                other_glyph: split.then(|| Box::new(glyph(1 - active))),
                tip: Self::tip_of(tab, &pages, cx),
                titles,
                positions: std::array::from_fn(|side| {
                    tab.panes.get(side).and_then(|p| p.group.position())
                }),
                pinned: tab.pinned,
                active_pane: active,
                pane_position: self.tab_lifecycle.pane_position(tab.id, active, cx),
                split_progress,
                preferred_width: gpui::px(0.),
                left_share: 0.5,
                split_exit,
                flash: self.tab_flash(ix),
                drop_recycle: self.pages.recycle.as_ref().is_some_and(|bin| {
                    bin.owner.view == tab.view().entity_id() && self.accepts_recycle_drop(bin, cx)
                }),
                view: tab.view().downgrade(),
            });
        }
        let slots = self.tab_lifecycle.slots(rows.iter().map(|row| row.id), cx);
        let tabs = TabsSnapshot {
            rows,
            slots,
            active: self.active,
            dragged: self.tab_drag.tab,
            reorder: Rc::clone(&self.tab_drag.tabs),
            layout: Rc::clone(&self.tab_layout),
        };
        SidebarProps {
            edit_sections: self
                .layout_editor
                .as_ref()
                .map(|ed| (ed.sidebar.clone(), ed.hidden_sections.clone(), ed.feedback)),
            fusion_width: self.fusion_sidebar_width(),
            vertical: !self.tabs_horizontal(cx),
            dock_offset: self.sidebar_width_motion.map(|motion| motion.offset(cx)),
            dock_rail_mix: self
                .sidebar_width_motion
                .map_or(0., |motion| motion.rail_mix(cx)),
            dock_visual: self
                .sidebar_width_motion
                .map(|motion| (motion.visual_width(cx), motion.floating(cx))),
            peek_width: None,
            collapsed: self.layout_editor.is_none() && Self::sidebar_collapsed(cx),
            use_drawer: !self.tabs_horizontal(cx) && self.narrow_sidebar_open,
            menu_open: self.menu.is_some(),
            home_open: self.home_open(),
            recycle_open: self.recycle_open(),
            settings_open: self.settings_open(),
            whats_new_open: self.whats_new_open(),
            #[cfg(feature = "plugins")]
            plugin_tab_open: self.plugin_tab(self.active_view().entity_id()).is_some(),
            #[cfg(feature = "plugins")]
            plugin_panels: self.pages.plugin_sidebar.clone(),
            view: Some(self.active_view().clone()),
            workspace_name: self.shown_workspace_name(),
            tabs,
        }
    }
}

/// The sidebar draws itself: the places, the tabs, the rows above and below them. What it does
/// to the window's tabs and panes goes through [`Sidebar::on_window`].
impl Sidebar {
    /// The folder the sidebar marks as the current location: none while a page (Home,
    /// Settings...) covers the active tab, as the folder under it isn't where the user is (#98).
    pub(super) fn here(&self, cx: &App) -> Option<PathBuf> {
        if self.props.page_shown() {
            return None;
        }
        self.props
            .view
            .as_ref()?
            .read(cx)
            .display_path()
            .map(Path::to_path_buf)
    }

    /// Settings entry pinned at the bottom of the sidebar.
    pub(super) fn render_sidebar_footer(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .relative()
            .flex_none()
            .flex()
            .flex_col()
            .child(self.render_settings_button(cx))
            .into_any_element()
    }

    /// The expanded sidebar in its own column, drawer, or peek overlay.
    pub(super) fn full_sidebar_body(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let horizontal = !self.props.vertical;
        let body = div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .when(horizontal, |d| {
                d.child(self.render_home_and_places(&[], cx))
            })
            .when(!horizontal, |d| {
                d.child(self.render_fused_sidebar(window, cx))
            });
        #[cfg(feature = "plugins")]
        let body = body.children(Workspace::render_plugin_sidebar(&self.props.plugin_panels));
        body.child(self.render_sidebar_footer(cx))
    }
}

impl Render for Sidebar {
    #[expect(
        clippy::too_many_lines,
        reason = "keeps the layout and its interaction handlers together"
    )]
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::redraw::drawing(cx.entity_id());
        self.window_scale.set(window.scale_factor());
        #[cfg(test)]
        {
            self.rendered_place_icons.borrow_mut().clear();
            self.rendered_home_win_icon.set(false);
            self.rendered_this_pc_win_icon.set(false);
            self.rendered_recycle_win_icon.set(false);
        }
        let collapsed = self.props.collapsed && !self.props.use_drawer;
        if !collapsed {
            let scroll = self.places_scroll.clone();
            let previous = (scroll.bounds().size, scroll.max_offset());
            let weak = cx.entity().downgrade();
            window.on_next_frame(move |_, cx| {
                if (scroll.bounds().size, scroll.max_offset()) != previous {
                    let _ = weak.update(cx, |_, cx| cx.notify());
                }
            });
        }
        let contents = if let Some(offset) = self.props.dock_offset {
            let width = if self.props.vertical {
                self.props.fusion_width
            } else {
                theme::sidebar_full_width()
            };
            let rail_mix = self.props.dock_rail_mix;
            let expanded = self
                .full_sidebar_body(window, cx)
                .w(width)
                .h_full()
                .relative()
                .left(offset)
                .opacity(1. - rail_mix);
            let expanded = if collapsed {
                crate::motion::inert(expanded)
            } else {
                expanded.into_any_element()
            };
            div()
                .id("sidebar-dock-content")
                .size_full()
                .relative()
                .child(expanded)
                .when(rail_mix > 0., |d| {
                    let rail = div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .h_full()
                        .opacity(rail_mix)
                        .child(self.render_rail(cx));
                    d.child(if collapsed {
                        rail.into_any_element()
                    } else {
                        crate::motion::inert(rail)
                    })
                })
                .into_any_element()
        } else if collapsed {
            match (self.peek.is_open(), self.render_peek(window, cx)) {
                (true, Some(peek)) => peek,
                (_, peek) => div()
                    .id("sidebar-rail-and-peek")
                    .size_full()
                    .relative()
                    .child(self.render_rail(cx))
                    .children(peek)
                    .into_any_element(),
            }
        } else {
            self.full_sidebar_body(window, cx).into_any_element()
        };
        let mut column = div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .when(
                self.props.dock_offset.is_some(),
                gpui::Styled::overflow_hidden,
            )
            .child(contents);
        if let Some((width, floating)) = self.props.dock_visual {
            let floating_at_edge = floating > 0.;
            column = div().size_full().relative().child(
                gpui::deferred(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .w(width)
                        .bottom_0()
                        .debug_selector(|| "sidebar-docking".to_owned())
                        .when(!theme::mica(), |d| d.bg(theme::frame()))
                        .when(floating_at_edge, |d| {
                            d.shadow(
                                theme::elev_float()
                                    .into_iter()
                                    .map(|mut s| {
                                        s.color.a *= floating;
                                        s
                                    })
                                    .collect(),
                            )
                        })
                        .occlude()
                        .overflow_hidden()
                        .child(div().absolute().inset_0().child(column)),
                )
                .with_priority(1),
            );
        }
        if let Some(menu) = self.render_favorites_more_menu(window, cx) {
            column = column.child(menu);
        }
        // A transition drawn in the sidebar (rows dropping in, a tab just opened to scroll to) is
        // still playing.
        if self.frame_wanted.take() {
            window.request_animation_frame();
        }
        column
    }
}

#[cfg(test)]
impl Workspace {
    /// The sidebar, which tests read and drive as a view of its own.
    pub(crate) const fn sidebar(&self) -> &Entity<Sidebar> {
        &self.sidebar
    }
}

/// The active tab's highlight at rest. The moving highlight uses the same look.
fn active_tab_layer() -> AnyElement {
    div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .rounded(theme::r_8())
        .bg(theme::active_tab_fill())
        // The outline goes inside: a shadow outside is cut off where a tile or a row touches the
        // edge of the scrolling sidebar (#220).
        .border_1()
        .border_color(theme::line())
        .into_any_element()
}

/// How [`active_tab_layer`] looks while the highlight travels between tabs.
fn active_tab_look() -> crate::motion::Look {
    crate::motion::Look {
        fill: theme::active_tab_fill(),
        line: Some(theme::line()),
        radius: theme::r_8(),
    }
}

/// Windows is removing or dismounting `drive` (from the taskbar or another app): every window moves
/// its tabs off it.
/// A drive came or went: every window's sidebar reads its drives again (#330), the drives read
/// once and the list shared by all panes of all windows.
pub(crate) fn reload_places_everywhere(cx: &mut App) {
    let mut targets = Vec::new();
    for window in cx.windows() {
        if let Some(workspace) = window.downcast::<Workspace>() {
            let _ = workspace.update(cx, |ws, _, cx| targets.extend(ws.places_targets(cx)));
        }
    }
    crate::explorer::reload_places_of(targets);
}

/// A remote folder changed outside Iris's own operations (a program moved cut items out of it,
/// #529): the panes showing it, in every window, relist.
pub(crate) fn reload_remote_everywhere(folder: &Path, cx: &mut App) {
    for window in cx.windows() {
        if let Some(workspace) = window.downcast::<Workspace>() {
            let _ = workspace.update(cx, |ws, _, cx| ws.reload_remote(folder, None, cx));
        }
    }
}

pub(crate) fn leave_drive_everywhere(drive: &Path, cx: &mut App) {
    for window in cx.windows() {
        if let Some(workspace) = window.downcast::<Workspace>() {
            let _ = workspace.update(cx, |ws, _, cx| ws.leave_drive(drive, cx));
        }
    }
}
