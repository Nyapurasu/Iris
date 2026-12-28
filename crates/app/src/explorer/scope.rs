//! Search box scope: **this folder** (live filter), **subfolders** (background walk),
//! **this PC** (index).
//!
//! This is the only place to find files; scopes differ only in reach (Ctrl+T is just "go to").
//! While the box has focus the search panel shows below it: where to search, the filters
//! (`explorer/filters.rs`) and, for "this PC", index status (building, live updates, rebuild,
//! background service).
//!
//! Keyboard: Tab passes the panel by, from the box to the window's next stop, as in File
//! Explorer (#795). Alt+Down, or Enter in the empty box, moves into it on the selected scope;
//! arrows move inside it ([`PanelItem`], [`step`]), Tab leaves it for the next stop and Shift+Tab
//! for the box, Enter or Space activates, Delete removes a filter, Esc closes a menu and then the
//! panel. The scopes are a radio group: Left and Right select. Typing goes on into the box.
//!
//! "This PC" reuses the subfolder search result list with an empty root and the full path in `rel`,
//! so open, open location, context menu and preview need no separate code.

use std::borrow::Cow;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, ClickEvent, Context, FocusHandle, Focusable, KeyBinding, KeyDownEvent,
    MouseButton, MouseDownEvent, Pixels, SharedString, Window, actions, div, prelude::*, svg,
};
use iris_core::format::format_count;
use iris_core::index_query as iq;
use iris_core::index_query::Facet;
use iris_core::{Entry, EntryKind, SearchHit, SearchResults};
use rust_i18n::t;

use super::filters::PanelGeometry;
use super::search_parts::Partition;
use super::{Explorer, ExplorerEvent};
use crate::a11y::A11yExt as _;
use crate::assets::Icon;
use crate::global_search::{Found, GlobalSearch, SearchArea};
use crate::keynav::KeyStop as _;
use crate::theme::{self, UiFont as _};
use crate::workspace::TooltipBelowExt as _;

actions!(
    explorer,
    [
        PanelEnter,
        PanelUp,
        PanelDown,
        PanelLeft,
        PanelRight,
        PanelHome,
        PanelEnd,
        PanelActivate,
        PanelClose,
        PanelNext,
        PanelPrev,
        PanelClear,
    ]
);

/// Key context of the search panel.
const PANEL_CONTEXT: &str = "SearchPanel";

pub(crate) fn bind_keys(cx: &mut App) {
    let address = Some("PathBar");
    let panel = Some(PANEL_CONTEXT);
    cx.bind_keys([
        // Tab in the filter box goes on to the window's next stop, past the search panel, as
        // File Explorer's search box does: the keyboard reaches the list without stopping in
        // the panel (#795). Alt+Down, the key that opens a drop-down, moves into the panel (and
        // so does Enter in the empty address field). Shift+Tab goes to the previous
        // stop (`workspace.rs`).
        KeyBinding::new("alt-down", PanelEnter, address),
        KeyBinding::new("up", PanelUp, panel),
        KeyBinding::new("down", PanelDown, panel),
        KeyBinding::new("left", PanelLeft, panel),
        KeyBinding::new("right", PanelRight, panel),
        KeyBinding::new("home", PanelHome, panel),
        KeyBinding::new("end", PanelEnd, panel),
        KeyBinding::new("enter", PanelActivate, panel),
        KeyBinding::new("space", PanelActivate, panel),
        KeyBinding::new("escape", PanelClose, panel),
        KeyBinding::new("tab", PanelNext, panel),
        KeyBinding::new("shift-tab", PanelPrev, panel),
        KeyBinding::new("delete", PanelClear, panel),
        KeyBinding::new("backspace", PanelClear, panel),
    ]);
}

/// A keyboard stop in the search panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PanelItem {
    Scope(Scope),
    /// "This PC": live updates (background service).
    IndexService,
    /// "This PC": rebuild the index.
    IndexRebuild,
    Filter(Facet),
    ClearFilters,
    Contents,
}

/// The search panel's own state: the filter menu open in it and its highlighted row, the
/// keyboard position, where it was drawn, and whether it is open or was dismissed.
pub(super) struct SearchPanel {
    /// Filter whose menu is open in the panel.
    pub(super) menu: Option<Facet>,
    pub(super) menu_motion: crate::motion::DropdownMotion<Facet>,
    /// Highlighted row of that menu.
    pub(super) menu_cursor: usize,
    /// Whether that row is lit: only once a key moved it or the menu was opened with the keys.
    /// Opened with the mouse, the row under the pointer is the only one lit.
    pub(super) menu_keys: bool,
    /// Keyboard focus inside the panel (Alt+Down from the box). Mouse use keeps focus in the box so
    /// typing goes on there.
    pub(super) focus: FocusHandle,
    /// Keyboard position in the panel.
    pub(super) cursor: PanelItem,
    /// Where the panel and its filter buttons were drawn (to place a filter's menu).
    pub(super) geometry: Rc<RefCell<PanelGeometry>>,
    /// Esc closed the panel; it stays closed until the box is focused again or Alt+Down.
    pub(super) dismissed: bool,
    /// The scope strip collapses once typing starts so it doesn't cover the list. Alt+Down or
    /// the scope chip reopens it.
    pub(super) strip_open: bool,
}

impl SearchPanel {
    pub(super) fn new(focus: FocusHandle) -> Self {
        Self {
            menu: None,
            menu_motion: crate::motion::DropdownMotion::default(),
            menu_cursor: 0,
            menu_keys: false,
            focus,
            cursor: PanelItem::Scope(Scope::Here),
            geometry: Rc::default(),
            dismissed: false,
            strip_open: false,
        }
    }

    /// Opens the panel with the keyboard at `at` and no menu open.
    fn open_at(&mut self, at: PanelItem) {
        self.dismissed = false;
        self.strip_open = true;
        self.menu = None;
        self.cursor = at;
    }

    /// Esc: closed until the box is focused again or Alt+Down.
    pub(super) const fn dismiss(&mut self) {
        self.dismissed = true;
        self.strip_open = false;
    }
}

/// A move inside the panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Move {
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    /// Tab: the next row's first item.
    NextRow,
    /// Shift+Tab: the previous row's first item.
    PrevRow,
}

/// Where `mv` from `at` lands in `rows` (non-empty rows, top to bottom); `None` leaves the panel
/// for the box (up from the first row, Tab past the last, Shift+Tab before the first). Left and
/// right stop at the ends of a row; up and down keep the column as far as the row reaches.
pub(crate) fn step(rows: &[Vec<PanelItem>], at: PanelItem, mv: Move) -> Option<PanelItem> {
    let (r, c) = rows
        .iter()
        .enumerate()
        .find_map(|(r, row)| row.iter().position(|i| *i == at).map(|c| (r, c)))?;
    let row = &rows[r];
    let column = |row: &[PanelItem]| row.get(c.min(row.len().saturating_sub(1))).copied();
    match mv {
        Move::Left => row.get(c.saturating_sub(1)).copied(),
        Move::Right => row.get((c + 1).min(row.len() - 1)).copied(),
        Move::Home => row.first().copied(),
        Move::End => row.last().copied(),
        Move::Up => r.checked_sub(1).and_then(|p| column(&rows[p])),
        Move::Down => rows.get(r + 1).map_or(Some(at), |n| column(n)),
        Move::NextRow => rows.get(r + 1).and_then(|n| n.first().copied()),
        Move::PrevRow => r.checked_sub(1).and_then(|p| rows[p].first().copied()),
    }
}

