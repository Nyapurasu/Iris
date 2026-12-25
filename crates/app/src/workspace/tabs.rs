//! Tabs: opening, switching, closing and reopening them (Ctrl+Shift+T), pinning and reordering
//! them, and opening the folders clicked in the sidebar.

use std::path::{Path, PathBuf};
use std::time::Instant;

use gpui::{App, Context, Focusable, KeyDownEvent, Window};
use iris_core::NavKind;

use super::{CloseTab, NewTab, NewWindow, NextTab, PrevTab, ReopenClosedTab, Tab, Workspace, home};
use crate::settings::SettingsStore;

/// Closed tabs remembered for Ctrl+Shift+T.
const CLOSED_TABS_MAX: usize = 20;

/// A closed tab: folder of each pane, its index, and which pane was active.
pub(super) struct ClosedTab {
    workspace: Option<std::sync::Arc<crate::saved_workspaces::SavedWorkspace>>,
    groups: Vec<crate::settings::SideGroup>,
    paths: Vec<(PathBuf, iris_core::History)>,
    at: usize,
    active_pane: usize,
    ratio: f32,
    pinned: bool,
    synced: bool,
    /// The page the tab showed, which it comes back showing (#660).
    page: Option<ClosedPage>,
}

/// A page a closed tab was showing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ClosedPage {
    Home,
    Recycle,
}

/// Where the item at `ix` ends up after moving an item from `from` to `to`.
const fn index_after_move(ix: usize, from: usize, to: usize) -> usize {
    if ix == from {
        to
    } else if from < ix && ix <= to {
        ix - 1
    } else if to <= ix && ix < from {
        ix + 1
    } else {
        ix
    }
}

