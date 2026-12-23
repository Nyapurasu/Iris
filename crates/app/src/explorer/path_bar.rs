//! Path bar: breadcrumbs, the › and "…" folder menus, and autocomplete while typing a path.
//!
//! - The bar sits in each pane's first row, between Up and the view buttons (see
//!   `explorer/top_bar.rs`). Its width comes from the pane's, never from the path (#528, see
//!   `explorer/fold.rs`); a path too long for it collapses levels into "…", the drive and the
//!   current folder staying. It is always drawn as a field, the search box's (#646), so it
//!   reads as one box apart from the buttons beside it.
//! - A segment navigates; a click on the blank end of the bar starts editing (also Ctrl+L, Alt+D).
//! - A › between segments lists the folders in the level to its left (current one in bold) for
//!   jumping to siblings; the trailing › lists subfolders. The collapsed "…" lists the hidden
//!   levels. The › before the first segment lists Home, Documents, every drive with its free space
//!   and the network shares opened before (#354). The menu opens under the bar, or above it when
//!   there is no room below.
//! - While typing, matching folders show below: Up/Down to pick, Tab to complete, Enter to go.
//! - The Home page has the bar too, reading "Home" (#479, `Explorer::render_home_path_row`): it
//!   edits the same way, and Esc gives the keyboard back to the page.
//!
//! Folder listing always runs on a background thread; results carry a request id and stale ones are
//! dropped.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{
    AnimationExt as _, AnyElement, App, Bounds, ClickEvent, Context, Entity, FocusHandle,
    Focusable as _, KeyBinding, MouseDownEvent, Pixels, SharedString, Subscription, Window,
    actions, anchored, canvas, deferred, div, point, prelude::*, px, svg,
};
use iris_core::NavKind;
use iris_core::entry::Entry;
use iris_core::filetype::FileKind;
use rust_i18n::t;

use super::drop_policy::{Role, Target as DropTarget};
use super::{
    AppEvent, DropPlace, Explorer, ExplorerEvent, Look, TakesDrops as _, kind_icon, spawn_thread,
};
use crate::a11y::A11yExt as _;
use crate::assets::Icon;
use crate::components::{Button, ButtonVariant, IconButton, IconButtonSize, MenuRow};
use crate::text_input::{InputEvent, TextInput};
use crate::theme::{self, UiFont as _};
use crate::workspace::TooltipBelowExt as _;

actions!(explorer, [PathUp, PathDown, PathAccept, PathClose]);

/// Shared by the file and settings address bars. Only the label and its natural width change.
pub(crate) fn omnibox_submit_pill(id: &'static str, label: String) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .relative()
        .a11y_button(label.clone())
        .flex_none()
        .flex()
        .items_center()
        .gap(theme::s_2())
        .px(theme::s_4())
        .h(theme::scaled_px(22.))
        .rounded(theme::R_FULL)
        .bg(theme::selection())
        .text_color(theme::text())
        .text_size(theme::fs_12())
        .whitespace_nowrap()
        .cursor_pointer()
        .hover(|d| d.bg(theme::wash_strong()))
        .on_mouse_down(gpui::MouseButton::Left, |_, window, cx| {
            window.prevent_default();
            cx.stop_propagation();
        })
        .child(
            svg()
                .path(Icon::CornerDownLeft.path())
                .size(theme::scaled_px(14.))
                .flex_none()
                .text_color(theme::text()),
        )
        .child(label)
}

pub(crate) fn omnibox_accessory_appear(
    pill: gpui::Stateful<gpui::Div>,
    id: &'static str,
) -> AnyElement {
    if crate::motion::enabled() {
        pill.with_animation(id, crate::motion::fast(), |pill, t| {
            crate::motion::fade_in(pill, 0.88 + 0.12 * t)
        })
        .into_any_element()
    } else {
        pill.into_any_element()
    }
}

/// Reserve a blank editing target after the breadcrumbs.
fn path_blank_min() -> gpui::Pixels {
    crate::theme::scaled_px(40.)
}
/// A light wash follows the toolbar material without adding an opaque white panel.
/// Editing uses the same focus treatment as search.
fn path_field(editing: bool) -> (gpui::Rgba, gpui::Rgba) {
    if !editing && !theme::is_dark() {
        (theme::light_address_fill(false), theme::clear())
    } else {
        crate::components::search_field(editing, false)
    }
}

fn path_separator_ink() -> gpui::Rgba {
    if theme::is_dark() {
        theme::text_subtle()
    } else {
        theme::text_muted()
    }
}
/// How much more readily the levels above the current folder shrink than the current folder
/// itself, once collapsing levels into "…" isn't enough (a single very long name).
const CRUMBS_GIVE_WAY: f32 = 1000.;
/// Folder menu width
fn popup_w() -> gpui::Pixels {
    crate::theme::scaled_px(260.)
}
/// The drive menu is wider: its rows also show free space.
fn roots_popup_w() -> gpui::Pixels {
    crate::theme::scaled_px(320.)
}
fn popup_max_h() -> gpui::Pixels {
    crate::theme::scaled_px(360.)
}

pub(super) fn bind_keys(cx: &mut App) {
    let bar = Some("PathBar");
    let popup = Some("PathPopup");
    cx.bind_keys([
        KeyBinding::new("up", PathUp, bar),
        KeyBinding::new("down", PathDown, bar),
        KeyBinding::new("tab", PathAccept, bar),
        KeyBinding::new("up", PathUp, popup),
        KeyBinding::new("down", PathDown, popup),
        KeyBinding::new("enter", PathAccept, popup),
        KeyBinding::new("escape", PathClose, popup),
    ]);
}

/// Which button opened the path bar's menu (that button draws as open).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Menu {
    /// A › between segments (the folders of a level), or "…" (the collapsed levels).
    Levels,
    /// The trailing › (subfolders of the current folder).
    Tail,
    /// The › before the first segment: Home, Documents, the drives and network shares (#354).
    Roots,
}

/// What a menu row opens.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Go {
    Folder(PathBuf),
    /// Iris's Home page (the workspace opens it).
    Home,
}

/// A row of the › and "…" menus.
#[derive(Clone, Debug)]
struct PopupItem {
    name: String,
    go: Go,
    /// `None`: the folder icon.
    icon: Option<Icon>,
    /// Muted text at the end of the row (a drive's free space).
    detail: Option<String>,
    /// Starts a group: a line above it.
    group: bool,
}

impl PopupItem {
    const fn folder(name: String, path: PathBuf) -> Self {
        Self {
            name,
            go: Go::Folder(path),
            icon: None,
            detail: None,
            group: false,
        }
    }

    fn path(&self) -> Option<&Path> {
        match &self.go {
            Go::Folder(path) => Some(path),
            Go::Home => None,
        }
    }
}

/// The path bar's own state: the box a path is typed in and whether it is, the folder menus of
/// its › and "…" buttons, the autocomplete under the box and where the bar was last drawn.
/// Mostly this module reads or changes it; the rest of the pane goes through the path bar's
/// methods on [`Explorer`], and the pane row measures the slot it fills.
pub(super) struct PathBar {
    /// The box a path is typed in.
    pub(super) input: Entity<TextInput>,
    /// Folder dropdown opened from a breadcrumb chevron or the overflow button.
    popup: Option<PathPopup>,
    /// The folder dropdown a press outside it just closed.
    popup_dismissed: Option<Dismissed>,
    pub(super) address: super::address::Address,
    /// Where the bar was last laid out (menus align to it).
    bounds: PathBounds,
    /// A path is being typed in the box (it shows instead of the breadcrumbs).
    pub(super) editing: bool,
    /// Set while the bar is drawn on the Home page shown over this pane rather than in the
    /// pane's own row (#479): the page's focus, where the keyboard goes back to instead of the
    /// list. The bar reads "Home" then, and a folder it opens goes through the workspace, which
    /// closes the page as for a folder picked on it. Set by whichever row draws the bar, and by
    /// Ctrl+L on Home.
    pub(super) home: Option<FocusHandle>,
    pub(super) virtual_label: &'static str,
    /// Width of the title bar slot the bar fills.
    pub(super) slot: SlotWidth,
    /// Chrome-style bookmark editor popover opened from the address bar star button.
    bookmark: Option<BookmarkPopover>,
    /// Serial incremented each time the bookmark popover opens (replays entrance animation).
    bookmark_serial: u64,
    /// Dismissed bookmark popover fading out.
    bookmark_closing: Option<crate::motion::Leaving<BookmarkClosing>>,
    /// Last painted bounds of the address bar star button.
    star_bounds: PathBounds,
    /// The width the slot gets in the frame being drawn, worked out from the row's layout (see
    /// [`Self::room`]); `None` while the row is squeezed or not measured yet.
    ahead: std::cell::Cell<Option<Pixels>>,
}

impl PathBar {
    /// The room the breadcrumbs fit in: the slot's width this frame when the row's layout says
    /// it, else the one measured on the frame before. The measured width is a frame late
    /// when the row's info changes with the folder (going up selects the folder left, which
    /// swaps the buttons), which made the levels fold wrongly for a frame (#2129).
    pub(super) fn room(&self) -> Pixels {
        self.ahead.get().unwrap_or_else(|| self.slot.get())
    }

    /// Records the slot's width for this frame from the row's layout, or forgets it.
    pub(super) fn set_ahead(&self, width: Option<Pixels>) {
        self.ahead.set(width);
    }

    pub(super) fn new(input: Entity<TextInput>) -> Self {
        Self {
            input,
            popup: None,
            popup_dismissed: None,
            address: super::address::Address::default(),
            bounds: PathBounds::default(),
            editing: false,
            home: None,
            virtual_label: "home.title",
            slot: SlotWidth::default(),
            ahead: std::cell::Cell::new(None),
            bookmark: None,
            bookmark_serial: 0,
            bookmark_closing: None,
            star_bounds: PathBounds::default(),
        }
    }

    pub(super) fn close_bookmark(&mut self) {
        self.bookmark = None;
        self.bookmark_closing = None;
    }

    /// The bar is drawn on the Home page (#479).
    pub(super) const fn on_home(&self) -> bool {
        self.home.is_some()
    }

    /// Starts editing with `text` in the box, all of it selected; Tab completes once it changes.
    pub(super) fn begin_edit(&mut self, text: String, cx: &mut App) {
        self.input.update(cx, |input, cx| {
            input.set_text(text, cx);
            input.select_all_text(cx);
        });
    }
}

/// Folder menu opened from › or "…".
struct PathPopup {
    /// What it opens under (logical pixels): the bar's height, from just left of the › pressed,
    /// so it flips above the bar rather than over it when there is no room below.
    control: Bounds<Pixels>,
    /// None while reading
    items: Option<Vec<PopupItem>>,
    icons: Vec<Option<Arc<gpui::RenderImage>>>,
    /// The entry on the current path (in bold)
    current: Option<PathBuf>,
    /// The keyboard row, on the current entry until an arrow key moves it.
    highlighted: Option<usize>,
    /// Whether the keyboard row is lit: once an arrow key moved it, or when opened with the keys.
    /// Opened with the mouse, the row under the pointer is the only one lit.
    keyboard: bool,
    menu: Menu,
    /// Opened by a drag held over the "…": drawn in the pane, and its rows take the drop. Closes
    /// when the drag ends.
    drag: bool,
    request: u64,
    focus: FocusHandle,
    /// The window it is drawn in (`popup.rs`).
    popup: crate::popup::Single,
    /// Where the list is scrolled, and its scrollbar's state (the same bar as the sidebar's).
    scroll: gpui::ScrollHandle,
    scrollbar: crate::scrollbar::ScrollbarDrag,
}