/// Section heading in the panel, with an optional control on the right.
pub(super) fn panel_heading(
    label: impl Into<SharedString>,
    trailing: Option<AnyElement>,
) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(theme::s_8())
        .min_h(theme::s_24())
        .child(
            div()
                .text_size(theme::fs_12())
                .font_weight(theme::FW_STRONG)
                .text_color(theme::text_muted())
                .child(label.into()),
        )
        .children(trailing)
}

/// Max "this PC" results (top matches by score).
const MAX_COMPUTER_HITS: usize = 1_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Scope {
    #[default]
    All,
    Here,
    Subfolders,
    Computer,
}

impl Scope {
    #[cfg(test)]
    pub(crate) const ALL: [Self; 4] = [Self::Here, Self::Subfolders, Self::Computer, Self::All];

    pub(crate) fn label(self) -> Cow<'static, str> {
        match self {
            Self::All => t!("scope.all"),
            Self::Here => t!("scope.here"),
            Self::Subfolders => t!("scope.subfolders"),
            Self::Computer => t!("scope.computer"),
        }
    }

    pub(crate) const fn icon(self) -> Icon {
        match self {
            Self::All => Icon::Search,
            Self::Here => Icon::Folder,
            Self::Subfolders => Icon::Subfolders,
            Self::Computer => Icon::Drive,
        }
    }
}

/// Convert index hits to search results: empty root, full path in `rel` (`root.join(rel)` is the
/// path). Similar hits, when looked for, come after the exact ones (#396).
pub(super) fn to_results(found: Found, generation: iris_core::service::Gen) -> SearchResults {
    relative_results(found, generation, PathBuf::new())
}

pub(super) fn relative_results(
    found: Found,
    generation: iris_core::Gen,
    root: PathBuf,
) -> SearchResults {
    let similar = found.similar.as_ref().map_or(0, Vec::len);
    let count = found.total.max(similar);
    let hits: Vec<Arc<SearchHit>> = found
        .exact
        .into_iter()
        .chain(found.similar.into_iter().flatten())
        .map(|hit| {
            let name = hit.path.file_name().map_or_else(
                || hit.path.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            );
            let kind = if hit.is_dir {
                EntryKind::Dir
            } else {
                EntryKind::File
            };
            Arc::new(SearchHit {
                rel: Arc::from(
                    hit.path
                        .strip_prefix(&root)
                        .unwrap_or(&hit.path)
                        .to_string_lossy()
                        .as_ref(),
                ),
                entry: Entry::new(
                    name.as_str(),
                    kind,
                    hit.size,
                    hit.modified,
                    hit.attributes(),
                ),
                snippet: None,
            })
        })
        .collect();
    SearchResults {
        generation,
        root,
        matched: u32::try_from(count).unwrap_or(u32::MAX),
        hits: Arc::new(hits),
        scanned: 0,
        errors: 0,
        searching: false,
        truncated: false,
        contents: false,
        index_scope: iris_core::search::IndexScope::for_fallback(found.uncovered),
        read: 0,
        unread: 0,
        similar,
    }
}

/// The "this PC" scope's query against the index: its serial (stale results are dropped), the
/// task waiting for it, the index size at the last query and the watch on the index. Only this
/// module reads or changes it; others cancel the query in flight.
pub(super) struct PcQuery {
    pub(super) truncated: bool,
    serial: u64,
    revision: u64,
    version: u64,
    offline_task: Option<gpui::Task<()>>,
    pub(super) offline: Vec<String>,
    task: Option<gpui::Task<()>>,
    ready: bool,
    watch: Option<gpui::Subscription>,
}

impl PcQuery {
    pub(super) fn remember_index_ready(&mut self, ready: bool) {
        self.ready = ready;
    }

    pub(super) const fn new() -> Self {
        Self {
            truncated: false,
            serial: 0,
            revision: 0,
            version: 0,
            offline_task: None,
            offline: Vec::new(),
            task: None,
            ready: false,
            watch: None,
        }
    }

    /// Drops the query in flight, so its results never land.
    pub(super) fn cancel(&mut self) {
        self.serial += 1;
        self.offline.clear();
        self.offline_task = None;
        self.task = None;
    }
}

impl Explorer {
    /// The scope the box shows: the one waiting for the first character, else the one in use.
    pub(crate) const fn scope(&self) -> Scope {
        if self.top_row.draft.is_some() {
            return Scope::All;
        }
        match self.search.waiting {
            Some(scope) => scope,
            None => self.active_scope(),
        }
    }

    /// The scope searched right now: `Here` while a chosen scope waits for something to search.
    pub(crate) const fn active_scope(&self) -> Scope {
        if self.search.mode && self.search.parts.active {
            return Scope::All;
        }
        match (self.search.mode, self.search.global) {
            (false, _) => Scope::Here,
            (true, false) => Scope::Subfolders,
            (true, true) => Scope::Computer,
        }
    }

    /// Change scope: keep the typed text and rerun for the new scope. With nothing typed yet,
    /// subfolders and this PC wait for the first character and the list stays the folder's, as
    /// File Explorer's search box does: the keyboard goes on from the box to the files (#795).
    pub(crate) fn set_scope(&mut self, scope: Scope, cx: &mut Context<Self>) {
        if self.top_row.draft.is_some() {
            return;
        }
        let scope = if scope == Scope::Computer && !GlobalSearch::allowed(cx) {
            Scope::Subfolders
        } else {
            scope
        };
        let waited = self.search.waiting.take();
        if scope != Scope::Here && !self.search.mode && self.nothing_to_search() {
            self.search.waiting = Some(scope);
            if waited != Some(scope) {
                self.refresh_placeholders(&rust_i18n::locale(), cx);
                cx.notify();
            }
            return;
        }
        if waited.is_some() {
            self.refresh_placeholders(&rust_i18n::locale(), cx);
            cx.notify();
        }
        if scope == self.active_scope() {
            // "Subfolders" again while searching one folder ("Search in this folder"): back to
            // the whole folder shown.
            if scope == Scope::Subfolders && self.search.within.take().is_some() {
                self.search.root = None;
                self.refresh_placeholders(&rust_i18n::locale(), cx);
                self.update_search(cx);
                cx.notify();
            }
            return;
        }
        let global = matches!(scope, Scope::Computer | Scope::All);
        // Similar results open (or shown because nothing matched as typed) in one scope stay
        // closed in another until asked for there.
        self.similar.close();
        if self.search.mode {
            // Subfolders <-> this PC: old results can't stay.
            self.search.service.stop();
            self.search.root = None;
            self.search.results = None;
            self.search.cursor = None;
            self.reset_search_pick();
            self.pc_query.cancel();
            self.search.parts.stop();
        }
        self.search.parts.active = scope == Scope::All;
        self.search.global = global;
        if scope == Scope::Here {
            self.set_search_mode(false, cx);
        } else if self.search.mode {
            self.refresh_placeholders(&rust_i18n::locale(), cx);
            self.update_search(cx);
        } else {
            self.set_search_mode(true, cx);
        }
        cx.notify();
    }