impl Workspace {
    /// A known locked drive waits in the originating pane, keeping its page and tabs intact.
    pub(super) fn unlock_before_open(
        &mut self,
        path: &Path,
        open: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> bool {
        let pane = self.active_view().clone();
        if pane.read(cx).locked_drive_label(path).is_none() {
            return false;
        }
        let workspace = cx.weak_entity();
        let source = pane.downgrade();
        let resume = Box::new(move |window: &mut Window, cx: &mut App| {
            let _ = workspace.update(cx, |workspace, cx| {
                if source
                    .upgrade()
                    .is_some_and(|source| source == *workspace.active_view())
                {
                    open(workspace, window, cx);
                }
            });
        });
        pane.update(cx, |view, cx| {
            view.intercept_bitlocker(path.to_path_buf(), resume, cx);
        });
        true
    }

    /// Inserts a new tab at `at`. Background tabs do not take focus.
    pub(crate) fn open_tab(
        &mut self,
        path: PathBuf,
        at: usize,
        activate: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let at = self.insert_tab(path, at, activate, window, cx);
        self.tab_lifecycle.opened(self.tabs[at].id, cx);
    }

    pub(super) fn open_file_search_tab(
        &mut self,
        path: PathBuf,
        query: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_tab(path, self.active + 1, true, window, cx);
        self.active_view().clone().update(cx, |view, cx| {
            if query.is_empty() {
                view.focus_address_search(window, cx);
            } else {
                view.submit_file_query(query, false, cx);
            }
        });
    }

    /// "Open in new tab" and the like: with one tab per folder (a setting, on by default), a tab
    /// already showing `path` comes forward instead of a second one opening. Asked for in the
    /// background (middle click), that tab stays where it is: a run of middle clicks isn't
    /// interrupted. Duplicate tab and New tab here always open one ([`Self::open_tab`]).
    pub(crate) fn open_folder_tab(
        &mut self,
        path: PathBuf,
        at: usize,
        activate: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = path.clone();
        if self.unlock_before_open(
            &path,
            move |this, window, cx| {
                this.open_folder_tab_ready(target, at, activate, window, cx);
            },
            cx,
        ) {
            return;
        }
        self.open_folder_tab_ready(path, at, activate, window, cx);
    }

    fn open_folder_tab_ready(
        &mut self,
        path: PathBuf,
        at: usize,
        activate: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if Self::one_tab_per_folder(cx)
            && let Some((tab, pane)) = self.tab_showing(&path, cx)
        {
            if activate {
                self.activate_pane(tab, pane, window, cx);
            } else {
                // In the background nothing would seem to happen: the tab on it flashes.
                self.flash_tab(tab, cx);
            }
            return;
        }
        self.open_tab(path, at, activate, window, cx);
    }

    /// Opens `path` in a new tab from the content of tab `opener`: it goes right after that tab,
    /// and later ones opened in the background from it go after the earlier ones, in the order
    /// they were opened. Anything not opened from a tab's content goes at the end instead.
    pub(crate) fn open_child_tab(
        &mut self,
        opener: usize,
        path: PathBuf,
        activate: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(opener_id) = self.tabs.get(opener).map(|t| t.id) else {
            return;
        };
        let target = path.clone();
        if self.unlock_before_open(
            &path,
            move |this, window, cx| {
                if let Some(opener) = this.tabs.iter().position(|tab| tab.id == opener_id) {
                    this.open_child_tab_ready(opener, opener_id, target, activate, window, cx);
                }
            },
            cx,
        ) {
            return;
        }
        self.open_child_tab_ready(opener, opener_id, path, activate, window, cx);
    }

    fn open_child_tab_ready(
        &mut self,
        opener: usize,
        opener_id: u64,
        path: PathBuf,
        activate: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let at = self.child_slot(opener, opener_id);
        let before = self.tabs.len();
        self.open_folder_tab_ready(path, at, activate, window, cx);
        if self.tabs.len() > before {
            self.opener_run = if activate {
                None
            } else {
                self.tabs
                    .get(at.clamp(self.pinned_count(), self.tabs.len() - 1))
                    .map(|t| (opener_id, t.id))
            };
        }
    }

    /// Where the next tab opened from tab `opener` goes: after the last one of its run.
    fn child_slot(&self, opener: usize, opener_id: u64) -> usize {
        if opener == self.active
            && let Some((run_opener, last)) = self.opener_run
            && run_opener == opener_id
            && let Some(last_ix) = self.tabs.iter().position(|t| t.id == last)
            && last_ix > opener
        {
            return last_ix + 1;
        }
        opener + 1
    }

    pub(super) fn flash_tab(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(id) = self.tabs.get(ix).map(|t| t.id) else {
            return;
        };
        let serial = self.tab_flash.map_or(0, |(_, s)| s.wrapping_add(1));
        self.tab_flash = Some((id, serial));
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn tab_flash_for_test(&self, ix: usize) -> Option<u32> {
        self.tab_flash(ix)
    }

    /// The flash serial of tab `ix`, if it is flashing.
    pub(super) fn tab_flash(&self, ix: usize) -> Option<u32> {
        let id = self.tabs.get(ix)?.id;
        self.tab_flash
            .filter(|&(flashing, _)| flashing == id)
            .map(|(_, serial)| serial)
    }

    pub(super) fn one_tab_per_folder(cx: &App) -> bool {
        cx.try_global::<crate::settings::GlobalSettings>()
            .is_some_and(|g| g.0.read(cx).settings.one_tab_per_folder)
    }

    /// The tab (and side of it) showing `path`, with no page over it.
    pub(crate) fn tab_showing(&self, path: &Path, cx: &App) -> Option<(usize, usize)> {
        self.tabs.iter().enumerate().find_map(|(t, tab)| {
            tab.panes
                .iter()
                .position(|pane| {
                    self.page_title(pane.view.entity_id()).is_none()
                        && pane
                            .view
                            .read(cx)
                            .display_path()
                            .is_some_and(|p| crate::explorer::same_folder(p, path))
                })
                .map(|pane| (t, pane))
        })
    }

    /// [`Self::open_tab`], returning where the tab went: new tabs never go among the pinned ones.
    pub(super) fn insert_tab(
        &mut self,
        path: PathBuf,
        at: usize,
        activate: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> usize {
        let pane = self.make_pane(path, None, Instant::now(), window, cx);
        let at = at.clamp(self.pinned_count(), self.tabs.len());
        self.tabs.insert(at, Tab::new(pane));
        if activate {
            self.activate(at, window, cx);
        } else {
            if at <= self.active {
                self.active += 1;
            }
            // Explorer::new focuses its own list; give focus back to the active tab.
            self.focus_active(window, cx);
        }
        cx.notify();
        at
    }

    /// A drag rested on the tab `id` (`spring.rs`), or ended without a drop after one did: it
    /// comes to the front. Returns the tab that was in front, if it changed.
    pub(crate) fn spring_activate(
        &mut self,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        let ix = self.tabs.iter().position(|t| t.id == id)?;
        if ix == self.active {
            return None;
        }
        let was = self.tabs.get(self.active).map(|t| t.id);
        self.activate(ix, window, cx);
        was
    }

    pub(crate) fn activate(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.narrow_sidebar_open = false;
        if ix < self.tabs.len() {
            if ix != self.active {
                self.opener_run = None;
            }
            self.active = ix;
            self.focus_active(window, cx);
            cx.notify();
        }
    }

    pub(super) fn activate_pane(
        &mut self,
        tab_ix: usize,
        pane_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tabs.get_mut(tab_ix) else {
            return;
        };
        if pane_ix < tab.panes.len() {
            tab.active_pane = pane_ix;
            self.active = tab_ix;
            self.focus_active(window, cx);
            cx.notify();
        }
    }

    /// Focuses what the active tab shows: its page (Home, the Recycle Bin) when one
    /// covers the list, otherwise the list. A hidden list can't take keys, so with the list focused
    /// under a page, shortcuts such as Ctrl+W did nothing.
    pub(super) fn focus_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.note_active(cx);
        let focus = self
            .settings_focus()
            .or_else(|| self.page_focus(cx))
            .unwrap_or_else(|| self.active_view().read(cx).focus_handle(cx));
        window.focus(&focus, cx);
    }

    /// Closes a tab (both panes in dual pane). Closing the last tab closes the window.
    pub(crate) fn close_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix >= self.tabs.len() {
            return;
        }
        if self.tabs.len() == 1 {
            // By default the last tab closes the window, like File Explorer and browsers (#98).
            // The session keeps it, Home included, for the next start. The setting can keep the
            // window and show Home instead (#253, #255).
            if SettingsStore::global(cx).read(cx).settings.last_tab
                == crate::settings::LastTabAction::Home
            {
                // Already on Home: there is nothing left to close.
                if !self.home_open() || self.tabs[ix].workspace.is_some() {
                    self.remember_closed(ix, cx);
                    self.tabs[ix].workspace = None;
                    self.open_home_fresh(false, true, window, cx);
                }
                return;
            }
            self.remember_workspace(ix, cx);
            crate::explorer::preview::close_window(window, cx);
            return;
        }
        self.remember_closed(ix, cx);
        self.animate_tab_close(ix, cx);
        // Dropping the tab stops its directory service, watchers and searches.
        self.tabs.remove(ix);
        if self.active > ix || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
        self.focus_active(window, cx);
        cx.notify();
    }

    pub(super) fn close_tab_by_id(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self.tabs.iter().position(|tab| tab.id == id) {
            self.close_tab(ix, window, cx);
        }
    }

    fn animate_tab_close(&mut self, ix: usize, cx: &mut Context<Self>) {
        if !crate::motion::enabled() {
            return;
        }
        let tab = &self.tabs[ix];
        let row = self
            .sidebar
            .read(cx)
            .props
            .tabs
            .rows
            .get(ix)
            .filter(|row| row.id == tab.id);
        let icon = row.map_or(crate::assets::Icon::Folder, |row| {
            row.glyph.page.unwrap_or(row.glyph.location_icon)
        });
        let title = row
            .and_then(|row| row.titles.get(row.active_pane))
            .cloned()
            .unwrap_or_else(|| tab.view().read(cx).tab_title());
        let horizontal = self.tabs_horizontal(cx);
        let width = horizontal
            .then(|| {
                self.tab_layout
                    .borrow()
                    .tab_bounds(tab.id)
                    .map(|bounds| bounds.size.width)
            })
            .flatten();
        let fraction = self.tab_lifecycle.open_fraction(tab.id, cx);
        let width = width
            .filter(|_| fraction > 0.)
            .map(|width| width / fraction);
        let next = self
            .tab_lifecycle
            .next_anchor(self.tabs.get(ix + 1).map(|tab| tab.id));
        self.tab_lifecycle.closed(
            super::tab_lifecycle::ClosedTabVisual {
                id: tab.id,
                title,
                icon,
                active: ix == self.active,
                width,
                split: tab.workspace.is_none() && tab.is_split(),
                rail_split: row
                    .filter(|r| !horizontal && r.is_split())
                    .cloned()
                    .map(Box::new),
                pinned: tab.pinned,
            },
            next,
            cx,
        );
    }

    /// Records a tab about to close, for Ctrl+Shift+T.
    pub(super) fn remember_closed(&mut self, ix: usize, cx: &mut App) {
        self.remember_workspace(ix, cx);
        let Some(tab) = self.tabs.get(ix) else {
            return;
        };
        #[cfg(feature = "plugins")]
        if self.plugin_tab(tab.view().entity_id()).is_some() {
            return;
        }
        let paths: Vec<_> = tab
            .panes
            .iter()
            .filter_map(|p| {
                let e = p.view.read(cx);
                Some((e.display_path()?.to_owned(), e.history.clone()))
            })
            .collect();
        if paths.is_empty() {
            return;
        }
        let page = self
            .tab_page(ix)
            .map(|_| ClosedPage::Recycle)
            .or_else(|| self.tab_has_home(ix).then_some(ClosedPage::Home));
        if self.closed.len() >= CLOSED_TABS_MAX {
            self.closed.remove(0);
        }
        self.closed.push(ClosedTab {
            workspace: tab.workspace_state(),
            groups: tab.panes.iter().map(|p| p.group.clone()).collect(),
            page,
            active_pane: tab.active_pane.min(paths.len() - 1),
            ratio: tab.ratio,
            pinned: tab.pinned,
            synced: tab.synced,
            paths,
            at: ix,
        });
    }

    /// Reopens the most recently closed tab at its old index, with both panes if it was split.
    pub(super) fn reopen_closed_tab(
        &mut self,
        _: &ReopenClosedTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(closed) = self.closed.pop() else {
            return;
        };
        // The Recycle Bin exists once: when it is open in another tab, that tab
        // comes forward instead of a second copy.
        if let Some(group) = &closed.workspace
            && let Some(ix) = self.find_workspace(&group.name)
        {
            self.activate(ix, window, cx);
            return;
        }
        let existing = match closed.page {
            Some(ClosedPage::Recycle) => self.pages.recycle.as_ref().map(|p| p.owner.clone()),
            _ => None,
        };
        if self.go_to_page(existing.as_ref(), window, cx) {
            return;
        }
        let (paths, histories): (Vec<_>, Vec<_>) = closed.paths.into_iter().unzip();
        let mut paths = paths.into_iter();
        let Some(first) = paths.next() else {
            return;
        };
        let mut at = self.insert_tab(first, closed.at, true, window, cx);
        self.tab_lifecycle.opened(self.tabs[at].id, cx);
        if closed.pinned {
            // Back among the pinned tabs, where it was.
            self.tabs[at].pinned = true;
            at = self.move_tab(at, closed.at, cx);
            self.active = at;
        }
        if let Some(second) = paths.next() {
            self.split(at, second, window, cx);
            if let Some(tab) = self.tabs.get_mut(at) {
                tab.ratio = closed.ratio;
                tab.synced = closed.synced;
            }
            self.activate_pane(at, closed.active_pane, window, cx);
        }
        self.tabs[at].workspace = closed.workspace.and_then(super::groups::Group::new);
        for (pane, group) in self.tabs[at].panes.iter_mut().zip(closed.groups) {
            pane.group = group;
        }
        let tab = &self.tabs[at];
        for (pane, history) in tab.panes.iter().zip(histories) {
            pane.view.update(cx, |e, cx| {
                e.history = history;
                cx.notify();
            });
        }
        self.note_kept_histories(&[tab.id], cx);
        // A page tab comes back as that page (#660), in its place.
        self.active = at;
        match closed.page {
            Some(ClosedPage::Home) => self.open_home_fresh(false, false, window, cx),
            Some(ClosedPage::Recycle) => {
                self.show_recycle(true, window, cx);
                let view = self.active_view().clone();
                if view.update(cx, |e, _| {
                    e.enter_page(iris_core::NavPage::RecycleBin, true)
                }) {
                    self.note_navigation(view.entity_id(), cx);
                }
            }
            None => {}
        }
    }

    /// Tab context menu "Duplicate": opens a tab on the same folder next to it.
    pub(crate) fn duplicate_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self
            .tabs
            .get(ix)
            .and_then(|t| t.view().read(cx).display_path().map(Path::to_path_buf))
        else {
            return;
        };
        self.open_tab(path, ix + 1, true, window, cx);
    }