/// The › or "…" menu a press outside it closed: which one (`menu`, `current`) and where the
/// press was. The release of that press on the button that opened it would open it again; it
/// stays closed instead, as a menu does when its button is pressed again.
struct Dismissed {
    menu: Menu,
    current: Option<PathBuf>,
    at: gpui::Point<Pixels>,
}

/// Chrome-style bookmark editor popover opened by clicking the star in the address bar.
struct BookmarkPopover {
    path: PathBuf,
    just_added: bool,
    name_input: Entity<TextInput>,
    group: Option<String>,
    group_menu_open: bool,
    creating_group: bool,
    group_input: Entity<TextInput>,
    _subscriptions: [Subscription; 2],
}

/// Snapshot kept briefly so a dismissed bookmark popover can fade and slide out.
#[derive(Clone)]
struct BookmarkClosing {
    pos: gpui::Point<Pixels>,
    title: String,
    name: String,
    group_label: String,
}

/// Path bar bounds after layout (menus align to it).
type PathBounds = Rc<Cell<Bounds<Pixels>>>;
/// Width of the title bar slot holding the path bar and the drag area after it, after layout (the
/// breadcrumbs collapse to fit it).
pub(crate) type SlotWidth = Rc<Cell<Pixels>>;

fn next_request() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Everything in `dir`, or a server's shares for `\\nas` (no folder there to list). Blocks; call
/// from a background thread.
pub(super) fn list_blocking(
    fs: &dyn iris_core::Fs,
    probe: Option<&dyn iris_core::net::NetProbe>,
    dir: &Path,
) -> std::io::Result<Vec<Entry>> {
    if let Some((probe, server)) = probe.zip(iris_core::net::share_server(dir)) {
        return probe
            .shares(server)
            .map(|shares| iris_core::net::share_entries(&shares));
    }
    if let Some(Err(err)) = probe.and_then(|probe| probe.reconnect(dir)) {
        return Err(err);
    }
    fs.read_dir(dir)
        .map(|iter| iter.filter_map(Result::ok).collect())
}

impl Explorer {
    // ───────────────────────── Folder menus (› and "…") ─────────────────────────

    /// List folders in `dir` in the background. Results go to `handle_path_folders`.
    /// Lists the folders in `dir` on a background thread. Hidden ones are kept: the › menu and
    /// autocomplete each apply the list's hidden rules when they use the result.
    fn list_folders(&self, dir: PathBuf, request: u64) {
        let fs = Arc::clone(&self.services.fs);
        let probe = self.services.shell.net_probe();
        let tx = self.events_tx.clone();
        spawn_thread("path-folders", move || {
            let mut folders: Vec<Entry> = list_blocking(&*fs, probe.as_deref(), &dir)
                .unwrap_or_default()
                .into_iter()
                .filter(Entry::is_dir_like)
                .collect();
            folders.sort_by(|a, b| iris_core::sort::natural_cmp(&a.sort_key, &b.sort_key));
            let _ = tx.send(AppEvent::PathFolders {
                request,
                dir,
                folders,
            });
        });
    }

    fn open_path_popup(
        &mut self,
        items: Option<Vec<PopupItem>>,
        current: Option<PathBuf>,
        menu: Menu,
        at: Pixels,
        keys: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> u64 {
        let request = next_request();
        if let Some(previous) = self.path_bar.popup.take() {
            previous.popup.dismiss(cx);
        }
        let bar = self.path_bar.bounds.get();
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let highlighted = items
            .as_deref()
            .and_then(|items| current_row(items, current.as_deref()));
        let popup = crate::popup::Single::dropdown(format!("path-{menu:?}-{at:?}-{current:?}"));
        self.path_bar.popup = Some(PathPopup {
            control: Bounds::from_corners(
                point(at - theme::s_8(), bar.top()),
                point(at + theme::s_8(), bar.bottom()),
            ),
            items,
            icons: Vec::new(),
            current,
            highlighted,
            keyboard: keys,
            menu,
            drag: false,
            request,
            focus,
            popup,
            scroll: gpui::ScrollHandle::new(),
            scrollbar: crate::scrollbar::ScrollbarDrag::default(),
        });
        cx.notify();
        request
    }

    /// A drag held over the "…" long enough: list the hidden `levels` as drop targets under the
    /// pointer. Nothing is focused or navigated.
    pub(crate) fn open_levels_for_drag(
        &mut self,
        levels: Vec<(String, PathBuf)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let items = levels
            .into_iter()
            .map(|(name, path)| PopupItem::folder(name, path))
            .collect();
        let at = window.mouse_position().x;
        self.open_path_popup(Some(items), None, Menu::Levels, at, false, window, cx);
        if let Some(popup) = self.path_bar.popup.as_mut() {
            popup.drag = true;
        }
    }

    /// › clicked (with the keys: `keys`): list folders in `dir` with `current` in bold.
    pub(crate) fn show_folders(
        &mut self,
        dir: PathBuf,
        current: Option<PathBuf>,
        at: Pixels,
        keys: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let menu = if current.is_none() {
            Menu::Tail
        } else {
            Menu::Levels
        };
        let request = self.open_path_popup(None, current, menu, at, keys, window, cx);
        self.list_folders(dir, request);
    }

    /// The first segment of the current path (the drive, or `\\server`). None on Home, which is
    /// on no drive.
    fn current_root(&self) -> Option<PathBuf> {
        if self.path_bar.on_home() {
            return None;
        }
        self.display_path()
            .map_or_default(iris_core::path::breadcrumbs)
            .into_iter()
            .next()
            .map(|(_, path)| path)
    }

    /// The › before the first segment clicked (with the keys: `keys`): Home, Documents, every
    /// drive with its free space, and the network shares opened before, the drive the path is on
    /// in bold. All of it is already loaded (the sidebar's places), so nothing is read here.
    pub(crate) fn show_roots(
        &mut self,
        at: Pixels,
        keys: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let items = self.root_items(cx);
        let current = self.current_root();
        self.open_path_popup(Some(items), current, Menu::Roots, at, keys, window, cx);
    }

    fn root_items(&self, cx: &mut App) -> Vec<PopupItem> {
        use crate::shell::{KnownFolder, PlaceKind};
        let mut items = vec![PopupItem {
            name: t!("home.title").into_owned(),
            go: Go::Home,
            icon: Some(Icon::KfHome),
            detail: None,
            group: false,
        }];
        if let Some(docs) = self
            .places
            .iter()
            .find(|p| p.kind == PlaceKind::Folder(KnownFolder::Documents))
        {
            items.push(PopupItem {
                icon: Some(Icon::KfDocuments),
                ..PopupItem::folder(docs.label.clone(), docs.path.clone())
            });
        }
        let mut group = true;
        for place in self.places.iter() {
            let PlaceKind::Drive { space, .. } = place.kind else {
                continue;
            };
            let detail = space.filter(|&(_, total)| total > 0).map(|(free, total)| {
                t!(
                    "home.space",
                    free = iris_core::format::format_size(free),
                    total = iris_core::format::format_size(total)
                )
                .into_owned()
            });
            items.push(PopupItem {
                icon: Some(crate::workspace::place_icon(place.kind)),
                detail,
                group: std::mem::take(&mut group),
                ..PopupItem::folder(
                    crate::place_names::place_label(&self.display.place_names, place),
                    place.path.clone(),
                )
            });
        }
        // Network: the shares opened before, by name, as the sidebar's Network lists them.
        let mut shares = crate::settings::SettingsStore::global(cx)
            .read(cx)
            .settings
            .net_places
            .clone();
        shares.sort_by_cached_key(|s| s.to_string_lossy().to_lowercase());
        let mut group = true;
        for share in shares {
            let name = crate::place_names::shown_name(&self.display.place_names, &share)
                .unwrap_or_else(|| crate::place_names::share_label(&share));
            items.push(PopupItem {
                icon: Some(Icon::NetDrive),
                group: std::mem::take(&mut group),
                ..PopupItem::folder(name, share)
            });
        }
        items
    }

    /// Whether click `e` on the button of the menu (`menu`, `current`) releases the press that
    /// just closed that same menu: then it stays closed.
    fn reopens_dismissed(&mut self, menu: Menu, current: Option<&Path>, e: &ClickEvent) -> bool {
        let dismissed = self.path_bar.popup_dismissed.take();
        match (dismissed, e) {
            (Some(d), ClickEvent::Mouse(click)) => {
                d.menu == menu && d.current.as_deref() == current && d.at == click.down.position
            }
            _ => false,
        }
    }

    pub(super) fn close_path_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(popup) = self.path_bar.popup.take() {
            popup.popup.dismiss(cx);
            self.path_bar_done(window, cx);
            cx.notify();
        }
    }

    /// The keyboard leaves the path bar or its menu: back to the list, or on Home to the page.
    pub(super) fn path_bar_done(&self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = self.path_bar.home.as_ref().unwrap_or(&self.list_focus);
        window.focus(focus, cx);
    }

    /// Opens `target` picked or typed in the path bar: here, or on Home through the workspace,
    /// which closes the page as for a folder picked on it (#479).
    pub(super) fn open_from_path_bar(&mut self, target: PathBuf, cx: &mut Context<Self>) {
        if self.path_bar.on_home() {
            cx.emit(ExplorerEvent::PathFromHome(target));
        } else {
            self.navigate(target, NavKind::New, cx);
        }
    }

    pub(super) fn handle_path_folders(
        &mut self,
        request: u64,
        dir: &Path,
        folders: Vec<Entry>,
        cx: &mut Context<Self>,
    ) {
        let show_hidden = self.display.show_hidden;
        if let Some(popup) = self
            .path_bar
            .popup
            .as_mut()
            .filter(|p| p.request == request)
        {
            // Same rules as the list, so protected system folders and dot folders follow their
            // settings here too.
            let items: Vec<PopupItem> = folders
                .iter()
                .filter(|e| !e.concealed(show_hidden))
                .map(|e| {
                    let name = e.name.to_string();
                    let path = dir.join(&name);
                    PopupItem::folder(name, path)
                })
                .collect();
            popup.highlighted = current_row(&items, popup.current.as_deref());
            popup.items = Some(items);
            cx.notify();
        }
    }

    fn popup_go(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let target = self
            .path_bar
            .popup
            .as_ref()
            .and_then(|p| p.items.as_ref()?.get(ix).map(|item| item.go.clone()));
        self.close_path_popup(window, cx);
        match target {
            Some(Go::Folder(target)) => self.open_from_path_bar(target, cx),
            Some(Go::Home) => cx.emit(super::ExplorerEvent::OpenHome),
            None => {}
        }
    }