    /// "Search in this folder" on a folder item: a subfolder search rooted at `dir`, with the
    /// cursor in the search box, like VS Code's "Find in Folder". The folder shown stays.
    pub(crate) fn search_in_folder(
        &mut self,
        dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dir = iris_core::remote::canonical(dir);
        let here = self.current_path() == Some(dir.as_path());
        self.search.within = (!here).then_some(dir);
        self.search.parts.invalidate_walk();
        if self.active_scope() == Scope::All {
            self.update_search(cx);
        } else {
            self.set_scope(Scope::All, cx);
        }
        self.refresh_placeholders(&rust_i18n::locale(), cx);
        self.focus_filter_input(window, cx);
    }

    /// The folder "Search in this folder" searches, as its path below the folder shown
    /// (`src\ui`), or its name when it isn't below it.
    pub(crate) fn search_in_name(&self) -> Option<String> {
        let dir = self.search.within.as_ref()?;
        let below = self
            .current_path()
            .and_then(|here| dir.strip_prefix(here).ok())
            .filter(|rel| !rel.as_os_str().is_empty());
        Some(below.map_or_else(
            || {
                if let Some(name) = crate::place_names::shown_name(&self.display.place_names, dir) {
                    return name;
                }
                dir.file_name().map_or_else(
                    || dir.display().to_string(),
                    |n| n.to_string_lossy().into_owned(),
                )
            },
            |rel| rel.display().to_string(),
        ))
    }

    /// Keep focus in the box after a scope change (without selecting all, so typing doesn't
    /// overwrite).
    pub(crate) fn keep_filter_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = self.path_bar.input.read(cx).focus_handle(cx);
        if !focus.is_focused(window) {
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    pub(super) fn bind_scope_actions<E: InteractiveElement>(el: E, cx: &mut Context<Self>) -> E {
        el.on_action(cx.listener(|this, _: &PanelEnter, window, cx| {
            this.enter_panel(window, cx);
        }))
    }

    /// Keyboard focus into the panel, on the selected scope (Alt+Down, or Enter in the empty
    /// box).
    pub(super) fn enter_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.path_bar.address.open = true;
        self.panel.strip_open = true;
        let at = self.panel_rows(cx)[0][0];
        self.focus_panel(at, window, cx);
    }

    /// Keyboard stops of the panel, row by row, as drawn.
    pub(crate) fn panel_rows(&self, cx: &App) -> Vec<Vec<PanelItem>> {
        let mut rows = Vec::new();
        if self.scope() == Scope::Computer {
            let (service, rebuild) = index_control_state(cx);
            let controls: Vec<PanelItem> = [
                service.map(|_| PanelItem::IndexService),
                rebuild.then_some(PanelItem::IndexRebuild),
            ]
            .into_iter()
            .flatten()
            .collect();
            if !controls.is_empty() {
                rows.push(controls);
            }
        }
        let mut filters: Vec<PanelItem> = super::filters::FACETS.map(PanelItem::Filter).to_vec();
        if self.any_filter() {
            filters.push(PanelItem::ClearFilters);
        }
        rows.push(filters);
        rows.push(vec![PanelItem::Contents]);
        rows
    }

    /// The keyboard position, moved to a neighbour when its item went away (Clear filters after
    /// clearing, index controls after leaving "this PC").
    pub(crate) fn panel_at(&self, rows: &[Vec<PanelItem>]) -> PanelItem {
        let at = self.panel.cursor;
        if rows.iter().any(|row| row.contains(&at)) {
            return at;
        }
        match at {
            PanelItem::ClearFilters => PanelItem::Filter(Facet::Date),
            _ => PanelItem::Scope(self.scope()),
        }
    }

    /// Moves keyboard focus into the panel at `at`, opening it.
    fn focus_panel(&mut self, at: PanelItem, window: &mut Window, cx: &mut Context<Self>) {
        self.panel.open_at(at);
        window.focus(&self.panel.focus, cx);
        cx.notify();
    }

    /// Back to the box, the panel staying open.
    fn panel_to_box(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.retract_filter_menu(cx);
        self.keep_filter_focus(window, cx);
    }

    fn panel_move(&mut self, mv: Move, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(facet) = self.panel.menu {
            let count = self.menu_choices(facet).len().max(1);
            self.panel.menu_keys = true;
            match mv {
                Move::Up => self.panel.menu_cursor = (self.panel.menu_cursor + count - 1) % count,
                Move::Down => self.panel.menu_cursor = (self.panel.menu_cursor + 1) % count,
                Move::Home => self.panel.menu_cursor = 0,
                Move::End => self.panel.menu_cursor = count - 1,
                // Like a menu bar: the neighbouring filter's menu opens instead.
                Move::Left | Move::Right => {
                    let rows = self.panel_rows(cx);
                    if let Some(PanelItem::Filter(next)) = step(&rows, PanelItem::Filter(facet), mv)
                        && next != facet
                    {
                        self.panel.menu = None;
                        self.toggle_filter_menu(next, true, window, cx);
                    }
                }
                Move::NextRow | Move::PrevRow => {
                    self.retract_filter_menu(cx);
                    self.panel_move(mv, window, cx);
                    return;
                }
            }
            cx.notify();
            return;
        }
        // The panel is one Tab stop (#322): Tab leaves it for the window's next stop and Shift+Tab
        // for the box; the arrows move inside (a row at a time, or along it).
        match mv {
            Move::NextRow => {
                cx.emit(ExplorerEvent::StepStop(true));
                return;
            }
            Move::PrevRow => {
                self.panel_to_box(window, cx);
                return;
            }
            _ => {}
        }
        let rows = self.panel_rows(cx);
        let at = self.panel_at(&rows);
        let Some(next) = step(&rows, at, mv) else {
            // Up from the first row goes back to the box.
            self.panel_to_box(window, cx);
            return;
        };
        match (next, mv) {
            // Scopes are radio buttons: Left, Right, Home and End select.
            (PanelItem::Scope(scope), Move::Left | Move::Right | Move::Home | Move::End) => {
                self.panel.cursor = next;
                self.set_scope(scope, cx);
            }
            // Coming into the scope row from another row: the selected one.
            (PanelItem::Scope(_), _) => self.panel.cursor = PanelItem::Scope(self.scope()),
            _ => self.panel.cursor = next,
        }
        cx.notify();
    }