    /// Tab context menu "Close other tabs": keeps only `keep`. Closed tabs can be restored with Ctrl+Shift+T.
    pub(crate) fn close_other_tabs(
        &mut self,
        keep: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.tabs.get(keep).map(|t| t.id) else {
            return;
        };
        self.close_unpinned_except(Some(id), window, cx);
    }

    /// Tab context menu "Close all tabs": closes every tab that isn't pinned. With nothing
    /// pinned, one tab on the home folder stays so the window doesn't close.
    pub(crate) fn close_all_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pinned_count() == 0 {
            let at = self.tabs.len();
            let at = self.insert_tab(home(), at, false, window, cx);
            let id = self.tabs[at].id;
            self.close_unpinned_except(Some(id), window, cx);
        } else {
            self.close_unpinned_except(None, window, cx);
        }
    }

    /// Tab context menu "Close tabs to the right" ("below" in the vertical list, #457): closes
    /// the tabs after `from` that aren't pinned. Closed tabs can be restored with Ctrl+Shift+T.
    pub(crate) fn close_tabs_after(
        &mut self,
        from: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(keep) = self.tabs.get(from).map(|t| t.id) else {
            return;
        };
        let doomed: Vec<u64> = self
            .tabs
            .iter()
            .skip(from + 1)
            .filter(|t| !t.pinned)
            .map(|t| t.id)
            .collect();
        self.close_tabs_by_id(&doomed, Some(keep), window, cx);
    }

    /// The tabs "Close duplicate tabs" closes (#440): those showing a folder another tab before
    /// them shows. Of the tabs on one folder the first stays; but a pinned one, and the active
    /// tab, always stay (and then the ones that are not either go). The same folder spelled
    /// differently (`C:\Work`, `c:\work\`) counts as one. A split tab, and a tab with a page
    /// over its folder, neither count nor close.
    pub(crate) fn duplicate_tabs(&self, cx: &App) -> Vec<u64> {
        let keys: Vec<Option<String>> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(ix, tab)| {
                if tab.workspace.is_some()
                    || tab.is_split()
                    || self.page_title(tab.view().entity_id()).is_some()
                    || self.tab_has_home(ix)
                {
                    return None;
                }
                tab.view().read(cx).display_path().map(iris_core::path::key)
            })
            .collect();
        let stays = |ix: usize, tab: &Tab| tab.pinned || ix == self.active;
        let mut held: std::collections::HashSet<&str> = std::collections::HashSet::new();
        for (ix, tab) in self.tabs.iter().enumerate() {
            if let Some(key) = &keys[ix]
                && stays(ix, tab)
            {
                held.insert(key);
            }
        }
        let mut doomed = Vec::new();
        for (ix, tab) in self.tabs.iter().enumerate() {
            let Some(key) = &keys[ix] else {
                continue;
            };
            if stays(ix, tab) {
                continue;
            }
            if held.contains(key.as_str()) || !held.insert(key) {
                doomed.push(tab.id);
            }
        }
        doomed
    }

    /// Tab context menu "Close duplicate tabs" (#440).
    pub(crate) fn close_duplicate_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let doomed = self.duplicate_tabs(cx);
        self.close_tabs_by_id(&doomed, None, window, cx);
    }

    /// Closes every unpinned tab except the one with id `keep`. They can be restored with
    /// Ctrl+Shift+T. The active tab stays active if it's still open, else the kept one is.
    fn close_unpinned_except(
        &mut self,
        keep: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let doomed: Vec<_> = self
            .tabs
            .iter()
            .filter(|tab| !tab.pinned && Some(tab.id) != keep)
            .map(|tab| tab.id)
            .collect();
        self.close_tabs_by_id(&doomed, keep, window, cx);
    }

    fn close_tabs_by_id(
        &mut self,
        doomed: &[u64],
        keep: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let doomed: std::collections::HashSet<_> = doomed.iter().copied().collect();
        let active_id = self.tabs[self.active].id;
        // Close from the back so indices stay valid; the first closed is restored last.
        for ix in (0..self.tabs.len()).rev() {
            let tab = &self.tabs[ix];
            if doomed.contains(&tab.id) {
                self.remember_closed(ix, cx);
                self.animate_tab_close(ix, cx);
                self.tabs.remove(ix);
            }
        }
        self.active = self
            .tabs
            .iter()
            .position(|t| t.id == active_id)
            .or_else(|| self.tabs.iter().position(|t| Some(t.id) == keep))
            .unwrap_or(0);
        self.focus_active(window, cx);
        cx.notify();
    }

    /// How many tabs are pinned (they are the first ones).
    pub(super) fn pinned_count(&self) -> usize {
        self.tabs.iter().take_while(|t| t.pinned).count()
    }

    /// Records a smooth horizontal width transition when a tab's pinned state changes.
    pub(super) fn animate_tab_pin(&mut self, id: u64, cx: &App) {
        if !self.tabs_horizontal(cx) {
            return;
        }
        let from = self
            .tab_layout
            .borrow()
            .tab_bounds(id)
            .map(|bounds| bounds.size.width);
        self.tab_lifecycle.pin_toggled(id, from, cx);
    }

    /// Pins or unpins a tab. Pinning moves it to the end of the pinned tabs, unpinning to just
    /// after them.
    pub(crate) fn toggle_pin(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get_mut(ix) else {
            return;
        };
        let id = tab.id;
        tab.pinned = !tab.pinned;
        // The flag is already flipped: the count now includes (or leaves out) this tab.
        let pinned = self.tabs.iter().filter(|t| t.pinned).count();
        let to = if self.tabs[ix].pinned {
            pinned - 1
        } else {
            pinned
        };
        self.animate_tab_pin(id, cx);
        self.move_tab(ix, to, cx);
        self.sync_locks(cx);
        cx.notify();
    }

    /// Pinned tabs keep their folder: their panes send moves elsewhere to a new tab. Run on
    /// pinning and before every paint (sessions, workspaces and Ctrl+Shift+T bring pins back).
    pub(super) fn sync_locks(&self, cx: &mut Context<Self>) {
        for tab in &self.tabs {
            for pane in &tab.panes {
                if pane.view.read(cx).locked != tab.pinned {
                    pane.view.update(cx, |e, cx| {
                        e.locked = tab.pinned;
                        cx.notify();
                    });
                }
            }
        }
    }

    /// Restores the rule that pinned tabs come first (after loading a session or a workspace
    /// that broke it, e.g. a hand-edited file). Keeps the active tab active.
    pub(super) fn keep_pins_first(&mut self) {
        let active_id = self.tabs.get(self.active).map(|t| t.id);
        self.tabs.sort_by_key(|t| !t.pinned);
        self.active = self
            .tabs
            .iter()
            .position(|t| Some(t.id) == active_id)
            .unwrap_or(0);
    }

    /// Opens a new tab on the current folder without going through Ctrl+T.
    pub(super) fn new_tab(&mut self, _: &NewTab, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.current_dir(cx);
        let at = self.tabs.len();
        self.open_tab(path, at, true, window, cx);
    }

    /// Ctrl+N follows the configured start location, just like a launch without a folder.
    #[expect(
        clippy::unused_self,
        reason = "GPUI listener requires the workspace receiver"
    )]
    pub(super) fn new_window(&mut self, _: &NewWindow, _: &mut Window, _: &mut Context<Self>) {
        crate::instance::open_new_window(None);
    }

    pub(super) fn current_dir(&self, cx: &App) -> PathBuf {
        self.active_view()
            .read(cx)
            .display_path()
            .map_or_else(home, Path::to_path_buf)
    }

    /// Ctrl+W: in split view closes only the active side, the other staying on as the tab's
    /// one pane; otherwise closes the tab.
    pub(super) fn close_active(
        &mut self,
        _: &CloseTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = &self.tabs[self.active];
        if tab.workspace.is_some() {
            self.close_tab(self.active, window, cx);
        } else if tab.panes[tab.active_pane].group.empty() {
            self.close_side(self.active, window, cx);
        } else {
            self.side_select(tab.active_pane, None, true, window, cx);
        }
    }

    /// Closes the active side of a split tab (Ctrl+Shift+T brings it back as a tab of its own),
    /// or the tab itself when it isn't split.
    pub(crate) fn close_side(
        &mut self,
        tab_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tabs.get(tab_ix) else {
            return;
        };
        if !tab.is_split() {
            self.close_tab(tab_ix, window, cx);
            return;
        }
        let side = tab.active_pane.min(1);
        self.close_pane(tab_ix, side, window, cx);
    }

    fn split_tab_exit(
        &self,
        tab_ix: usize,
        side: usize,
        cx: &App,
    ) -> super::tab_lifecycle::SplitExit {
        let tab = &self.tabs[tab_ix];
        let id = tab.id;
        let row = self
            .sidebar
            .read(cx)
            .props
            .tabs
            .rows
            .get(tab_ix)
            .filter(|row| row.id == id && row.is_split());
        let title = row.map_or_else(
            || tab.panes[side].view.read(cx).tab_title(),
            |row| row.titles[side].clone(),
        );
        let glyph = row.map(|row| row.pane_glyph(side).clone());
        super::tab_lifecycle::SplitExit { side, title, glyph }
    }

    /// Closes side `side` of split tab `tab_ix`, remembered for Ctrl+Shift+T, which brings it
    /// back as a tab of its own. The other side is left as the tab's only pane.
    pub(super) fn close_pane(
        &mut self,
        tab_ix: usize,
        side: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tabs.get(tab_ix).filter(|t| t.is_split()) else {
            return;
        };
        let side = side.min(1);
        let is_active_tab = tab_ix == self.active;
        let id = tab.id;
        let horizontal = self.tabs_horizontal(cx);
        let start_ratio = if side == 0 { tab.ratio } else { 1. - tab.ratio };
        let closing_id = tab.panes[side].view.entity_id();
        let exit = self.split_tab_exit(tab_ix, side, cx);
        self.tab_lifecycle.split_changed(id, Some(exit), cx);
        let is_archive = self.archive_tab(closing_id).is_some();
        let caption_bar_width = if side == 0 {
            self.split_caption.left_bar.get()
        } else {
            self.split_caption.right_bar.get()
        };
        let caption_half = (self.split_caption.total.get() - gpui::px(1.)).max(gpui::px(0.)) / 2.;
        if let Some(path) = self.tabs[tab_ix].panes[side]
            .view
            .read(cx)
            .display_path()
            .map(Path::to_path_buf)
        {
            if self.closed.len() >= CLOSED_TABS_MAX {
                self.closed.remove(0);
            }
            // Reopens next to the tab, on the side it was on.
            self.closed.push(ClosedTab {
                workspace: None,
                groups: vec![self.tabs[tab_ix].panes[side].group.clone()],
                paths: vec![(
                    path,
                    self.tabs[tab_ix].panes[side].view.read(cx).history.clone(),
                )],
                at: tab_ix + side,
                active_pane: 0,
                ratio: 0.5,
                pinned: false,
                synced: false,
                page: None,
            });
        }
        let tab = &mut self.tabs[tab_ix];
        // Dropping the pane stops its directory service, watchers and searches.
        let closed = tab.panes.remove(side);
        tab.active_pane = 0;
        tab.synced = false;
        if tab.compare.take().is_some() {
            for pane in [&tab.panes[0], &closed] {
                pane.view.update(cx, |e, cx| e.set_compare(None, cx));
            }
        }
        self.pages.close_owned_by(closed.view.entity_id());
        let super::Pane {
            view: closed_view,
            _subscriptions: subscriptions,
            ..
        } = closed;
        drop(subscriptions);
        if crate::motion::enabled() && is_active_tab {
            let ghost_view = (!is_archive).then(|| {
                closed_view.update(cx, crate::explorer::Explorer::prepare_split_exit);
                closed_view
            });
            self.split_exit_serial += 1;
            let serial = self.split_exit_serial;
            self.split_exit = Some(super::SplitExitTransition {
                serial,
                tab_id: id,
                side,
                horizontal,
                start_ratio,
                caption_bar_width,
                caption_half,
                view: ghost_view,
                started: cx.background_executor().now(),
            });
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(super::SPLIT_EXIT + std::time::Duration::from_millis(40))
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if this
                        .split_exit
                        .as_ref()
                        .is_some_and(|exit| exit.serial == serial)
                    {
                        this.split_exit = None;
                        cx.notify();
                    }
                });
            })
            .detach();
        } else {
            self.split_exit = None;
        }
        self.active = tab_ix;
        self.focus_active(window, cx);
        cx.notify();
    }

    pub(super) fn next_tab(&mut self, _: &NextTab, window: &mut Window, cx: &mut Context<Self>) {
        let ix = (self.active + 1) % self.tabs.len();
        self.activate(ix, window, cx);
    }

    pub(super) fn prev_tab(&mut self, _: &PrevTab, window: &mut Window, cx: &mut Context<Self>) {
        let ix = (self.active + self.tabs.len() - 1) % self.tabs.len();
        self.activate(ix, window, cx);
    }

    /// Ctrl+1..8 switches to tab N, Ctrl+9 to the last tab, as in browsers.
    pub(super) fn on_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ks = &event.keystroke;
        if !ks.modifiers.control || ks.modifiers.alt || ks.modifiers.shift {
            return;
        }
        let Ok(n) = ks.key.parse::<usize>() else {
            return;
        };
        let ix = match n {
            1..=8 => n - 1,
            9 => self.tabs.len() - 1,
            _ => return,
        };
        self.activate(ix, window, cx);
        cx.stop_propagation();
    }

    pub(super) fn navigate_active(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = path.clone();
        if self.unlock_before_open(
            &path,
            move |this, window, cx| {
                this.navigate_active_ready(target, window, cx);
            },
            cx,
        ) {
            return;
        }
        self.navigate_active_ready(path, window, cx);
    }

    fn navigate_active_ready(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A pinned tab keeps what it shows, a page over it included: another folder opens beside it.
        if self.active_pinned_elsewhere(&path, cx) {
            self.open_child_tab(self.active, path, true, window, cx);
            return;
        }
        // A page over the tab gives way, even when the folder clicked is the one under it (#98);
        // the tab stays.
        self.drop_shown_page();
        let view = self.active_view().clone();
        view.update(cx, |e, cx| e.navigate(path, NavKind::New, cx));
        self.focus_active(window, cx);
    }

    /// The active tab is pinned and `path` isn't its folder (a pinned tab whose folder failed to
    /// open can go elsewhere in place, see
    /// [`Explorer::keeps_folder`](crate::explorer::Explorer::keeps_folder)).
    pub(super) fn active_pinned_elsewhere(&self, path: &Path, cx: &App) -> bool {
        self.active_keeps_folder(cx)
            && self
                .active_view()
                .read(cx)
                .display_path()
                .is_none_or(|here| !crate::explorer::same_folder(here, path))
    }

    /// The active side of the active tab keeps its folder (a pinned tab): any other place,
    /// Home too (#1558), opens in a new tab.
    pub(super) fn active_keeps_folder(&self, cx: &App) -> bool {
        let view = self.active_view().read(cx);
        self.tabs[self.active].pinned && (!view.locked || view.keeps_folder())
    }

    pub(super) fn launch_favorite(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !SettingsStore::global(cx)
            .read(cx)
            .settings
            .program_favorite(path, &self.active_view().read(cx).places)
        {
            return false;
        }
        self.run_sidebar_action(
            super::sidebar::SidebarAction::OpenFile(path.to_path_buf()),
            window,
            cx,
        );
        true
    }

    /// Middle click on a folder in the sidebar: a new tab in the background, in front with Ctrl
    /// (#591).
    pub(super) fn open_middle_clicked(
        &mut self,
        path: PathBuf,
        modifiers: gpui::Modifiers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.launch_favorite(&path, window, cx) {
            return;
        }

        let at = self.tabs.len();
        self.open_folder_tab(path, at, modifiers.control, window, cx);
    }

    /// A click on a folder in the sidebar: opens it here, or with Ctrl in a new tab, in the
    /// background or with Shift too in front, as a link in a browser (#291).
    pub(super) fn open_clicked(
        &mut self,
        path: PathBuf,
        modifiers: gpui::Modifiers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.launch_favorite(&path, window, cx) {
            return;
        }

        if modifiers.control {
            let at = self.tabs.len();
            self.open_folder_tab(path, at, modifiers.shift, window, cx);
        } else {
            self.navigate_active(path, window, cx);
        }
    }

    /// Where tab `from` may go when asked to move to `to`: pinned tabs stay among the pinned
    /// ones and the others below them.
    pub(super) fn clamp_move(&self, from: usize, to: usize) -> usize {
        let pinned = self.tabs.iter().filter(|t| t.pinned).count();
        let to = to.min(self.tabs.len().saturating_sub(1));
        if self.tabs.get(from).is_some_and(|t| t.pinned) {
            to.min(pinned.saturating_sub(1))
        } else {
            to.max(pinned)
        }
    }

    /// Moves tab `from` to position `to` (after it when dragging down, before it when dragging up),
    /// kept on its side of the pinned tabs. Returns where it went. The active tab stays the same
    /// tab regardless of reordering.
    pub(super) fn move_tab(&mut self, from: usize, to: usize, cx: &mut Context<Self>) -> usize {
        if from >= self.tabs.len() {
            return from;
        }
        let to = self.clamp_move(from, to);
        if from == to {
            return from;
        }
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.active = index_after_move(self.active, from, to);
        cx.notify();
        to
    }
}

#[cfg(test)]
mod tab_order_tests {
    use super::index_after_move;

    // Check against an actual move: every item's computed index must match.
    #[test]
    fn indices_follow_the_moved_tab() {
        for len in 1..6 {
            for from in 0..len {
                for to in 0..len {
                    let mut order: Vec<usize> = (0..len).collect();
                    let moved = order.remove(from);
                    order.insert(to, moved);
                    for ix in 0..len {
                        assert_eq!(
                            order[index_after_move(ix, from, to)],
                            ix,
                            "len {len} from {from} to {to} ix {ix}"
                        );
                    }
                }
            }
        }
    }
}