    pub(super) fn clear_suggestions(&mut self) {
        self.path_bar.address.clear();
    }

    // ───────────────────────── Keyboard ─────────────────────────

    fn move_path_highlight(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.path_bar.editing && self.path_bar.address.open {
            self.path_bar.address.move_selection(forward);
            cx.notify();
            return;
        }
        if let Some(popup) = &mut self.path_bar.popup {
            let count = popup.items.as_ref().map_or(0, Vec::len);
            if count > 0 {
                popup.highlighted = Some(match popup.highlighted {
                    None if forward => 0,
                    None => count - 1,
                    Some(i) if forward => (i + 1) % count,
                    Some(i) => (i + count - 1) % count,
                });
                popup.keyboard = true;
                cx.notify();
            }
        }
    }

    pub(super) fn path_up(&mut self, _: &PathUp, _: &mut Window, cx: &mut Context<Self>) {
        if !self.path_bar.address.open || !self.move_dropdown(false, cx) {
            self.move_path_highlight(false, cx);
        }
    }

    pub(super) fn path_down(&mut self, _: &PathDown, _: &mut Window, cx: &mut Context<Self>) {
        if !self.path_bar.address.open || !self.move_dropdown(true, cx) {
            self.move_path_highlight(true, cx);
        }
    }

    pub(super) fn path_accept(
        &mut self,
        _: &PathAccept,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.path_bar.editing && self.complete_address(window, cx) {
            return;
        }
        if self.address_search_focused(cx) && !self.path_bar.input.read(cx).text().trim().is_empty()
        {
            self.enter_panel(window, cx);
        } else if let Some(ix) = self.path_bar.popup.as_ref().and_then(|p| p.highlighted) {
            self.popup_go(ix, window, cx);
        } else if self.path_bar.popup.is_none() {
            cx.emit(ExplorerEvent::StepStop(true));
        }
    }

    pub(super) fn path_close(
        &mut self,
        _: &PathClose,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_path_popup(window, cx);
    }

    // ───────────────────────── Rendering ─────────────────────────

    /// The folder's breadcrumbs, a renamed drive or network place under its name.
    fn display_crumbs(&self) -> Vec<(String, PathBuf)> {
        let mut crumbs = self
            .display_path()
            .map_or_default(iris_core::path::breadcrumbs);
        for (label, path) in &mut crumbs {
            if let Some(name) = crate::place_names::shown_name(&self.display.place_names, path)
                .or_else(|| self.localized.of(path).map(str::to_owned))
            {
                *label = name;
            }
        }
        crumbs
    }

    /// The drawn width of each breadcrumb (with its leading ›), and of the "…" piece.
    fn crumb_widths(crumbs: &[(String, PathBuf)], window: &Window) -> (Vec<Pixels>, Pixels) {
        // Laid out rounded up to whole pixels, as every text is.
        let text_w = |text: &str, size: Pixels, weight: gpui::FontWeight| {
            super::top_bar::text_width(text, size, weight, window).ceil()
        };
        let pad = theme::s_6() * 2.;
        let last = crumbs.len().saturating_sub(1);
        let widths = crumbs
            .iter()
            .enumerate()
            .map(|(i, (label, _))| {
                // Same sizes as `crumb_piece`: the current folder is larger and semibold.
                let (size, weight) = if i == last {
                    (theme::fs_15(), theme::FW_STRONG)
                } else {
                    (theme::fs_14(), gpui::FontWeight::NORMAL)
                };
                let chevron = if i > 0 { theme::s_20() } else { px(0.) };
                chevron + text_w(label, size, weight) + pad
            })
            .collect();
        let more = theme::s_20() + text_w("…", theme::fs_14(), gpui::FontWeight::NORMAL) + pad;
        (widths, more)
    }

    /// The tag after the breadcrumbs, and whether it is a filter's. While search results show in
    /// place of the folder it says so (#562), with the place searched. A filtered pane beside the
    /// active one says its query: the search box shows the active pane's, and this keeps a
    /// filtered pane standing out at a glance (#216); a click brings it back to the box.
    fn path_tag(&self) -> Option<(String, bool)> {
        if let Some(place) = self.search_place() {
            return Some((t!("search.results_in", place = place).into_owned(), false));
        }
        let filtered = self.pane.split && !self.pane.active && !self.query.trim().is_empty();
        filtered
            .then(|| iris_core::index_query::split_file_formats(&self.query).1)
            .filter(|text| !text.is_empty())
            .map(|text| (text, true))
    }

    /// The room [`Self::path_tag`] takes after the breadcrumbs (none without a tag).
    fn search_tag_width(&self, window: &Window) -> Pixels {
        self.path_tag().map_or(Pixels::ZERO, |(label, filter)| {
            let text = super::top_bar::text_width(
                &label,
                theme::fs_12(),
                gpui::FontWeight::NORMAL,
                window,
            )
            .ceil()
            .min(tag_text_max());
            let clear = if filter {
                theme::s_16() + theme::s_2()
            } else {
                Pixels::ZERO
            };
            theme::s_4() + theme::s_6() * 2. + theme::icon_sm() + theme::s_4() + text + clear
        })
    }

    fn narrow_path_slot(slot: Pixels, compact: bool) -> bool {
        compact || (slot > px(0.) && slot < theme::scaled_px(180.))
    }

    /// The path bar's room outside its breadcrumbs: the bar's line and padding, the leading and
    /// trailing › and the blank area for clicking to edit.
    fn path_chrome(narrow: bool) -> Pixels {
        let blank = if narrow {
            theme::s_8()
        } else {
            path_blank_min()
        };
        px(2.) + theme::s_6() * 2. + theme::s_20() * 2. + blank
    }

