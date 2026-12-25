//! Saving a window: its tabs in the session whenever they change, beside every other open
//! window's (`session.rs`), and its place once moving or resizing settles. Restoring them is in
//! `workspace.rs` (`restore_tabs`, `start_from_settings`).

use std::path::{Path, PathBuf};

use gpui::{App, Context, Subscription, Window};

use super::{Startup, Workspace};
use crate::settings::{KeepsUnknownKeys, SettingsStore};

/// What a window saves of itself: its tabs in the session, again only when they change, and its
/// place, once moving or resizing settles.
pub(super) struct SessionSave {
    /// Last session saved to settings; only saved again when it changes.
    saved: Option<crate::settings::Session>,
    /// The order the window opened in, which keeps its place in the taskbar when the session
    /// comes back (#1730).
    number: u64,
    /// Window position is saved only after moving or resizing settles.
    _bounds: Subscription,
    bounds_task: Option<gpui::Task<()>>,
}

impl SessionSave {
    /// For a window that is opening.
    pub(super) fn new(bounds: Subscription, cx: &mut App) -> Self {
        Self {
            saved: None,
            number: crate::session::number_window(cx),
            _bounds: bounds,
            bounds_task: None,
        }
    }
}

fn criteria<'a>(
    view: &'a crate::explorer::Explorer,
    cx: &App,
) -> Option<(
    &'a str,
    crate::explorer::scope::Scope,
    Option<iris_core::SearchSort>,
)> {
    if (view.query.is_empty() && view.restored_search.is_none())
        || view.page().is_some()
        || !SettingsStore::try_global(cx)
            .is_some_and(|store| store.read(cx).settings.restore_searches)
    {
        return None;
    }
    if let Some((path, search)) = &view.restored_search
        && view.display_path() == Some(path.as_path())
        && view.query.is_empty()
    {
        return Some((&search.query, search.scope, search.sort));
    }
    (!view.query.trim().is_empty() && view.query.len() <= 4096).then_some((
        &view.query,
        view.active_scope(),
        view.search.sort,
    ))
}

impl Workspace {
    /// Whether tab `ix` should come back as the Recycle Bin.
    pub(super) fn tab_page(&self, ix: usize) -> Option<crate::settings::SessionPage> {
        use crate::settings::SessionPage;
        let here = |owner: &super::pages::Owner| self.tab_of(owner) == Some(ix);
        self.pages
            .recycle
            .as_ref()
            .filter(|p| here(&p.owner))
            .map(|_| SessionPage::Recycle)
    }

    /// Snapshot of this window's tabs for the last session. Panes without a path are skipped.
    pub(crate) fn session_snapshot(&self, cx: &App) -> crate::settings::Session {
        let mut tabs: Vec<crate::settings::SessionTab> = Vec::with_capacity(self.tabs.len());
        for (ix, tab) in self.tabs.iter().enumerate() {
            #[cfg(feature = "plugins")]
            if self.plugin_tab(tab.view().entity_id()).is_some() {
                continue;
            }
            let panes: Vec<PathBuf> = tab
                .panes
                .iter()
                .filter_map(|p| p.view.read(cx).display_path().map(Path::to_path_buf))
                .collect();
            if panes.is_empty() {
                continue;
            }
            tabs.push(crate::settings::SessionTab {
                workspace: tab.workspace_state(),
                groups: if tab.panes.iter().all(|p| p.group.empty()) {
                    Vec::new()
                } else {
                    tab.panes
                        .iter()
                        .filter(|p| p.view.read(cx).display_path().is_some())
                        .map(|p| p.group.clone())
                        .collect()
                },
                searches: if tab
                    .panes
                    .iter()
                    .any(|p| criteria(p.view.read(cx), cx).is_some())
                {
                    tab.panes
                        .iter()
                        .filter(|p| p.view.read(cx).display_path().is_some())
                        .map(|p| {
                            criteria(p.view.read(cx), cx).map(|(query, scope, sort)| {
                                crate::settings::SessionSearch {
                                    query: query.to_owned(),
                                    scope,
                                    sort,
                                }
                            })
                        })
                        .collect()
                } else {
                    Vec::new()
                },
                active_pane: tab.active_pane.min(panes.len() - 1),
                ratio: tab.ratio,
                pinned: tab.pinned,
                synced: tab.synced && panes.len() > 1,
                home: self.tab_has_home(ix),
                page: self.tab_page(ix),
                panes,
                other: serde_json::Map::new(),
            });
        }
        crate::settings::Session {
            active: self.session_active_index(tabs.len()),
            tabs,
            workspace: None,
            other: serde_json::Map::new(),
        }
    }