    fn panel_activate(&mut self, _: &PanelActivate, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(facet) = self.panel.menu {
            let ix = self.panel.menu_cursor;
            self.pick_menu_choice(facet, ix, window, cx);
            return;
        }
        let rows = self.panel_rows(cx);
        match self.panel_at(&rows) {
            PanelItem::Scope(scope) => self.set_scope(scope, cx),
            PanelItem::Filter(facet) => self.toggle_filter_menu(facet, true, window, cx),
            PanelItem::ClearFilters => {
                self.clear_filters(window, cx);
                self.panel.cursor = PanelItem::Filter(Facet::Type);
            }
            PanelItem::Contents => {
                if self.contents_usable() {
                    self.toggle_contents(window, cx);
                }
            }
            PanelItem::IndexService => {
                let (service, _) = index_control_state(cx);
                if let (Some(global), Some((installed, false))) =
                    (GlobalSearch::global(cx), service)
                {
                    global.update(cx, |g, cx| g.set_service(!installed, cx));
                }
            }
            PanelItem::IndexRebuild => {
                if let Some(global) = GlobalSearch::global(cx) {
                    global.read(cx).rebuild();
                }
            }
        }
        cx.notify();
    }

    /// Esc: closes the open menu, else the panel (back to the box, which keeps its text).
    fn panel_close(&mut self, _: &PanelClose, window: &mut Window, cx: &mut Context<Self>) {
        if self.retract_filter_menu(cx) {
            cx.notify();
            return;
        }
        self.panel.dismiss();
        if self.path_bar.editing {
            self.path_bar.address.clear();
        }
        self.keep_filter_focus(window, cx);
        cx.notify();
    }

    /// Delete on a filter removes it.
    fn panel_clear(&mut self, _: &PanelClear, window: &mut Window, cx: &mut Context<Self>) {
        if self.panel.menu.is_none()
            && let PanelItem::Filter(facet) = self.panel.cursor
        {
            self.set_facet(facet, None, window, cx);
        }
    }