    /// Segments to draw (index, name and path; None is the collapsed "…"), total count, and the
    /// collapsed segments.
    ///
    /// The whole path shows whenever it fits the bar; only when it doesn't do levels collapse
    /// into "…", from the middle outwards (see [`super::layout::collapse_crumbs`]), keeping the
    /// drive and the current folder. The bar's width doesn't depend on the path (#528).
    #[expect(
        clippy::type_complexity,
        reason = "crumbs with their collapsed levels, taken apart right at the call"
    )]
    fn shown_crumbs(
        &self,
        compact: bool,
        window: &Window,
    ) -> (
        Vec<(usize, Option<(String, PathBuf)>)>,
        usize,
        Vec<(String, PathBuf)>,
    ) {
        let crumbs = self.display_crumbs();
        let total = crumbs.len();
        // Too narrow even for "… › current folder" (a split pane or narrow window): keep just the
        // current folder (#620). Up still goes up.
        let slot = self.path_bar.room();
        if total > 1 && slot > px(0.) && slot < theme::scaled_px(140.) {
            let hidden = crumbs[..total - 1].to_vec();
            let current = crumbs.into_iter().last();
            return (vec![(total - 1, current)], total, hidden);
        }
        let narrow = Self::narrow_path_slot(slot, compact);
        if total == 2 && slot > px(0.) {
            let avail = slot - Self::path_chrome(narrow) - self.search_tag_width(window);
            let (widths, _) = Self::crumb_widths(&crumbs, window);
            if widths.len() == 2
                && widths[0] + widths[1] > avail
                && avail < widths[0] + theme::scaled_px(64.)
            {
                let mut iter = crumbs.into_iter();
                if let (Some(first), current) = (iter.next(), iter.next()) {
                    return (vec![(1, current)], total, vec![first]);
                }
                return (Vec::new(), total, Vec::new());
            }
        }
        let Some(hide) = self.crumbs_to_hide(&crumbs, compact, window) else {
            let shown = crumbs
                .into_iter()
                .enumerate()
                .map(|(i, c)| (i, Some(c)))
                .collect();
            return (shown, total, Vec::new());
        };
        let hidden = crumbs[hide.clone()].to_vec();
        let mut shown = Vec::with_capacity(total - hidden.len() + 1);
        for (i, crumb) in crumbs.into_iter().enumerate() {
            if i == hide.start {
                shown.push((i, None));
            }
            if !hide.contains(&i) {
                shown.push((i, Some(crumb)));
            }
        }
        (shown, total, hidden)
    }

    /// Levels to collapse so the breadcrumbs fit the path bar as laid out on the last frame
    /// (`None`: everything fits, or the bar hasn't been measured yet). `compact`: the bar is
    /// shrunk for the search box, so only the current folder shows.
    fn crumbs_to_hide(
        &self,
        crumbs: &[(String, PathBuf)],
        compact: bool,
        window: &Window,
    ) -> Option<std::ops::Range<usize>> {
        let slot = self.path_bar.room();
        if slot <= px(0.) {
            return None;
        }
        // Shrunk for the search box: just "… › current folder".
        if compact && crumbs.len() > 1 {
            return Some(0..crumbs.len() - 1);
        }
        // The slot is the bar's share of the pane row and what the rest left over, the same in
        // every folder (`Explorer::row_layout`, #528): the levels fold to fit it. Search results
        // shown here take the room of their tag too (#562).
        let avail = slot
            - Self::path_chrome(Self::narrow_path_slot(slot, compact))
            - self.search_tag_width(window);
        let (widths, more) = Self::crumb_widths(crumbs, window);
        super::layout::collapse_crumbs(&widths, avail, more)
    }

    /// The path bar's slot in the pane row: the bar fills it. `compact`: the slot is narrow, so it
    /// shows only the current folder.
    pub(super) fn render_path_slot(
        &mut self,
        compact: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let slot = Rc::clone(&self.path_bar.slot);
        // The breadcrumbs collapse based on this width: when it changes, draw once more with the
        // new value (the slot's width doesn't depend on its content, so this settles at once).
        // On the next frame: a refresh while drawing is dropped, which left the row a resize
        // step behind (#528).
        let capture = canvas(
            move |b, window, _| {
                if slot.replace(b.size.width) != b.size.width {
                    window.on_next_frame(|window, _| window.refresh());
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .size_full();
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .child(capture)
            .child(self.render_path_bar(compact, window, cx))
            .into_any_element()
    }

    /// The › before the first segment: Home, Documents, the drives and network shares (#354).
    fn roots_chevron(open: bool, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        chevron("crumb-roots", open, t!("a11y.roots"))
            .debug_selector(|| "crumb-roots".to_owned())
            .a11y_on_expand(crumb_roots(cx.entity().downgrade()))
            .on_click(cx.listener(|this, e: &ClickEvent, window, cx| {
                cx.stop_propagation();
                let root = this.current_root();
                if this.reopens_dismissed(Menu::Roots, root.as_deref(), e) {
                    return;
                }
                this.show_roots(e.position().x, e.is_keyboard(), window, cx);
            }))
    }

    /// The › after the last segment: the subfolders of the folder shown.
    fn tail_chevron(dir: PathBuf, open: bool, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        chevron_button("crumb-tail", open, Some(&dir))
            .a11y_on_expand(crumb_folders(
                cx.entity().downgrade(),
                Some(dir.clone()),
                None,
            ))
            .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                cx.stop_propagation();
                if this.reopens_dismissed(Menu::Tail, None, e) {
                    return;
                }
                this.show_folders(
                    dir.clone(),
                    None,
                    e.position().x,
                    e.is_keyboard(),
                    window,
                    cx,
                );
            }))
    }

    #[expect(
        clippy::too_many_lines,
        reason = "handles both inline path editing and breadcrumb bar rendering"
    )]
    fn render_path_bar(
        &mut self,
        compact: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let bounds = Rc::clone(&self.path_bar.bounds);
        // Menus and autocomplete line up with the bar: draw once more when it moves or resizes.
        let capture = canvas(
            move |b, window, _| {
                if bounds.replace(b) != b {
                    window.on_next_frame(|window, _| window.refresh());
                }
            },
            |_, (), _, _| {},
        )
        // Pinned to the corner: without insets it starts inside the bar's padding, and the
        // suggestions under the bar sat that far right of it.
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        // Reserve the same border width in both states so editing never moves the bar.
        let bar = address_field("path-bar", self.path_bar.editing)
            .debug_selector(|| "path-bar".to_owned())
            .child(capture);
        if self.path_bar.editing {
            return bar
                .key_context("PathBar")
                .capture_key_down(cx.listener(Self::dropdown_space))
                .on_action(cx.listener(Self::path_up))
                .on_action(cx.listener(Self::path_down))
                .on_action(cx.listener(Self::path_accept))
                // A press anywhere else ends editing, as clicking the list does, even on parts that
                // don't take focus (header rows, the sidebar, the title row). Not while the input's
                // own edit menu is open: that press is for the menu.
                .on_mouse_down_out(cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    if this.path_bar.editing
                        && !this.quick_look.open
                        && (!this.path_bar.address.open || !this.top_row.address_popup.get().contains(&event.position))
                        && !this.top_row.format_bar.contains(event.position)
                        && !this.path_bar.input.read(cx).menu_open()
                    {
                        this.stop_edit_path(window, cx);
                    }
                }))
                .pl(theme::s_12())
                .pr(theme::s_6())
                .child(self.address_glyph())
                .on_action(cx.listener(Self::dropdown_open_location))
                .map(|bar| Self::bind_scope_actions(bar, cx))
                .child(div().flex_1().min_w_0().overflow_hidden().child(self.path_bar.input.clone()))
                .children(self.render_submit_pill(cx))
                .into_any_element();
        }
        if !self.query.is_empty() && !self.path_bar.on_home() {
            return self.render_address_query(bar, cx);
        }
        // On Home (#479) the bar reads "Home": no folder, so no levels, no trailing › and no
        // tag; the leading › still lists the drives and places to jump to.
        let on_home = self.path_bar.on_home();
        let crumbs = if on_home {
            vec![home_crumb(self.path_bar.virtual_label)]
        } else {
            self.crumb_elements(compact, window, cx)
        };
        let current_dir = self
            .display_path()
            .filter(|_| !on_home)
            .map(Path::to_path_buf);
        let open_menu = self.path_bar.popup.as_ref().map(|p| p.menu);
        // Leading ›: Home, Documents, the drives and network shares (left out while the bar is
        // shrunk).
        let lead = ((on_home || current_dir.is_some()) && !compact)
            .then(|| Self::roots_chevron(open_menu == Some(Menu::Roots), cx));
        // Search results shown in place of the folder: a tag saying so takes the place of the
        // trailing › (#562), as File Explorer's address bar ends in "Search results in …".
        let search_tag = self
            .path_tag()
            .filter(|_| !on_home)
            .map(|(label, filter)| path_tag_element(label, filter, cx));
        // Trailing ›: subfolders of the current folder (left out while the bar is shrunk).
        let tail_open = open_menu == Some(Menu::Tail);
        let tail = current_dir
            .filter(|_| !compact && search_tag.is_none())
            .map(|dir| Self::tail_chevron(dir, tail_open, cx));
        bar.cursor_text()
            .when(theme::is_dark(), |d| d.hover(|s| s.border_color(theme::line())))
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.start_edit_path(window, cx);
            }))
            // Right click: copy address, copy path, edit address, clear history. Not on Home,
            // which has no address to copy (and the menu is drawn with the pane's list).
            .when(!on_home, |bar| {
                bar.on_mouse_down(
                    gpui::MouseButton::Right,
                    cx.listener(|this, e: &gpui::MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        this.open_path_menu(e.position, window, cx);
                    }),
                )
            })
            .children(lead)
            .child(div().flex().items_center().min_w_0().children(crumbs))
            .children(search_tag)
            .children(tail)
            // The blank end: a click edits the path. Tooltip only here, so it doesn't cover the
            // menus from segments and ›.
            .child(
                div()
                    .id("path-blank")
                    .debug_selector(|| "path-blank".to_owned())
                    .a11y_button(t!("path.edit_tip"))
                    // The bar's own press handling starts the edit; a screen reader's Enter
                    // comes here.
                    .a11y_on_click(edit_path(cx.entity().downgrade()))
                    .flex_1()
                    .min_w(
                        if Self::narrow_path_slot(self.path_bar.room(), compact) {
                            theme::s_8()
                        } else {
                            path_blank_min()
                        },
                    )
                    .h_full()
                    .tooltip(|_, cx| {
                        cx.new(|_| crate::workspace::Tooltip(t!("path.edit_tip").into_owned().into()))
                            .into()
                    }),
            )
            .children(self.address_favorite(cx))
            .into_any_element()
    }

    fn address_favorite(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.path_bar.on_home()
            || self.search.mode
            || self.pending.is_some()
            || self.failed.is_some()
        {
            return None;
        }
        let path = self.current_path()?.to_path_buf();
        let store = crate::settings::SettingsStore::try_global(cx)?;
        let pinned = store.read(cx).settings.is_pinned(&path, &self.places);
        let (icon, label) = if pinned {
            (Icon::StarFilled, t!("sidebar.remove_favorite"))
        } else {
            (Icon::Star, t!("sidebar.add_favorite"))
        };
        let star_bounds = Rc::clone(&self.path_bar.star_bounds);
        let button = IconButton::new("address-favorite", icon, label.clone().into_owned())
            .size(IconButtonSize::Compact)
            .key_stop()
            .when(pinned, |button| button.icon_color(theme::signal()))
            .into_div()
            .relative()
            .debug_selector(move || {
                if pinned {
                    "address-favorite-pinned"
                } else {
                    "address-favorite"
                }
                .to_owned()
            })
            .child(
                canvas(
                    move |bounds, _, _| {
                        star_bounds.set(bounds);
                    },
                    |_, (), _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .tooltip_below(label.into_owned())
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.toggle_bookmark_popover(path.clone(), window, cx);
                cx.stop_propagation();
            }));
        Some(omnibox_accessory_appear(button, "address-favorite-enter"))
    }

    fn toggle_bookmark_popover(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .path_bar
            .bookmark
            .as_ref()
            .is_some_and(|b| iris_core::path::same(&b.path, &path))
        {
            self.close_bookmark_popover(window, cx);
            return;
        }
        let Some(store) = crate::settings::SettingsStore::try_global(cx) else {
            return;
        };
        self.path_bar.popup = None;
        let places = Arc::clone(&self.places);
        let already_pinned = store.read(cx).settings.is_pinned(&path, &places);
        if !already_pinned {
            store.update(cx, |store, cx| {
                store.update(
                    |settings| {
                        settings.pin(&path, &places);
                    },
                    cx,
                );
            });
        }
        let (current_name, current_group) = {
            let settings = &store.read(cx).settings;
            let default_name = self.places.iter().find(|p| p.path == path).map_or_else(
                || {
                    path.file_name().map_or_else(
                        || path.display().to_string(),
                        |n| n.to_string_lossy().into_owned(),
                    )
                },
                |p| crate::place_names::place_label(&settings.place_names, p),
            );
            let name = settings
                .favorite_name(&path)
                .map_or(default_name, str::to_owned);
            let group = settings.favorite_group_of(&path).map(str::to_owned);
            (name, group)
        };
        let name_input = cx.new(|cx| {
            let mut input = TextInput::new(t!("bookmark.name").into_owned(), cx);
            input.set_text(current_name, cx);
            input.select_all_text(cx);
            input
        });
        let group_input =
            cx.new(|cx| TextInput::new(t!("bookmark.new_group_placeholder").into_owned(), cx));
        let subscriptions =
            [
                cx.subscribe_in(&name_input, window, |this, _, event: &InputEvent, w, cx| {
                    match event {
                        InputEvent::Confirm => this.save_bookmark_popover(w, cx),
                        InputEvent::Cancel => this.close_bookmark_popover(w, cx),
                        InputEvent::Changed => {}
                    }
                }),
                cx.subscribe_in(
                    &group_input,
                    window,
                    |this, _, event: &InputEvent, w, cx| match event {
                        InputEvent::Confirm => this.commit_new_bookmark_group(w, cx),
                        InputEvent::Cancel => this.cancel_new_bookmark_group(w, cx),
                        InputEvent::Changed => {}
                    },
                ),
            ];
        let focus = name_input.read(cx).focus_handle(cx);
        self.path_bar.bookmark_closing = None;
        self.path_bar.bookmark_serial += 1;
        self.path_bar.bookmark = Some(BookmarkPopover {
            path,
            just_added: !already_pinned,
            name_input,
            group: current_group,
            group_menu_open: false,
            creating_group: false,
            group_input,
            _subscriptions: subscriptions,
        });
        window.focus(&focus, cx);
        cx.notify();
    }

    fn bookmark_popover_pos(&self) -> gpui::Point<Pixels> {
        let pop_w = theme::scaled_px(304.);
        let bar = self.path_bar.bounds.get();
        let star = self.path_bar.star_bounds.get();
        let anchor_right = if star.right() > px(0.) {
            star.right()
        } else {
            bar.right()
        };
        point(
            (anchor_right - pop_w).max(theme::s_8()),
            bar.bottom() + theme::s_6(),
        )
    }

    fn start_bookmark_closing(&mut self, bookmark: &BookmarkPopover, cx: &mut Context<Self>) {
        let title = if bookmark.just_added {
            t!("bookmark.added")
        } else {
            t!("bookmark.edit")
        }
        .into_owned();
        let name = bookmark.name_input.read(cx).committed_text();
        let group_label = bookmark
            .group
            .clone()
            .unwrap_or_else(|| t!("bookmark.root_bar").into_owned());
        let snapshot = BookmarkClosing {
            pos: self.bookmark_popover_pos(),
            title,
            name,
            group_label,
        };
        crate::motion::Leaving::start(
            self,
            snapshot,
            |this| &mut this.path_bar.bookmark_closing,
            cx,
        );
    }

    fn close_bookmark_popover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(bookmark) = self.path_bar.bookmark.take() {
            self.start_bookmark_closing(&bookmark, cx);
            self.path_bar_done(window, cx);
            cx.notify();
        }
    }

    fn save_bookmark_popover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bookmark) = self.path_bar.bookmark.take() else {
            return;
        };
        self.start_bookmark_closing(&bookmark, cx);
        let name = bookmark.name_input.read(cx).committed_text();
        let mut group = bookmark.group;
        if bookmark.creating_group {
            let typed = bookmark.group_input.read(cx).committed_text();
            let typed = typed.trim();
            if !typed.is_empty() {
                group = Some(typed.to_owned());
            }
        }
        if let Some(store) = crate::settings::SettingsStore::try_global(cx) {
            let places = Arc::clone(&self.places);
            store.update(cx, |store, cx| {
                store.update(
                    |settings| {
                        settings.set_favorite_bookmark(
                            &bookmark.path,
                            &name,
                            group.as_deref(),
                            &places,
                        );
                    },
                    cx,
                );
            });
        }
        self.path_bar_done(window, cx);
        cx.notify();
    }

    fn remove_bookmark_popover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bookmark) = self.path_bar.bookmark.take() else {
            return;
        };
        self.start_bookmark_closing(&bookmark, cx);
        if let Some(store) = crate::settings::SettingsStore::try_global(cx) {
            let places = Arc::clone(&self.places);
            store.update(cx, |store, cx| {
                store.update(
                    |settings| {
                        settings.unpin(&bookmark.path, &places);
                    },
                    cx,
                );
            });
        }
        self.path_bar_done(window, cx);
        cx.notify();
    }

    fn commit_new_bookmark_group(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bookmark) = self.path_bar.bookmark.as_mut() else {
            return;
        };
        let typed = bookmark.group_input.read(cx).committed_text();
        let typed = typed.trim().to_owned();
        if !typed.is_empty()
            && let Some(store) = crate::settings::SettingsStore::try_global(cx)
        {
            let mut created = None;
            store.update(cx, |store, cx| {
                store.update(
                    |settings| {
                        created = settings.create_favorite_group(&typed);
                    },
                    cx,
                );
            });
            if created.is_some() {
                bookmark.group = created;
            }
        }
        bookmark.creating_group = false;
        bookmark.group_menu_open = false;
        bookmark.group_input.update(cx, |input, cx| {
            input.set_text(String::new(), cx);
        });
        let focus = bookmark.name_input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    fn cancel_new_bookmark_group(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bookmark) = self.path_bar.bookmark.as_mut() else {
            return;
        };
        bookmark.creating_group = false;
        bookmark.group_input.update(cx, |input, cx| {
            input.set_text(String::new(), cx);
        });
        let focus = bookmark.name_input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    fn render_submit_pill(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let opening = self.address_submit_is_navigation(cx)?;
        let label = if opening {
            t!("address.submit_go")
        } else {
            t!("address.submit_search")
        }
        .into_owned();
        let pill = omnibox_submit_pill("address-submit", label)
            .debug_selector(|| "address-submit".to_owned())
            .child(div().absolute().inset_0().debug_selector(move || {
                if opening {
                    "address-submit-go"
                } else {
                    "address-submit-search"
                }
                .to_owned()
            }))
            .ml(theme::s_4())
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.on_address_event(&crate::text_input::InputEvent::Confirm, window, cx);
                cx.stop_propagation();
            }));
        // Only entering the input state plays a transition. Intent changes keep the same
        // button and animation ID, even when the selection or localized label changes.
        Some(omnibox_accessory_appear(pill, "address-submit-enter"))
    }

    /// Path segments, each preceded by ›.
    fn crumb_elements(
        &self,
        compact: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let (shown, total, hidden) = self.shown_crumbs(compact, window);
        let last = total.saturating_sub(1);
        let popup_parent = self
            .path_bar
            .popup
            .as_ref()
            .filter(|p| p.menu == Menu::Levels)
            .and_then(|p| p.current.clone());
        shown
            .into_iter()
            .enumerate()
            .map(|(pos, (i, crumb))| {
                let is_last = i == last;
                // The › before a segment lists the folders of the level to its left, with this one
                // highlighted.
                let here = crumb
                    .as_ref()
                    .map(|(_, p)| p.clone())
                    .or_else(|| hidden.first().map(|(_, p)| p.clone()));
                // Not before the first piece shown (the root, "…", or the current folder alone).
                let chevron = (pos > 0).then(|| {
                    let open = here.is_some() && popup_parent == here;
                    chevron_button(
                        ("crumb-sep", i),
                        open,
                        here.as_deref().and_then(Path::parent),
                    )
                    .a11y_on_expand(crumb_folders(cx.entity().downgrade(), None, here.clone()))
                    .on_click(cx.listener({
                        let here = here.clone();
                        move |this, e: &ClickEvent, window, cx| {
                            cx.stop_propagation();
                            if let Some(here) = here.clone()
                                && !this.reopens_dismissed(Menu::Levels, Some(&here), e)
                                && let Some(parent) = here.parent().map(Path::to_path_buf)
                            {
                                this.show_folders(
                                    parent,
                                    Some(here),
                                    e.position().x,
                                    e.is_keyboard(),
                                    window,
                                    cx,
                                );
                            }
                        }
                    }))
                });
                // Every level can shrink, so a name too long for the bar truncates instead of
                // running over what's next to it; the current folder gives way last. The "…"
                // never shrinks: squeezed, it would leave a stray ›. Nor does the drive (the
                // first level), which stays only while it fits whole (`collapse_crumbs`): the
                // levels are decided from the bar's width on the frame before, so while the bar
                // narrows (a resize, the preview pane sliding in) they come out a few pixels
                // over, and the drive's short name, squeezed by them, blinked out (#538).
                let shrink = match crumb {
                    None => 0.,
                    Some(_) if is_last => 1.,
                    Some(_) if i == 0 => 0.,
                    Some(_) => CRUMBS_GIVE_WAY,
                };
                let piece = match crumb {
                    // Collapsed levels: list them for direct jumps.
                    None => more_piece(i, hidden.clone(), cx),
                    Some((label, target)) => crumb_piece(i, label, target, is_last, cx),
                };
                div()
                    .debug_selector(move || format!("crumb-{i}"))
                    .flex()
                    .items_center()
                    .min_w_0()
                    .flex_shrink(shrink)
                    .children(chevron)
                    .child(piece)
                    .into_any_element()
            })
            .collect()
    }

    /// Overlays below the path bar: the › folder menu or autocomplete while typing.
    pub(super) fn render_path_overlays(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.path_bar.editing && self.path_bar.address.open
            || (self.path_bar.bookmark.is_none()
                && self.path_bar.bookmark_closing.is_none()
                && self.path_bar.popup.is_none())
        {
            return self.render_address_overlay(self.path_bar.bounds.get(), window, cx);
        }
        self.path_bar.address.motion.clear();
        if self.path_bar.bookmark.is_some() {
            return self.render_bookmark_popover(window, cx);
        }
        if self.path_bar.bookmark_closing.is_some() {
            return self.render_bookmark_popover_closing();
        }
        if let Some(popup) = &self.path_bar.popup {
            if popup.drag {
                if !cx.has_active_drag() {
                    // Dropped or cancelled.
                    self.close_path_popup(window, cx);
                    return None;
                }
                return self.render_drag_levels(cx);
            }
            return self.render_path_popup(window, cx);
        }
        None
    }

    #[expect(
        clippy::too_many_lines,
        reason = "bookmark popover validates, reads group state, and assembles all rows"
    )]
    fn render_bookmark_popover(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let store = crate::settings::SettingsStore::try_global(cx)?;
        let valid = self.path_bar.bookmark.as_ref().is_some_and(|b| {
            !self.path_bar.on_home()
                && self
                    .current_path()
                    .is_some_and(|here| iris_core::path::same(here, &b.path))
                && store.read(cx).settings.is_pinned(&b.path, &self.places)
        });
        if !valid {
            self.path_bar.bookmark = None;
            self.path_bar_done(window, cx);
            return None;
        }
        let groups: Vec<String> = store
            .read(cx)
            .settings
            .favorite_groups
            .iter()
            .map(|g| g.name.clone())
            .collect();
        let bookmark = self.path_bar.bookmark.as_ref()?;
        let title = if bookmark.just_added {
            t!("bookmark.added")
        } else {
            t!("bookmark.edit")
        }
        .into_owned();
        let group_label = bookmark
            .group
            .clone()
            .unwrap_or_else(|| t!("bookmark.root_bar").into_owned());
        let name_input = bookmark.name_input.clone();
        let group_menu_open = bookmark.group_menu_open;
        let creating_group = bookmark.creating_group;
        let group_input = bookmark.group_input.clone();
        let selected_group = bookmark.group.clone();
        let current_color = selected_group
            .as_deref()
            .and_then(|grp| store.read(cx).settings.favorite_group_color(grp));
        let pop_w = theme::scaled_px(304.);
        let pos = self.bookmark_popover_pos();
        let panel = div()
            .id("bookmark-popover")
            .debug_selector(|| "bookmark-popover".to_owned())
            .ui_font()
            .w(pop_w)
            .p(theme::s_16())
            .map(|d| theme::flyout_surface(d, true))
            .occlude()
            .flex()
            .flex_col()
            .gap(theme::s_12())
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|this, e: &MouseDownEvent, window, cx| {
                if !this.path_bar.star_bounds.get().contains(&e.position) {
                    this.close_bookmark_popover(window, cx);
                }
            }))
            .child(Self::bookmark_popover_header(title, cx))
            .child(Self::bookmark_name_row(name_input))
            .when_some(selected_group.clone(), |d, g| {
                d.child(Self::bookmark_group_color_row(g, current_color))
            })
            .child(Self::bookmark_group_row(group_label, group_menu_open, cx))
            .when(group_menu_open, |d| {
                d.child(crate::motion::appear(
                    div().child(Self::bookmark_group_picker(
                        &groups,
                        selected_group.as_deref(),
                        cx,
                    )),
                    "bookmark-group-list-appear",
                    0.,
                    -crate::motion::NUDGE,
                ))
            })
            .when(creating_group, |d| {
                d.child(crate::motion::appear(
                    div().child(Self::bookmark_group_creator(group_input, cx)),
                    "bookmark-group-creator-appear",
                    0.,
                    -crate::motion::NUDGE,
                ))
            })
            .child(Self::bookmark_popover_footer(cx));
        let panel = crate::motion::appear(
            panel,
            ("bookmark-popover-appear", self.path_bar.bookmark_serial),
            0.,
            -crate::motion::NUDGE,
        );
        Some(
            deferred(
                anchored()
                    .position(pos)
                    .snap_to_window_with_margin(theme::s_8())
                    .child(panel),
            )
            .with_priority(2)
            .into_any_element(),
        )
    }

    /// Compact Iris-only folder color picker row for a user-created bookmark group.
    fn bookmark_group_color_row(group_name: String, current: Option<u32>) -> AnyElement {
        let mut swatches = div().flex().flex_wrap().items_center().gap(theme::s_4());
        let reset_group = group_name.clone();
        let is_default = current.is_none();
        swatches = swatches.child(
            div()
                .id("bm-color-default")
                .size(theme::scaled_px(18.))
                .rounded(theme::R_FULL)
                .border_1()
                .border_color(if is_default {
                    theme::signal()
                } else {
                    theme::line_strong()
                })
                .bg(theme::surface())
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .child(crate::assets::tinted(
                    Icon::Folder,
                    theme::scaled_px(10.),
                    theme::text_muted(),
                ))
                .on_click(move |_: &ClickEvent, _, cx| {
                    let g = reset_group.clone();
                    crate::settings::SettingsStore::global(cx).update(cx, |store, cx| {
                        store.update(|st| st.set_favorite_group_color(&g, None), cx);
                    });
                }),
        );
        for (ix, &rgb) in theme::FOLDER_COLOR_PRESETS.iter().enumerate() {
            let g = group_name.clone();
            let active = current == Some(rgb);
            swatches = swatches.child(
                div()
                    .id(("bm-color", ix))
                    .size(theme::scaled_px(18.))
                    .rounded(theme::R_FULL)
                    .bg(theme::folder_swatch(rgb))
                    .border_2()
                    .border_color(if active {
                        theme::text()
                    } else {
                        theme::clear()
                    })
                    .cursor_pointer()
                    .on_click(move |_: &ClickEvent, _, cx| {
                        let g = g.clone();
                        crate::settings::SettingsStore::global(cx).update(cx, |store, cx| {
                            store.update(|st| st.set_favorite_group_color(&g, Some(rgb)), cx);
                        });
                    }),
            );
        }
        div()
            .flex()
            .items_center()
            .gap(theme::s_8())
            .child(
                div()
                    .w(theme::scaled_px(52.))
                    .flex_none()
                    .text_size(theme::fs_12())
                    .text_color(theme::text_muted())
                    .child(t!("bookmark.color").into_owned()),
            )
            .child(swatches)
            .into_any_element()
    }

    fn render_bookmark_popover_closing(&self) -> Option<AnyElement> {
        let ghost = self.path_bar.bookmark_closing.as_ref()?;
        let data = &ghost.value;
        let pop_w = theme::scaled_px(304.);
        let field = |label: String, value: String| {
            div()
                .flex()
                .items_center()
                .gap(theme::s_8())
                .child(
                    div()
                        .w(theme::scaled_px(52.))
                        .flex_none()
                        .text_size(theme::fs_12())
                        .text_color(theme::text_muted())
                        .child(label),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h(theme::h_ctl_sm())
                        .px(theme::s_8())
                        .rounded(theme::r_4())
                        .bg(theme::surface())
                        .border_1()
                        .border_color(theme::line_strong())
                        .flex()
                        .items_center()
                        .text_size(theme::fs_13())
                        .text_color(theme::text())
                        .child(div().truncate().child(value)),
                )
        };
        let panel = div()
            .ui_font()
            .w(pop_w)
            .p(theme::s_16())
            .map(|d| theme::flyout_surface(d, true))
            .flex()
            .flex_col()
            .gap(theme::s_12())
            .child(
                div()
                    .text_size(theme::fs_14())
                    .font_weight(theme::FW_STRONG)
                    .text_color(theme::text())
                    .child(data.title.clone()),
            )
            .child(field(t!("bookmark.name").into_owned(), data.name.clone()))
            .child(field(
                t!("bookmark.group").into_owned(),
                data.group_label.clone(),
            ));
        let panel = crate::motion::leave(
            panel,
            ghost.id("bookmark-popover-leave"),
            0.,
            -crate::motion::NUDGE,
        );
        Some(
            deferred(
                anchored()
                    .position(data.pos)
                    .snap_to_window_with_margin(theme::s_8())
                    .child(panel),
            )
            .with_priority(2)
            .into_any_element(),
        )
    }

    fn bookmark_popover_header(title: String, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(theme::s_8())
            .child(
                div()
                    .text_size(theme::fs_14())
                    .font_weight(theme::FW_STRONG)
                    .text_color(theme::text())
                    .child(title),
            )
            .child(
                IconButton::new(
                    "bookmark-close",
                    Icon::Close,
                    t!("toast.close").into_owned(),
                )
                .size(IconButtonSize::Compact)
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.close_bookmark_popover(window, cx);
                })),
            )
            .into_any_element()
    }

    fn bookmark_name_row(name_input: Entity<TextInput>) -> AnyElement {
        div()
            .flex()
            .items_center()
            .gap(theme::s_8())
            .child(
                div()
                    .w(theme::scaled_px(52.))
                    .flex_none()
                    .text_size(theme::fs_12())
                    .text_color(theme::text_muted())
                    .child(t!("bookmark.name").into_owned()),
            )
            .child(
                div()
                    .debug_selector(|| "bookmark-name-input".to_owned())
                    .flex_1()
                    .min_w_0()
                    .h(theme::h_ctl_sm())
                    .px(theme::s_8())
                    .rounded(theme::r_4())
                    .bg(theme::surface())
                    .border_1()
                    .border_color(theme::line_strong())
                    .flex()
                    .items_center()
                    .child(div().w_full().min_w_0().child(name_input)),
            )
            .into_any_element()
    }

    fn bookmark_group_row(group_label: String, open: bool, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .items_center()
            .gap(theme::s_8())
            .child(
                div()
                    .w(theme::scaled_px(52.))
                    .flex_none()
                    .text_size(theme::fs_12())
                    .text_color(theme::text_muted())
                    .child(t!("bookmark.group").into_owned()),
            )
            .child(
                div()
                    .id("bookmark-group-select")
                    .debug_selector(|| "bookmark-group-select".to_owned())
                    .flex_1()
                    .min_w_0()
                    .h(theme::h_ctl_sm())
                    .px(theme::s_8())
                    .rounded(theme::r_4())
                    .bg(theme::surface())
                    .border_1()
                    .border_color(if open {
                        theme::signal_line()
                    } else {
                        theme::line_strong()
                    })
                    .cursor_pointer()
                    .hover(|d| d.bg(theme::wash()))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(theme::s_6())
                    .text_size(theme::fs_13())
                    .text_color(theme::text())
                    .child(div().flex_1().min_w_0().truncate().child(group_label))
                    .child(
                        svg()
                            .path(Icon::ChevronRight.path())
                            .size(theme::icon_sm())
                            .flex_none()
                            .text_color(theme::text_subtle())
                            .with_transformation(gpui::Transformation::rotate(gpui::radians(
                                std::f32::consts::FRAC_PI_2,
                            ))),
                    )
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        if let Some(bookmark) = this.path_bar.bookmark.as_mut() {
                            bookmark.group_menu_open = !bookmark.group_menu_open;
                            cx.notify();
                        }
                    })),
            )
            .into_any_element()
    }

    fn bookmark_group_option(
        id: impl Into<gpui::ElementId>,
        selector: String,
        icon: Icon,
        label: String,
        selected: bool,
        pick: Option<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id(id)
            .debug_selector(move || selector)
            .h(theme::h_row_side())
            .mx(theme::s_4())
            .px(theme::s_8())
            .rounded(theme::r_4())
            .cursor_pointer()
            .flex()
            .items_center()
            .gap(theme::s_8())
            .text_size(theme::fs_12())
            .text_color(theme::text())
            .when(selected, |d| d.bg(theme::selection()))
            .when(!selected, |d| d.hover(|s| s.bg(theme::wash())))
            .child(crate::assets::tinted(
                icon,
                theme::icon_sm(),
                theme::text_muted(),
            ))
            .child(div().flex_1().min_w_0().truncate().child(label))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                if let Some(bookmark) = this.path_bar.bookmark.as_mut() {
                    bookmark.group.clone_from(&pick);
                    bookmark.group_menu_open = false;
                    cx.notify();
                }
            }))
            .into_any_element()
    }

    fn bookmark_group_picker(
        groups: &[String],
        selected: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut rows: Vec<AnyElement> = vec![Self::bookmark_group_option(
            "bookmark-group-root",
            "bookmark-group-root".to_owned(),
            Icon::Star,
            t!("bookmark.root_bar").into_owned(),
            selected.is_none(),
            None,
            cx,
        )];
        for (ix, name) in groups.iter().enumerate() {
            rows.push(Self::bookmark_group_option(
                ("bookmark-group-option", ix),
                format!("bookmark-group-option-{ix}"),
                Icon::Folder,
                name.clone(),
                selected == Some(name.as_str()),
                Some(name.clone()),
                cx,
            ));
        }
        rows.push(
            div()
                .my(theme::s_4())
                .mx(theme::s_8())
                .h(px(1.))
                .bg(theme::line())
                .into_any_element(),
        );
        rows.push(
            div()
                .id("bookmark-new-group-trigger")
                .debug_selector(|| "bookmark-new-group-trigger".to_owned())
                .h(theme::h_row_side())
                .mx(theme::s_4())
                .px(theme::s_8())
                .rounded(theme::r_4())
                .cursor_pointer()
                .hover(|s| s.bg(theme::wash()))
                .flex()
                .items_center()
                .gap(theme::s_8())
                .text_size(theme::fs_12())
                .text_color(theme::signal())
                .child(crate::assets::tinted(
                    Icon::FolderPlus,
                    theme::icon_sm(),
                    theme::signal(),
                ))
                .child(t!("bookmark.new_group").into_owned())
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    if let Some(bookmark) = this.path_bar.bookmark.as_mut() {
                        bookmark.creating_group = true;
                        bookmark.group_menu_open = false;
                        let focus = bookmark.group_input.read(cx).focus_handle(cx);
                        window.focus(&focus, cx);
                        cx.notify();
                    }
                }))
                .into_any_element(),
        );
        div()
            .id("bookmark-group-list")
            .debug_selector(|| "bookmark-group-list".to_owned())
            .ml(theme::scaled_px(60.))
            .py(theme::s_4())
            .max_h(theme::scaled_px(160.))
            .overflow_y_scroll()
            .rounded(theme::r_8())
            .bg(theme::surface())
            .border_1()
            .border_color(theme::line())
            .flex()
            .flex_col()
            .children(rows)
            .into_any_element()
    }

    fn bookmark_group_creator(
        group_input: Entity<TextInput>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .ml(theme::scaled_px(60.))
            .flex()
            .items_center()
            .gap(theme::s_6())
            .child(
                div()
                    .debug_selector(|| "bookmark-new-group-input".to_owned())
                    .flex_1()
                    .min_w_0()
                    .h(theme::h_ctl_sm())
                    .px(theme::s_8())
                    .rounded(theme::r_4())
                    .bg(theme::surface())
                    .border_1()
                    .border_color(theme::signal_line())
                    .flex()
                    .items_center()
                    .child(div().w_full().min_w_0().child(group_input)),
            )
            .child(
                Button::new(
                    "bookmark-new-group-confirm",
                    t!("bookmark.done").into_owned(),
                )
                .variant(ButtonVariant::Standard)
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.commit_new_bookmark_group(window, cx);
                })),
            )
            .into_any_element()
    }

    fn bookmark_popover_footer(cx: &mut Context<Self>) -> AnyElement {
        div()
            .pt(theme::s_4())
            .flex()
            .items_center()
            .justify_end()
            .gap(theme::s_8())
            .child(
                Button::new("bookmark-remove", t!("bookmark.remove").into_owned())
                    .variant(ButtonVariant::Standard)
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.remove_bookmark_popover(window, cx);
                    })),
            )
            .child(
                Button::new("bookmark-done", t!("bookmark.done").into_owned())
                    .variant(ButtonVariant::Primary)
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.save_bookmark_popover(window, cx);
                    })),
            )
            .into_any_element()
    }

    /// The › folder menu is drawn in a window of its own (`popup.rs`); what stays here is its
    /// keys and focus, and closing it on a press anywhere in the window.
    fn render_path_popup(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let popup = self.path_bar.popup.as_mut()?;
        // Request icons with the owning list so both sets of keys belong to the same frame.
        // Drawing the popup in its own window must not replace the list's media requests.
        let scale = window.scale_factor();
        let icon_px = f32::from(theme::icon());
        popup.icons = match &popup.items {
            Some(items) if !items.is_empty() => {
                let mut key_indices = Vec::new();
                let mut keys = Vec::new();
                for (ix, item) in items.iter().enumerate() {
                    let key = if matches!(item.go, Go::Home) {
                        Some((crate::media::MediaKey::windows_home(icon_px, scale), None))
                    } else {
                        item.path()
                            .filter(|_| item.icon != Some(Icon::Lock))
                            .map(|path| {
                                crate::media::MediaKey::windows_place(
                                    path,
                                    item.icon.unwrap_or(Icon::Folder),
                                    icon_px,
                                    scale,
                                )
                            })
                    };
                    if let Some(k) = key {
                        key_indices.push(ix);
                        keys.push(k);
                    }
                }
                let mut images = vec![None; items.len()];
                if !keys.is_empty() {
                    let view_id = cx.entity_id();
                    let fetched = self
                        .media
                        .update(cx, |media, cx| media.window_icons(view_id, &keys, cx));
                    for (ix, image) in key_indices.into_iter().zip(fetched) {
                        images[ix] = image;
                    }
                }
                images
            }
            _ => Vec::new(),
        };
        let control = crate::popup::rect_to_screen(window, popup.control);
        popup.popup.ensure(
            || crate::popup::Anchor::Below {
                control,
                align_right: false,
            },
            |this: &mut Self| this.path_bar.popup.as_mut().map(|p| &mut p.popup),
            Self::path_popup_panel,
            Self::close_path_popup,
            window,
            cx,
        );
        Some(
            div()
                .absolute()
                .size_0()
                .id("path-popup-keys")
                .role(gpui::Role::Menu)
                .when(crate::a11y::active(), |d| {
                    // The non-activating popup never owns keyboard focus. Expose its
                    // options in the owner, where the arrow keys are handled.
                    d.aria_label(t!("a11y.context_menu").into_owned()).children(
                        popup.items.iter().flatten().enumerate().map(|(ix, item)| {
                            div().id(("path-popup-item", ix)).a11y_menu_item(
                                item.name.clone(),
                                true,
                                false,
                                popup.highlighted == Some(ix),
                            )
                        }),
                    )
                })
                .key_context("PathPopup")
                .track_focus(&popup.focus)
                .on_action(cx.listener(Self::path_up))
                .on_action(cx.listener(Self::path_down))
                .on_action(cx.listener(Self::path_accept))
                .on_action(cx.listener(Self::path_close))
                .on_mouse_down_out(cx.listener(|this, e: &MouseDownEvent, window, cx| {
                    this.path_bar.popup_dismissed =
                        this.path_bar.popup.as_ref().map(|p| Dismissed {
                            menu: p.menu,
                            current: p.current.clone(),
                            at: e.position,
                        });
                    this.close_path_popup(window, cx);
                }))
                .into_any_element(),
        )
    }

    /// The "…" menu opened by a drag, drawn in the pane and not in a popup window: during a drag
    /// the main window holds the mouse capture, so a popup window would never hear the pointer
    /// over its rows or the drop. Each level is a drop target like a breadcrumb.
    fn render_drag_levels(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let popup = self.path_bar.popup.as_ref()?;
        let bar = self.path_bar.bounds.get();
        let target = cx.entity();
        let rows = popup
            .items
            .as_deref()?
            .iter()
            .enumerate()
            .filter_map(|(ix, item)| {
                let dest = item.path()?.to_path_buf();
                let row = MenuRow::new(("path-drop-row", ix), item.name.clone())
                    .icon_element(kind_icon(FileKind::Folder, theme::icon()))
                    .selector(format!("path-drop-row-{ix}"))
                    .into_div();
                Some(super::columns::accept_drops(
                    row,
                    dest,
                    super::drop_policy::Role::Levels,
                    true,
                    &target,
                ))
            });
        Some(
            deferred(
                anchored()
                    .position(point(popup.control.left(), bar.bottom() + theme::s_4()))
                    .snap_to_window_with_margin(theme::s_8())
                    .child(menu_panel("path-drop-panel").w(popup_w()).children(rows)),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }

    /// The › folder menu's panel, drawn in its own window.
    fn path_popup_panel(
        &mut self,
        _: Pixels,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let popup = self.path_bar.popup.as_ref()?;
        let owner = popup.popup.owner();
        let body: AnyElement = match &popup.items {
            None => note(t!("info.loading").into_owned()),
            Some(items) if items.is_empty() => note(t!("path.no_folders").into_owned()),
            Some(items) => div()
                .relative()
                .child(
                    div()
                        .id("path-popup-list")
                        .debug_selector(|| "path-popup-list".to_owned())
                        .flex()
                        .flex_col()
                        .max_h(popup_max_h())
                        .overflow_y_scroll()
                        .track_scroll(&popup.scroll)
                        .children(items.iter().enumerate().flat_map(|(ix, item)| {
                    let current =
                        popup.current.is_some() && item.path() == popup.current.as_deref();
                    let icon = popup.icons
                        .get(ix)
                        .and_then(Clone::clone)
                        .map_or_else(
                            || {
                                item.icon.map_or_else(
                                    || kind_icon(FileKind::Folder, theme::icon()),
                                    |icon| {
                                        crate::assets::tinted(
                                            icon,
                                            theme::icon(),
                                            theme::text_muted(),
                                        )
                                    },
                                )
                            },
                            |image| crate::media::icon_element(image, theme::icon()),
                        );
                    let line = (item.group && ix > 0).then(|| {
                        div()
                            .h(px(1.))
                            .my(theme::s_4())
                            .mx(theme::s_8())
                            .bg(theme::line())
                            .into_any_element()
                    });
                    let row = MenuRow::new(("path-popup-row", ix), item.name.clone())
                        .icon_element(icon)
                        .when_some(item.detail.clone(), MenuRow::detail)
                        .highlighted(popup.keyboard && popup.highlighted == Some(ix))
                        .bold(current)
                        .on_click(crate::popup::listener_in(
                            owner,
                            cx,
                            move |this, _: &ClickEvent, window, cx| {
                                this.popup_go(ix, window, cx);
                            },
                        ))
                        .into_any_element();
                    line.into_iter().chain([row])
                })),
                )
                // The same scrollbar as the sidebar's places (#427, #558), only while the list is
                // longer than the menu.
                .child(crate::scrollbar::scrollbar(
                    popup.scroll.clone(),
                    Rc::clone(&popup.scrollbar),
                ))
                .into_any_element(),
        };
        let roots = popup.menu == Menu::Roots;
        let panel = menu_panel("path-popup")
            .aria_label(if roots {
                t!("a11y.roots")
            } else {
                t!("a11y.subfolders")
            })
            .w(if roots { roots_popup_w() } else { popup_w() })
            .child(body);
        Some(panel.into_any_element())
    }
}

/// The collapsed "…": click to list the hidden levels and jump to one.
fn more_piece(i: usize, hidden: Vec<(String, PathBuf)>, cx: &mut Context<Explorer>) -> AnyElement {
    // A drag held here lists the levels as drop targets, as the drop policy says (`spring.rs`).
    let place = DropPlace::new(DropTarget::MoreLevels, Explorer::drop_tab(cx))
        .key("crumb-more")
        .levels(hidden.clone())
        .look(Look::Not);
    let spring_bar = place.spring_bar(cx);
    div()
        .id(("crumb-more", i))
        .debug_selector(|| "crumb-more".to_owned())
        .a11y_button(t!("a11y.more_folders"))
        .relative()
        .flex_none()
        .size(theme::h_ctl_xs())
        .flex()
        .items_center()
        .justify_center()
        .rounded(theme::R_FULL)
        .cursor_pointer()
        .text_color(path_separator_ink())
        .interaction_ink(crate::components::button_ink(
            theme::wash_strong(),
            theme::icon_button_pressed(),
            Some((path_separator_ink(), theme::text())),
        ))
        .child("…")
        .drop_target(place)
        .children(spring_bar)
        .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
            cx.stop_propagation();
            if this.reopens_dismissed(Menu::Levels, None, e) {
                return;
            }
            let items = hidden
                .iter()
                .map(|(name, path)| PopupItem::folder(name.clone(), path.clone()))
                .collect();
            this.open_path_popup(
                Some(items),
                None,
                Menu::Levels,
                e.position().x,
                e.is_keyboard(),
                window,
                cx,
            );
        }))
        .into_any_element()
}