    /// Whether [`Self::session_snapshot`] would be `saved`, found by walking the tabs instead of
    /// building it: the window asks on every frame, and nearly always nothing changed. Mirrors
    /// the snapshot field by field; a `false` only costs building it.
    pub(super) fn session_matches(&self, saved: &crate::settings::Session, cx: &App) -> bool {
        // How many tabs the snapshot keeps (those with a path).
        let mut kept = 0;
        for (ix, tab) in self.tabs.iter().enumerate() {
            #[cfg(feature = "plugins")]
            if self.plugin_tab(tab.view().entity_id()).is_some() {
                continue;
            }
            let saved_tab = saved.tabs.get(kept);
            let groups = saved_tab.map_or(&[][..], |s| s.groups.as_slice());
            if !groups.is_empty() || tab.panes.iter().any(|p| !p.group.empty()) {
                let current = tab
                    .panes
                    .iter()
                    .filter(|p| p.view.read(cx).display_path().is_some())
                    .map(|p| &p.group);
                if !current.eq(groups.iter()) {
                    return false;
                }
            }
            let mut panes = 0;
            for (n, view) in tab
                .panes
                .iter()
                .map(|p| p.view.read(cx))
                .filter(|v| v.display_path().is_some())
                .enumerate()
            {
                let saved_search = saved_tab
                    .and_then(|t| t.searches.get(n))
                    .and_then(Option::as_ref)
                    .map(|s| (s.query.as_str(), s.scope, s.sort));
                if criteria(view, cx) != saved_search
                    || saved_tab.and_then(|t| t.panes.get(n)).map(PathBuf::as_path)
                        != view.display_path()
                {
                    return false;
                }
                panes = n + 1;
            }
            if panes == 0 {
                continue;
            }
            let Some(saved_tab) = saved_tab else {
                return false;
            };
            // Compared exactly, as the derived `PartialEq` of `SessionTab` does (the ratio too).
            let want = (
                tab.active_pane.min(panes - 1),
                tab.ratio,
                tab.pinned,
                tab.synced && panes > 1,
                self.tab_has_home(ix),
                self.tab_page(ix),
            );
            let have = (
                saved_tab.active_pane,
                saved_tab.ratio,
                saved_tab.pinned,
                saved_tab.synced,
                saved_tab.home,
                saved_tab.page,
            );
            if saved_tab.panes.len() != panes || have != want {
                return false;
            }
            if !tab.matches_workspace(saved_tab.workspace.as_ref()) {
                return false;
            }
            kept += 1;
        }
        kept == saved.tabs.len()
            && saved.active == self.session_active_index(kept)
            && saved.workspace.is_none()
    }

    fn session_active_index(&self, kept: usize) -> usize {
        #[cfg(feature = "plugins")]
        let skipped = if self.pages.plugin_tabs.is_empty() {
            0
        } else {
            self.tabs[..self.active]
                .iter()
                .filter(|tab| self.plugin_tab(tab.view().entity_id()).is_some())
                .count()
        };
        #[cfg(not(feature = "plugins"))]
        let skipped = 0;
        self.active
            .saturating_sub(skipped)
            .min(kept.saturating_sub(1))
    }

    /// Saves this window's tabs in the session whenever they change (open, close, reorder,
    /// navigate), beside every other open window's (`session.rs`). Skipped until settings are
    /// loaded and the startup switch is done, so the previous session is not overwritten.
    pub(super) fn save_session_if_changed(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.startup != Startup::Done || !SettingsStore::global(cx).read(cx).loaded {
            return;
        }
        // Nothing changed (the usual frame): no snapshot is built. A saved session is never
        // empty, so this returns only where the comparison below would.
        if let Some(saved) = &self.session.saved
            && self.session_matches(saved, cx)
        {
            // Tests run with debug assertions: they check the two agree.
            debug_assert!(
                self.session_snapshot(cx) == *saved,
                "session_matches disagrees with session_snapshot"
            );
            return;
        }
        let snapshot = self.session_snapshot(cx);
        if snapshot.tabs.is_empty() || self.session.saved.as_ref() == Some(&snapshot) {
            return;
        }
        // Where the window is, the first time; moving it saves it again (`remember_bounds`).
        let place = self.session.saved.is_none().then(|| window_place(window));
        self.session.saved = Some(snapshot.clone());
        let id = window.window_handle().window_id();
        let number = self.session.number;
        // Do not update other entities during paint; defer to the end of this cycle.
        cx.defer(move |cx| crate::session::save_tabs(id, number, snapshot, place, cx));
    }

    /// Writes window position and size to settings 400 ms after it stops changing, so a drag does
    /// not notify every view on each frame.
    pub(super) fn remember_bounds(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let place = window_place(window);
        let id = window.window_handle().window_id();
        self.session.bounds_task = Some(cx.spawn(async move |_, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(400))
                .await;
            cx.update(|cx| {
                SettingsStore::global(cx).update(cx, |s, cx| {
                    s.update(
                        |st| {
                            let mut place = place.clone();
                            place.keep_unknown_keys_of(st.window.as_ref());
                            st.window = Some(place);
                        },
                        cx,
                    );
                });
                crate::session::save_place(id, place, cx);
            });
        }));
    }
}

/// Where `window` is, in logical pixels; when maximized, the size it restores to.
fn window_place(window: &Window) -> crate::settings::WindowPlace {
    let (bounds, maximized) = match window.window_bounds() {
        gpui::WindowBounds::Windowed(b) => (b, false),
        gpui::WindowBounds::Maximized(b) | gpui::WindowBounds::Fullscreen(b) => (b, true),
    };
    crate::settings::WindowPlace {
        x: f32::from(bounds.origin.x),
        y: f32::from(bounds.origin.y),
        width: f32::from(bounds.size.width),
        height: f32::from(bounds.size.height),
        maximized,
        other: serde_json::Map::new(),
    }
}