    /// A character typed while the panel has focus goes on into the box.
    fn bind_panel_actions<E: InteractiveElement>(el: E, cx: &mut Context<Self>) -> E {
        let mover = |mv: Move| {
            move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                this.panel_move(mv, window, cx);
            }
        };
        let (up, down, left, right) = (
            mover(Move::Up),
            mover(Move::Down),
            mover(Move::Left),
            mover(Move::Right),
        );
        let (home, end, next, prev) = (
            mover(Move::Home),
            mover(Move::End),
            mover(Move::NextRow),
            mover(Move::PrevRow),
        );
        el.on_action(cx.listener(move |this, _: &PanelUp, w, cx| up(this, w, cx)))
            .on_action(cx.listener(move |this, _: &PanelDown, w, cx| down(this, w, cx)))
            .on_action(cx.listener(move |this, _: &PanelLeft, w, cx| left(this, w, cx)))
            .on_action(cx.listener(move |this, _: &PanelRight, w, cx| right(this, w, cx)))
            .on_action(cx.listener(move |this, _: &PanelHome, w, cx| home(this, w, cx)))
            .on_action(cx.listener(move |this, _: &PanelEnd, w, cx| end(this, w, cx)))
            .on_action(cx.listener(move |this, _: &PanelNext, w, cx| next(this, w, cx)))
            .on_action(cx.listener(move |this, _: &PanelPrev, w, cx| prev(this, w, cx)))
            .on_action(cx.listener(Self::panel_activate))
            .on_action(cx.listener(Self::panel_close))
            .on_action(cx.listener(Self::panel_clear))
            .on_key_down(cx.listener(Self::panel_key_down))
    }

    fn panel_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let keys = &event.keystroke;
        if keys.modifiers.control || keys.modifiers.alt || keys.modifiers.platform {
            return;
        }
        let Some(text) = keys.key_char.as_deref().filter(|c| !c.trim().is_empty()) else {
            return;
        };
        self.append_address_text(text, window, cx);
        cx.stop_propagation();
    }

    /// Query "this PC" in the background and swap in results when they arrive (dropped if the text
    /// or scope changed meanwhile). Old results stay until then to avoid flicker.
    pub(crate) fn run_global(&mut self, cx: &mut Context<Self>) {
        if self.search.tag_task.is_some() {
            return;
        }
        if !GlobalSearch::allowed(cx) {
            self.pc_query.cancel();
            if !self.search.parts.active {
                self.set_scope(Scope::Subfolders, cx);
            }
            return;
        }
        GlobalSearch::ensure_query_index(cx);
        self.query_index(cx);
    }

    fn lookup_offline(&mut self, query: &str, cx: &mut Context<Self>) {
        self.pc_query.offline.clear();
        self.pc_query.offline_task = None;
        if self.active_scope() != Scope::Computer || self.search.parts.active {
            return;
        }
        let Some(lookup) =
            GlobalSearch::global(cx).and_then(|g| g.read(cx).offline_search(query.to_owned()))
        else {
            return;
        };
        let serial = self.pc_query.serial;
        self.pc_query.offline_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(320))
                .await;
            let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let _guard = crate::global_search::CancelOnDrop(std::sync::Arc::clone(&cancel));
            let names = cx
                .background_executor()
                .spawn(async move { lookup.run(&cancel) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if serial == this.pc_query.serial {
                    this.pc_query.offline = names;
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn indexed_subfolders(&self, cx: &App) -> bool {
        self.active_scope() == Scope::Subfolders
            && GlobalSearch::allowed(cx)
            && GlobalSearch::global(cx).is_some()
            && !iq::has_content_term(&self.query)
    }

    pub(super) fn needs_index_resort(&self) -> bool {
        (self.pc_query.task.is_some() || self.pc_query.truncated)
            && (matches!(self.active_scope(), Scope::Computer | Scope::All)
                || self.search.parts.active
                || self.active_scope() == Scope::Subfolders)
    }
    pub(super) fn query_index(&mut self, cx: &mut Context<Self>) {
        if self.search.tag_task.is_some() {
            return;
        }
        self.watch_global(cx);
        let scope = self.active_scope();
        let below = self
            .indexed_subfolders(cx)
            .then(|| self.search.root.as_ref().map(|(path, _)| path.clone()))
            .flatten();
        self.pc_query.serial += 1;
        let serial = self.pc_query.serial;
        // The index has names only: `content:` is left out (the result area says so).
        let query = iq::without_content(&self.query).trim().to_string();
        self.lookup_offline(&query, cx);
        let search = GlobalSearch::global(cx).and_then(|g| {
            let g = g.read(cx);
            self.pc_query.revision = g.revision;
            self.pc_query.version = g.results_version;
            self.pc_query.ready = Self::computer_ready(cx);
            if query.is_empty() || !g.enabled() {
                return None;
            }
            let (folder, limit) = if self.search.parts.active {
                (
                    self.search.parts.excluded_root(),
                    self.search.parts.computer_limit(),
                )
            } else if let Some(root) = &below {
                (Some(root.clone()), iris_core::search::MAX_HITS)
            } else {
                (None, MAX_COMPUTER_HITS)
            };
            g.search_area(
                query.clone(),
                limit,
                !self.search.parts.active && self.similar_opened(),
                SearchArea {
                    best: self.search.sort.into(),
                    folder,
                    show_hidden: self.display.show_hidden,
                    below_only: below.is_some(),
                },
                cx,
            )
        });
        if self.search.parts.active {
            // A content-only query has no work for the name index. Waiting for
            // it would leave the combined result busy with no completion event.
            self.combined_computer_pending(search.is_some(), cx);
        }
        let Some(search) = search else {
            self.pc_query.task = None;
            if !self.search.parts.active {
                self.search.results = None;
                self.search.cursor = None;
                self.reset_search_pick();
            }
            cx.notify();
            return;
        };
        self.pc_query.task = Some(cx.spawn(async move |this, cx| {
            let mut found = search.await;
            let _ = this.update(cx, |this, cx| {
                if this.pc_query.serial != serial || this.active_scope() != scope {
                    return;
                }
                this.pc_query.task = None;
                let capped = |r: &crate::global_search::Found| r.total > r.exact.len();
                this.pc_query.truncated =
                    capped(&found) || found.below.as_deref().is_some_and(capped);
                if let Some(root) = below {
                    let results = relative_results(found, this.search.service.current_gen(), root);
                    let results = this.without_gone(results);
                    let results = this.arrange_results(results);
                    this.show_search_results(results);
                } else if this.search.parts.active {
                    if let Some(below) = found.below.take() {
                        this.indexed_below(*below);
                    }
                    let results = to_results(found, this.search.service.current_gen());
                    this.search_part_result(Partition::Computer, results, cx);
                } else {
                    let results =
                        this.without_gone(to_results(found, this.search.service.current_gen()));
                    let results = this.arrange_results(results);
                    this.show_search_results(results);
                }
                cx.notify();
                // Apply the completed result first. Many live revisions while
                // it was running are satisfied by one query of the latest view.
                if GlobalSearch::global(cx)
                    .is_some_and(|g| g.read(cx).results_version != this.pc_query.version)
                {
                    this.query_index(cx);
                }
            });
        }));
    }

    /// Subscribe to index status on first use of "this PC": requery when built or refreshed, redraw
    /// on other changes (build progress).
    pub(super) fn watch_global(&mut self, cx: &mut Context<Self>) {
        if self.pc_query.watch.is_some() {
            return;
        }
        let Some(global) = GlobalSearch::global(cx) else {
            return;
        };
        self.pc_query.watch = Some(cx.observe(&global, |this: &mut Self, global, cx| {
            if !matches!(
                this.active_scope(),
                Scope::Computer | Scope::All | Scope::Subfolders
            ) {
                return;
            }
            let updated = global.read(cx).results_version != this.pc_query.version;
            let ready = Self::computer_ready(cx);
            let changed = global.read(cx).revision != this.pc_query.revision;
            if !changed && this.pc_query.task.is_some() {
                cx.notify();
                return;
            }
            if changed {
                this.pc_query.revision = global.read(cx).revision;
                this.pc_query.cancel();
                this.search.results = None;
                this.reset_search_pick();
            }
            if changed && this.search.parts.active {
                this.search.parts.invalidate_walk();
                this.run_combined_search(cx);
            } else if !changed
                && updated
                && this.indexed_subfolders(cx)
                && !this.nothing_to_search()
            {
                this.query_index(cx);
            } else if this.active_scope() == Scope::Subfolders
                && (changed || ready != this.pc_query.ready)
            {
                this.search.root = None;
                this.update_search(cx);
            } else if this.active_scope() != Scope::Subfolders && (changed || updated) {
                this.run_global(cx);
            }
            cx.notify();
        }));
    }

    fn computer_enabled(cx: &App) -> bool {
        GlobalSearch::global(cx).is_some_and(|g| g.read(cx).enabled())
    }

    pub(super) fn computer_ready(cx: &App) -> bool {
        Self::computer_enabled(cx) && !index_incomplete(cx)
    }

    pub(super) fn index_fallback(&self, cx: &App) -> bool {
        if !GlobalSearch::allowed(cx) || iris_core::index_query::has_content_term(&self.query) {
            return false;
        }
        matches!(
            self.scope(),
            Scope::All | Scope::Computer | Scope::Subfolders
        ) && (!Self::computer_ready(cx)
            || self
                .search
                .results
                .as_ref()
                .is_some_and(SearchResults::index_unavailable))
    }

    pub(super) fn index_footer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        // A chosen scope or an address/search draft can outlive the search itself. The normal
        // folder listing must not pick up the search results' index status while redrawing.
        if !self.search.mode || self.nothing_to_search() || !self.index_fallback(cx) {
            return None;
        }
        let manual =
            GlobalSearch::global(cx).is_some_and(|g| g.read(cx).index_waits_for_manual_update());
        let building = index_incomplete(cx) && !manual;
        let label = if manual {
            t!("settings.index_no_snapshot").into_owned()
        } else if building {
            index_status_text(cx).unwrap_or_default()
        } else if Self::computer_enabled(cx) {
            t!("scope.index_outside_coverage").into_owned()
        } else {
            t!("scope.index_enable_for_more").into_owned()
        };
        let settings = t!("settings.search");
        Some(
            div()
                .debug_selector(|| "search-index-footer".to_owned())
                .flex()
                .flex_wrap()
                .items_center()
                .gap(theme::s_8())
                .py(theme::s_4())
                .px(theme::s_12())
                .text_size(theme::fs_12())
                .text_color(theme::text_muted())
                .child(label)
                .when(!building, |row| {
                    row.child(
                        div()
                            .id("open-index-settings")
                            .debug_selector(|| "open-index-settings".to_owned())
                            .a11y(gpui::Role::Button, settings.clone())
                            .key_stop()
                            .cursor_pointer()
                            .text_color(theme::signal())
                            .child(settings.into_owned())
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(ExplorerEvent::OpenSearchSettings);
                            })),
                    )
                })
                .into_any_element(),
        )
    }

    pub(super) fn address_search_scope_label(&self, cx: &App) -> Cow<'static, str> {
        if !GlobalSearch::allowed(cx) && matches!(self.scope(), Scope::Computer | Scope::All) {
            Scope::Subfolders.label()
        } else if !self.index_fallback(cx) {
            self.scope().label()
        } else if index_incomplete(cx) {
            t!("address.index_building")
        } else if Self::computer_enabled(cx) {
            t!("address.index_uncovered")
        } else {
            t!("address.index_off")
        }
    }

    /// Left side of the context bar (this PC): match count and index status.
    pub(super) fn computer_info(&self, cx: &App) -> Vec<String> {
        let mut parts = Vec::new();
        if let Some(r) = &self.search.results {
            // The index returns only the top matches, so the total is unknown. Exact and similar
            // matches are capped apart.
            let exact = r.hits.len() - r.similar;
            parts.push(
                if exact >= MAX_COMPUTER_HITS || r.similar >= MAX_COMPUTER_HITS {
                    t!("scope.top_hits", count = format_count(MAX_COMPUTER_HITS)).into_owned()
                } else {
                    tn!("info.matched", r.hits.len()).into_owned()
                },
            );
        }
        if let Some(status) = index_status_text(cx) {
            parts.push(status);
        }
        if self
            .search
            .results
            .as_ref()
            .is_some_and(|r| !r.hits.is_empty())
            && index_incomplete(cx)
        {
            parts.push(t!("scope.results_incomplete").into_owned());
        }
        parts
    }

    /// Whether "this PC" shows the "still indexing" state instead of results: the index is
    /// incomplete ([`index_incomplete`]) and nothing has been found yet (a search that finished
    /// empty would otherwise read as "no matches").
    pub(crate) fn shows_building_state(&self, cx: &App) -> bool {
        index_incomplete(cx)
            && self
                .search
                .results
                .as_ref()
                .is_none_or(|r| r.hits.is_empty() && !r.searching)
    }

    /// Placeholder for "this PC" when there's nothing to list yet (off, no text, still indexing);
    /// `None` once there are results.
    pub(super) fn computer_placeholder(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !Self::computer_enabled(cx) {
            return Some(Self::computer_off_state(cx));
        }
        if iq::has_content_term(&self.query) {
            return Some(self.no_match_state(
                t!("scope.contents_unavailable").into_owned(),
                Some(t!("scope.contents_unavailable_hint").into_owned()),
                cx,
            ));
        }
        if self.query.trim().is_empty() {
            return Some(Self::empty_state(
                svg()
                    .path(Icon::Drive.path())
                    .size(theme::icon_empty())
                    .text_color(theme::text_subtle())
                    .into_any_element(),
                t!("scope.computer_prompt").into_owned(),
                Some(t!("search.syntax").into_owned()),
            ));
        }
        if self.shows_building_state(cx) {
            return Some(Self::empty_state(
                svg()
                    .path(Icon::Drive.path())
                    .size(theme::icon_empty())
                    .text_color(theme::text_subtle())
                    .into_any_element(),
                index_status_text(cx).unwrap_or_default(),
                Some(t!("scope.building_hint").into_owned()),
            ));
        }
        None
    }

    fn computer_off_state(cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(theme::s_8())
            .child(
                svg()
                    .path(Icon::Drive.path())
                    .size(theme::icon_empty())
                    .text_color(theme::text_subtle()),
            )
            .child(
                div()
                    .text_size(theme::fs_15())
                    .text_color(theme::text_muted())
                    .child(t!("scope.computer_off").to_string()),
            )
            .child(
                div()
                    .max_w(crate::theme::scaled_px(420.))
                    .text_center()
                    .text_size(theme::fs_12())
                    .text_color(theme::text_subtle())
                    .child(t!("search.index_enable_tip").to_string()),
            )
            .child(
                crate::components::Button::new(
                    "scope-enable-index",
                    t!("scope.enable").into_owned(),
                )
                .variant(crate::components::ButtonVariant::Primary)
                .size(crate::components::ButtonSize::Regular)
                .into_div()
                .mt(theme::s_8())
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    GlobalSearch::enable(cx);
                    this.run_global(cx);
                })),
            )
            .into_any_element()
    }

    /// No match in this folder: offer buttons to widen the scope directly.
    pub(crate) fn widen_buttons(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let targets: &[(Scope, &'static str, Cow<'static, str>)] = match self.scope() {
            Scope::Here => &[
                (
                    Scope::Subfolders,
                    "widen-subfolders",
                    t!("scope.widen_subfolders"),
                ),
                (
                    Scope::Computer,
                    "widen-computer",
                    t!("scope.widen_computer"),
                ),
            ],
            Scope::Subfolders => &[(
                Scope::Computer,
                "widen-computer",
                t!("scope.widen_computer"),
            )],
            // Content search needs the files themselves: offer the scopes that read them.
            Scope::Computer if iq::has_content_term(&self.query) => &[
                (
                    Scope::Subfolders,
                    "narrow-subfolders",
                    t!("scope.widen_subfolders"),
                ),
                (Scope::Here, "narrow-here", t!("scope.search_here")),
            ],
            Scope::Computer | Scope::All => return None,
        };
        let targets = if GlobalSearch::allowed(cx) {
            targets
        } else if self.scope() == Scope::Here {
            &targets[..1]
        } else {
            return None;
        };
        let mut row = div().mt(theme::s_8()).flex().gap(theme::s_8());
        for (target, id, label) in targets {
            let target = *target;
            row = row.child(
                crate::components::Button::new(*id, label.to_string())
                    .icon(target.icon())
                    .size(crate::components::ButtonSize::Regular)
                    .into_div()
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.set_scope(target, cx);
                        this.keep_filter_focus(window, cx);
                    })),
            );
        }
        Some(row.into_any_element())
    }

    /// Small chip on the right of the box: shows the scope when it isn't "this folder", even
    /// without focus. Also shown while typing with the strip collapsed; click to reopen the strip.
    /// The scope chip's text: the folder searched (this pane's, or the one searched with its
    /// subfolders), or "This PC".
    pub(super) fn scope_chip_label(&self) -> String {
        let scope = self.scope();
        let folder = match scope {
            Scope::Here => self.folder_label(),
            Scope::Subfolders => self.search_in_name(),
            Scope::Computer | Scope::All => None,
        };
        folder.unwrap_or_else(|| scope.label().to_string())
    }

    /// While search results show in place of the folder (subfolders or this PC, with something
    /// typed): where they come from, which the tab and the path bar name (#562). The folder
    /// searched is named as its tab would be.
    pub(crate) fn search_place(&self) -> Option<String> {
        if !self.search.mode || self.query.trim().is_empty() {
            return None;
        }
        Some(match self.scope() {
            Scope::Computer | Scope::All => self.scope().label().into_owned(),
            Scope::Here | Scope::Subfolders => self
                .search_in_name()
                .unwrap_or_else(|| self.folder_title().to_string()),
        })
    }

    /// A search Home started: this pane searches `scope` for `text`, with the keyboard in its box
    /// to go on typing (#559).
    pub(crate) fn search_from_page(
        &mut self,
        scope: Scope,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_scope(scope, cx);
        self.write_query(text, None, true, window, cx);
        self.commit_written_query(cx);
        // Typed text closes the scope strip, as typing in the folder's own box does; `write_query`
        // opens it for the panel's own picks.
        self.panel.strip_open = false;
    }

    /// The name of the folder this pane shows (a drive's full path).
    pub(super) fn folder_label(&self) -> Option<String> {
        self.display_path().map(|p| {
            p.file_name().map_or_else(
                || p.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            )
        })
    }

    /// The search box's placeholder for the scope in use, always starting with the same verb:
    /// "Search <folder> (Ctrl+F)", "Search subfolders of <folder>", "Search this PC". `short`
    /// drops the folder's name, for a box too narrow for it.
    pub(crate) fn filter_placeholder(&self, locale: &str, short: bool) -> String {
        let name = if short {
            None
        } else if self.scope() == Scope::Subfolders {
            self.search_in_name().or_else(|| self.folder_label())
        } else {
            self.folder_label()
        };
        match (self.scope(), name) {
            (Scope::Here, None) => t!("filter.placeholder", locale = locale),
            (Scope::Here, Some(folder)) => {
                t!("filter.placeholder_in", folder = folder, locale = locale)
            }
            (Scope::Subfolders, None) => t!("filter.search_placeholder", locale = locale),
            (Scope::Subfolders, Some(name)) => {
                t!("filter.search_in_placeholder", name = name, locale = locale)
            }
            (Scope::Computer, _) => t!("filter.computer_placeholder", locale = locale),
            (Scope::All, _) => t!("filter.all_placeholder", locale = locale),
        }
        .into_owned()
    }

    pub(super) fn render_search_panel(
        &self,
        width: Pixels,
        address_choices: Option<AnyElement>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let current =
            if !GlobalSearch::allowed(cx) && matches!(self.scope(), Scope::Computer | Scope::All) {
                Scope::Subfolders
            } else {
                self.scope()
            };
        let keyboard = self.panel.focus.is_focused(window);
        let rows = self.panel_rows(cx);
        // The keyboard position, while the panel has focus and no menu is open.
        let cursor = (keyboard && self.panel.menu.is_none()).then(|| self.panel_at(&rows));
        let status = div()
            .min_h(theme::s_24())
            .flex()
            .items_center()
            .gap(theme::s_8())
            .text_size(theme::fs_12())
            .text_color(theme::text_subtle())
            .child(div().flex_1().min_w_0().child(match current {
                Scope::Here => t!("scope.here_hint").to_string(),
                Scope::Subfolders => self.search_in_name().map_or_else(
                    || t!("scope.subfolders_hint").to_string(),
                    |name| t!("scope.search_in_hint", name = name).to_string(),
                ),
                Scope::Computer | Scope::All => {
                    index_status_text(cx).unwrap_or_else(|| t!("scope.computer_off").into_owned())
                }
            }))
            .when(current == Scope::Computer, |d| {
                d.children(index_controls(cursor, cx))
            });
        // Iris routes all three focus commands to the same address search.
        let overrides = crate::settings::SettingsStore::try_global(cx)
            .map_or_else(Default::default, |s| s.read(cx).settings.shortcuts.clone());
        let mut shortcuts = Vec::new();
        for id in ["focus_filter", "focus_search", "focus_computer_search"] {
            if let Some(key) = crate::commands::find(id)
                .and_then(|cmd| crate::commands::shown_key(cmd, &overrides))
                && !shortcuts.contains(&key)
            {
                shortcuts.push(key);
            }
        }
        let footer = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap(theme::s_4())
            .children(shortcuts.into_iter().enumerate().map(|(index, key)| {
                div()
                    .id(("scope-key", index))
                    .a11y_row_text(key.clone().into())
                    .child(crate::components::Keycap::new(key))
            }))
            .child(div().flex_1())
            .justify_end()
            .text_size(theme::fs_12())
            .text_color(theme::text_subtle())
            .child(if keyboard {
                t!("scope.keys_hint").into_owned()
            } else {
                t!("scope.open_hint").into_owned()
            });
        let panel = div()
            .id("search-panel")
            .key_context(PANEL_CONTEXT)
            .track_focus(&self.panel.focus)
            .a11y(gpui::Role::Group, t!("search.panel"))
            .relative()
            // At least as wide as the box above it, so the two line up.
            .w(width)
            .p(theme::s_16())
            .flex()
            .flex_col()
            // Sections apart, their parts close: everything on one left edge.
            .gap(theme::s_16())
            // No border: GPUI draws it over the children, through an open filter menu.
            .rounded(theme::r_12())
            .when(theme::acrylic(), |d| {
                d.backdrop_blur(theme::acrylic_blur())
            })
            .bg(theme::menu_bg())
            .shadow(theme::elev_3())
            .ui_font()
            .occlude()
            // Clicks on the panel must not start a marquee in the list below or move focus.
            .on_mouse_down(MouseButton::Left, |_: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
            })
            .child(super::filters::panel_measure(&self.panel.geometry))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(theme::s_8())
                    .child(status),
            )
            .child(self.render_filter_section(cursor, cx))
            .children(address_choices)
            .child(footer)
            // Last, so it covers what is below its button.
            .children(self.render_filter_menu(keyboard, window, cx));
        let panel = Self::bind_panel_actions(panel, cx);
        // The address overlay owns the dropdown transition for this panel and its contents.
        panel.into_any_element()
    }
}