/// Widest the text of the tag after the breadcrumbs gets (cut off with "…").
fn tag_text_max() -> Pixels {
    crate::theme::scaled_px(180.)
}

/// The tag after the breadcrumbs ([`Explorer::path_tag`]): the scope chip's look, so it reads as
/// the search box's. A filter's (`filter`) brings the pane back to the box when clicked, and its
/// × clears the filter.
fn path_tag_element(label: String, filter: bool, cx: &mut Context<Explorer>) -> AnyElement {
    let tag = div()
        .id(if filter {
            "path-filter-tag"
        } else {
            "path-search-tag"
        })
        .debug_selector(move || {
            if filter {
                "path-filter-tag".to_owned()
            } else {
                "path-search-tag".to_owned()
            }
        })
        .flex()
        .flex_shrink(1.)
        .min_w_0()
        .items_center()
        .gap(theme::s_4())
        .ml(theme::s_4())
        .h(theme::s_20())
        .px(theme::s_6())
        .rounded(theme::R_FULL)
        .bg(theme::signal_wash())
        .text_size(theme::fs_12())
        .text_color(theme::text())
        .child(
            svg()
                .path(Icon::Search.path())
                .size(theme::icon_sm())
                .flex_none()
                .text_color(theme::signal()),
        )
        .child(
            div()
                .min_w_0()
                .max_w(tag_text_max())
                .truncate()
                .child(label),
        );
    if !filter {
        return tag.into_any_element();
    }
    tag.cursor_pointer()
        .a11y_button(t!("filter.chip_tip"))
        // The press is the tag's: the bar around it would start editing the path.
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(|_, _: &ClickEvent, window, cx| {
            cx.stop_propagation();
            cx.emit(ExplorerEvent::Activated);
            // After the workspace has handled the activation, which focuses the pane's list.
            cx.defer_in(window, Explorer::focus_filter_input);
        }))
        .child(
            div()
                .id("path-filter-tag-clear")
                .debug_selector(|| "path-filter-tag-clear".to_owned())
                .a11y_button(t!("a11y.clear_filter"))
                .size(theme::s_16())
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .rounded(theme::R_FULL)
                .interaction_ink(crate::components::button_ink(
                    theme::wash_strong(), theme::icon_button_pressed(), None,
                ))
                .child(
                    svg()
                        .path(Icon::Close.path())
                        .size(theme::icon_sm())
                        .text_color(theme::text_muted()),
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.reset_filter(cx);
                    cx.notify();
                })),
        )
        .into_any_element()
}