/// The folder list and its search results, as the search box's interface sees them
/// (`page_filter.rs`): the box filters the folder or searches the scope it names. Their box and
/// matching are drawn and run in this module and `filters.rs`.
impl crate::page_filter::FilterPage for Explorer {
    fn filter_target(&self) -> Option<crate::page_filter::FilterTarget> {
        Some(crate::page_filter::FilterTarget::Items)
    }

    fn search_scope(&self) -> (Icon, SharedString) {
        (self.scope().icon(), self.scope_chip_label().into())
    }

    fn search_placeholder(&self) -> SharedString {
        self.filter_placeholder(&rust_i18n::locale(), false).into()
    }

    #[cfg(test)]
    fn search_box(&self) -> Option<gpui::Entity<crate::page_filter::SearchBox>> {
        None
    }
}

/// Width of the search panel under a box `box_width` wide: its own width, or the box's when
/// that is wider.
pub(super) fn panel_width(box_width: Pixels) -> Pixels {
    box_width.max(theme::search_panel_w())
}

#[cfg(test)]
impl Explorer {
    /// The folder the subfolder search walks (`None` before the first walk), and whether the
    /// search box has focus.
    pub(crate) fn search_walk_for_test(
        &self,
        window: &Window,
        cx: &App,
    ) -> (Option<PathBuf>, bool) {
        let focused = self
            .path_bar
            .input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window);
        (
            self.search.root.as_ref().map(|(root, _)| root.clone()),
            focused,
        )
    }

    /// Whether the open filter menu's keyboard row is lit.
    pub(crate) const fn filter_menu_keys_for_test(&self) -> bool {
        self.panel.menu_keys
    }
}

/// The whole-PC index is being built with no finished one to answer from (first run, or after
/// an update changed its format): searches only see what the walk has found so far.
fn index_incomplete(cx: &App) -> bool {
    GlobalSearch::global(cx).is_some_and(|g| {
        let g = g.read(cx);
        g.preparing() || (g.enabled() && g.status.count.is_none())
    })
}

/// Index status ("this PC N items · live updates…"); `None` when off.
fn index_status_text(cx: &App) -> Option<String> {
    let global = GlobalSearch::global(cx)?;
    let global = global.read(cx);
    if !global.enabled() {
        return None;
    }
    let status = global.status;
    let text = match (status.count, status.scanning) {
        (None, None) if global.index_waits_for_manual_update() => t!("settings.index_no_snapshot"),
        (None, scanned) => t!(
            "search.index_building",
            count = format_count(scanned.unwrap_or(0))
        ),
        (Some(n), Some(_)) => t!("search.index_updating", count = format_count(n)),
        (Some(n), None) if status.live => t!("search.index_live", count = format_count(n)),
        (Some(n), None) => t!("search.index_ready", count = format_count(n)),
    };
    let mut text = text.into_owned();
    if status.waiting {
        text.push_str(&t!("search.index_waiting"));
    }
    // Network locations: total count; unreachable ones are named (results are from last time).
    let count: usize = global.net.iter().filter_map(|n| n.status.count).sum();
    // No network results yet (none added or never opened): don't write "0 network items".
    if count > 0 {
        text.push_str(" · ");
        text.push_str(&tn!("search.index_network_total", count));
        let offline = global.net.iter().filter(|n| n.offline).count();
        if offline > 0 {
            text.push_str(&t!("search.index_network_offline", count = offline));
        }
    }
    Some(text)
}