/// Home's one breadcrumb (#479), drawn as the current folder's is. It is no link: a click on it
/// edits the path, as on the bar's blank end.
fn home_crumb(label: &'static str) -> AnyElement {
    div()
        .debug_selector(|| "crumb-home".to_owned())
        .flex()
        .items_center()
        .min_w_0()
        .child(
            div()
                .px(theme::s_6())
                .py(theme::s_2())
                .whitespace_nowrap()
                .min_w_0()
                .truncate()
                .text_size(theme::fs_15())
                .font_weight(theme::FW_STRONG)
                .text_color(theme::text())
                .child(t!(label).into_owned()),
        )
        .into_any_element()
}

/// Shared by folder panes and virtual directory sources.
pub(crate) fn address_field(id: &'static str, editing: bool) -> gpui::Stateful<gpui::Div> {
    let (fill, line) = path_field(editing);
    div()
        .id(id)
        .a11y(gpui::Role::Toolbar, t!("a11y.address"))
        .window_control_area(gpui::WindowControlArea::Client)
        .relative()
        .flex_1()
        .min_w_0()
        .h(theme::h_ctl())
        .flex()
        .items_center()
        .px(theme::s_6())
        .rounded(theme::R_FULL)
        .border_1()
        .bg(fill)
        .border_color(line)
        .when(!editing && !theme::is_dark(), |d| {
            d.hover(|s| s.bg(theme::light_address_fill(true)))
        })
}