/// "This PC" index controls: the background service (`Some((installed, busy))` once known) and
/// whether a rebuild can be started (only once built: changes made while off need it).
fn index_control_state(cx: &App) -> (Option<(bool, bool)>, bool) {
    let Some(global) = GlobalSearch::global(cx) else {
        return (None, false);
    };
    let g = global.read(cx);
    if !g.enabled() {
        return (None, false);
    }
    let status = g.status;
    (
        g.service_installed
            .map(|installed| (installed, g.service_busy)),
        status.scanning.is_none() && status.count.is_some(),
    )
}

/// Controls for "this PC" in the panel: live updates (background service), rebuild index.
fn index_controls(cursor: Option<PanelItem>, cx: &mut Context<Explorer>) -> Vec<AnyElement> {
    let Some(global) = GlobalSearch::global(cx) else {
        return Vec::new();
    };
    let (service, rebuild) = index_control_state(cx);
    let status = global.read(cx).status;
    let mut out = Vec::new();
    if let Some((installed, busy)) = service {
        let tip = if busy {
            t!("search.service_busy")
        } else if !installed {
            t!("search.service_install")
        } else if status.live {
            t!("search.service_live")
        } else if status.scanning.is_some() || status.count.is_none() {
            // Rebuilding and not yet following the journal; not a disconnect.
            t!("search.service_building")
        } else {
            t!("search.service_offline")
        };
        let color = if installed && status.live {
            theme::signal()
        } else {
            theme::text_muted()
        };
        let global = global.clone();
        out.push(
            panel_icon_button(
                "scope-index-service",
                Icon::Bolt,
                color,
                tip,
                busy,
                cursor == Some(PanelItem::IndexService),
            )
            .on_click(move |_: &ClickEvent, _, cx| {
                if !busy {
                    global.update(cx, |g, cx| g.set_service(!installed, cx));
                }
            })
            .into_any_element(),
        );
    }
    if rebuild {
        let tip = if status.live {
            t!("search.index_rebuild_live")
        } else {
            t!("search.index_rebuild")
        };
        out.push(
            panel_icon_button(
                "scope-index-rebuild",
                Icon::Refresh,
                theme::text_muted(),
                tip,
                false,
                cursor == Some(PanelItem::IndexRebuild),
            )
            .on_click(move |_: &ClickEvent, _, cx| global.read(cx).rebuild())
            .into_any_element(),
        );
    }
    out
}

/// An icon button of the search panel's index row; `at`: the panel's keyboard cursor is on it
/// (the ring, as on a focused control: the panel keeps the real focus in its search box).
fn panel_icon_button(
    id: &'static str,
    icon: Icon,
    color: gpui::Rgba,
    tip: Cow<'static, str>,
    busy: bool,
    at: bool,
) -> gpui::Stateful<gpui::Div> {
    crate::components::IconButton::new(id, icon, tip.clone())
        .size(crate::components::IconButtonSize::Compact)
        .icon_color(color)
        .disabled(busy)
        .into_div()
        .when(at, |d| {
            d.aria_active_descendant().shadow(theme::focus_ring())
        })
        // A button in a row: its tooltip below it.
        .tooltip_below(tip)
}

#[cfg(test)]
mod tests {
    use super::{Move, PanelItem, Scope, step};
    use iris_core::index_query::Facet;

    #[test]
    fn panel_moves_by_row_and_column_and_leaves_at_the_edges() {
        use PanelItem::{ClearFilters, Contents, Filter};
        let rows = vec![
            Scope::ALL.map(PanelItem::Scope).to_vec(),
            vec![
                Filter(Facet::Type),
                Filter(Facet::Size),
                Filter(Facet::Date),
                ClearFilters,
            ],
            vec![Contents],
        ];
        let here = PanelItem::Scope(Scope::Here);
        let computer = PanelItem::Scope(Scope::Computer);
        assert_eq!(
            step(&rows, here, Move::Right),
            Some(PanelItem::Scope(Scope::Subfolders))
        );
        assert_eq!(
            step(&rows, here, Move::Left),
            Some(here),
            "stops at the start"
        );
        let all = PanelItem::Scope(Scope::All);
        assert_eq!(step(&rows, computer, Move::Right), Some(all));
        assert_eq!(step(&rows, all, Move::Right), Some(all), "stops at the end");
        assert_eq!(step(&rows, here, Move::End), Some(all));
        // Down keeps the column; a shorter row takes its last item.
        assert_eq!(step(&rows, computer, Move::Down), Some(Filter(Facet::Date)));
        assert_eq!(step(&rows, ClearFilters, Move::Down), Some(Contents));
        assert_eq!(step(&rows, Contents, Move::Down), Some(Contents));
        assert_eq!(step(&rows, Contents, Move::Up), Some(Filter(Facet::Type)));
        // Up from the first row, Tab past the last and Shift+Tab before the first: the box.
        assert_eq!(step(&rows, here, Move::Up), None);
        assert_eq!(step(&rows, Contents, Move::NextRow), None);
        assert_eq!(step(&rows, here, Move::PrevRow), None);
        assert_eq!(
            step(&rows, computer, Move::NextRow),
            Some(Filter(Facet::Type))
        );
        assert_eq!(
            step(&rows, Contents, Move::PrevRow),
            Some(Filter(Facet::Type))
        );
        // Gone from the rows (Clear filters after clearing): no move.
        assert_eq!(step(&rows[..1], ClearFilters, Move::Left), None);
    }
}