pub(crate) fn breadcrumb_chip(
    id: impl Into<gpui::ElementId>,
    label: &str,
    is_last: bool,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .a11y_lazy(gpui::Role::Link, || label.to_owned())
        .relative()
        .px(theme::s_6())
        .py(theme::s_2())
        .rounded(theme::R_FULL)
        .cursor_pointer()
        .whitespace_nowrap()
        // When space runs out earlier segments truncate first; the current folder truncates last.
        .min_w_0()
        .truncate()
        .when(is_last, |d| {
            d.text_size(theme::fs_15())
                .font_weight(theme::FW_STRONG)
                .text_color(theme::text())
        })
        .when(!is_last, |d| {
            let ink = theme::text_muted();
            d.text_color(if theme::is_dark() { ink } else { theme::blend(ink, theme::text(), 0.5) })
        })
        .hover(|s| s.bg(theme::wash_strong()).text_color(theme::text()))
}

fn crumb_piece(
    i: usize,
    label: String,
    target: PathBuf,
    is_last: bool,
    cx: &mut Context<Explorer>,
) -> AnyElement {
    // Takes drops into its folder, and a drag resting on it opens it (all but the last, which is
    // open), as the drop policy says.
    let place = DropPlace::folder(
        target.as_path(),
        Role::Crumb { current: is_last },
        Explorer::drop_tab(cx),
    )
    .key(format!("crumb:{}", target.display()));
    let spring_bar = place.spring_bar(cx);
    breadcrumb_chip(("crumb", i), &label, is_last)
        .drop_target(place)
        .child(label)
        .children(spring_bar)
        // The folder's own menu, not the bar's (copy address, edit, ...) (#257).
        .on_mouse_down(
            gpui::MouseButton::Right,
            cx.listener({
                let target = target.clone();
                move |_, e: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    cx.emit(super::ExplorerEvent::FolderMenu {
                        path: target.clone(),
                        position: e.position,
                    });
                }
            }),
        )
        .on_click(cx.listener({
            let target = target.clone();
            move |this, e: &ClickEvent, _, cx| {
                cx.stop_propagation();
                // Ctrl: a new tab (in front with Shift too), as a link in a browser (#291).
                if e.modifiers().control {
                    cx.emit(super::ExplorerEvent::OpenInNewTab {
                        path: target.clone(),
                        activate: e.modifiers().shift,
                    });
                } else {
                    this.navigate(target.clone(), NavKind::New, cx);
                }
            }
        }))
        .on_mouse_down(
            gpui::MouseButton::Middle,
            cx.listener(move |_, e: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                cx.emit(super::ExplorerEvent::OpenInNewTab {
                    path: target.clone(),
                    activate: e.modifiers.control,
                });
            }),
        )
        .into_any_element()
}

/// What a screen reader's Enter does on the bar's blank end: edit the path, like Ctrl+L.
fn edit_path(view: gpui::WeakEntity<super::Explorer>) -> impl Fn(&mut Window, &mut App) + 'static {
    move |window, cx| {
        let _ = view.update(cx, |this, cx| {
            this.focus_path_bar(&crate::explorer::FocusPathBar, window, cx);
        });
    }
}

/// What a screen reader's expand and collapse do on a ›: list the folders in `dir` (the trailing
/// ›), or next to `here` (the › before it), or close the list.
fn crumb_folders(
    view: gpui::WeakEntity<super::Explorer>,
    dir: Option<PathBuf>,
    here: Option<PathBuf>,
) -> impl Fn(bool, &mut Window, &mut App) + 'static {
    move |want, window, cx| {
        let _ = view.update(cx, |this, cx| {
            if !want {
                this.close_path_popup(window, cx);
            } else if let Some(dir) = dir.clone() {
                this.show_folders(dir, None, px(0.), true, window, cx);
            } else if let Some(here) = here.clone()
                && let Some(parent) = here.parent().map(Path::to_path_buf)
            {
                this.show_folders(parent, Some(here), px(0.), true, window, cx);
            }
        });
    }
}

/// What a screen reader's expand and collapse do on the leading ›: list the drives and places,
/// or close the list.
fn crumb_roots(
    view: gpui::WeakEntity<super::Explorer>,
) -> impl Fn(bool, &mut Window, &mut App) + 'static {
    move |want, window, cx| {
        let _ = view.update(cx, |this, cx| {
            if want {
                this.show_roots(px(0.), true, window, cx);
            } else {
                this.close_path_popup(window, cx);
            }
        });
    }
}

/// The › between segments: clickable (lists folders) and rotates to ⌄ while open.
fn chevron_button(
    id: impl Into<gpui::ElementId>,
    open: bool,
    of: Option<&Path>,
) -> gpui::Stateful<gpui::Div> {
    // Every › reads differently: "Subfolders of Users" (#322).
    // A drive root has no name of its own: "C:".
    let name = of.map(|p| {
        p.file_name().map_or_else(
            || p.to_string_lossy().trim_end_matches('\\').to_owned(),
            |n| n.to_string_lossy().into_owned(),
        )
    });
    let label = if let Some(name) = name {
        t!("a11y.subfolders_of", name = name)
    } else {
        t!("a11y.subfolders")
    };
    chevron(id, open, label)
}

/// A › of the path bar: rotates to ⌄ while its menu is open.
fn chevron(
    id: impl Into<gpui::ElementId>,
    open: bool,
    label: impl Into<SharedString>,
) -> gpui::Stateful<gpui::Div> {
    // A small icon button that stays pressed while its menu is open, its › turned down.
    crate::components::IconButton::new(id, Icon::ChevronRight, label)
        .size(crate::components::IconButtonSize::Small)
        .icon_color(path_separator_ink())
        .selected(open)
        .expanded(open)
        .turn(if open {
            std::f32::consts::FRAC_PI_2
        } else {
            0.
        })
        .into_div()
}

fn menu_panel(id: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .role(gpui::Role::Menu)
        .occlude()
        .flex()
        .flex_col()
        .py(theme::s_4())
        .map(theme::menu_surface)
        .ui_font()
        .text_size(theme::fs_14())
        .text_color(theme::text())
}

/// The row of `current` in `items`, if it is there.
fn current_row(items: &[PopupItem], current: Option<&Path>) -> Option<usize> {
    let current = current?;
    items.iter().position(|item| item.path() == Some(current))
}

fn note(text: String) -> AnyElement {
    div()
        .px(theme::s_12())
        .py(theme::s_6())
        .text_size(theme::fs_12())
        .text_color(theme::text_subtle())
        .child(text)
        .into_any_element()
}

#[cfg(test)]
impl Explorer {
    /// Tests: the open › menu's place on the screen, its keyboard row and whether that is lit.
    pub(crate) fn path_popup_for_test(
        &self,
    ) -> Option<(Option<crate::popup::ScreenRect>, Option<usize>, bool)> {
        let popup = self.path_bar.popup.as_ref()?;
        Some((popup.popup.placed(), popup.highlighted, popup.keyboard))
    }

    /// Tests: how far the open › menu's list is scrolled down, and how far it can be.
    pub(crate) fn path_popup_scroll_for_test(&self) -> Option<(Pixels, Pixels)> {
        let popup = self.path_bar.popup.as_ref()?;
        Some((-popup.scroll.offset().y, popup.scroll.max_offset().y))
    }

    /// Tests: the open › menu's rows as (name, detail, in bold).
    pub(crate) fn path_popup_rows_for_test(&self) -> Option<Vec<(String, Option<String>, bool)>> {
        let popup = self.path_bar.popup.as_ref()?;
        let current = popup.current.as_deref();
        Some(
            popup
                .items
                .as_ref()?
                .iter()
                .map(|item| {
                    let bold = current.is_some() && item.path() == current;
                    (item.name.clone(), item.detail.clone(), bold)
                })
                .collect(),
        )
    }

    /// Tests: where the path bar was drawn.
    pub(crate) fn path_bar_bounds_for_test(&self) -> Bounds<Pixels> {
        self.path_bar.bounds.get()
    }

    /// Tests: the fill and line the path bar draws now (resting or being edited).
    pub(crate) fn path_field_for_test(&self) -> (gpui::Rgba, gpui::Rgba) {
        path_field(self.path_bar.editing)
    }

    /// Tests: current autocomplete entries.
    pub(crate) fn suggestion_names(&self) -> Vec<String> {
        self.path_bar.address.candidate_names()
    }

    /// Tests: path input text.
    #[cfg(test)]
    pub(crate) fn path_input_for_test(&self) -> gpui::Entity<crate::text_input::TextInput> {
        self.path_bar.input.clone()
    }

    pub(crate) fn path_text(&self, cx: &App) -> String {
        self.path_bar.input.read(cx).text().to_owned()
    }
}

impl Explorer {
    /// Width of the path bar's title-row slot from the previous frame.
    pub(crate) fn path_bar_slot_width(&self) -> Pixels {
        self.path_bar.slot.get()
    }
}
