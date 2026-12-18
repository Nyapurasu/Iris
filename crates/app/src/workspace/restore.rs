//! A window's start: the last session's tabs and the start location, once settings are read.

use std::path::Path;
use std::time::Instant;

use gpui::{App, Context, Entity, Window};
use iris_core::NavKind;

use super::{Startup, Tab, Workspace, saved};
use crate::explorer::{Explorer, StartClock};
use crate::settings::{Session, SessionPage, SettingsStore};

impl Workspace {
    /// Restores the last session. The first tab is already open on the first pane of `session.tabs[0]`.
    pub(super) fn restore_session(
        &mut self,
        session: &crate::settings::Session,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let session = without_settings_tab(session);
        let ids = self.restore_tabs(&session, true, window, cx);
        self.restore_shown_workspace(session.workspace.as_ref(), &ids, None);
        self.active = session.active.min(self.tabs.len() - 1);
        self.keep_pins_first();
        self.focus_active(window, cx);
        cx.notify();
    }

    /// Restores the last session's tabs before the tabs open now, which stay in front: the
    /// window was opened on a folder before the settings were read.
    pub(crate) fn restore_session_before(
        &mut self,
        session: &crate::settings::Session,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let kept = self.active_view().entity_id();
        let showing = self
            .active_view()
            .read(cx)
            .display_path()
            .map(Path::to_path_buf);
        // The folder asked for is open already: no second tab of it.
        let mut session = without_settings_tab(session).into_owned();
        // The tab open now, when it stands for a tab of the session's workspace.
        let mut kept_in_workspace = None;
        if let Some(path) = showing
            && let Some(ix) = session
                .tabs
                .iter()
                .position(|t| t.panes.len() == 1 && t.panes[0] == path)
        {
            let saved = session.tabs.remove(ix);
            if let Some(tab) = self.tabs.get_mut(self.active) {
                tab.pinned |= saved.pinned;
            }
            if let Some(shown) = session.workspace.as_mut() {
                if shown.tabs.contains(&ix) {
                    kept_in_workspace = self.tabs.get(self.active).map(|t| t.id);
                }
                shown.tabs.retain(|&t| t != ix);
                for t in &mut shown.tabs {
                    if *t > ix {
                        *t -= 1;
                    }
                }
            }
        }
        let ids = self.restore_tabs(&session, false, window, cx);
        self.restore_shown_workspace(session.workspace.as_ref(), &ids, kept_in_workspace);
        self.keep_pins_first();
        self.active = self
            .tabs
            .iter()
            .position(|t| t.panes.iter().any(|p| p.view.entity_id() == kept))
            .unwrap_or(0);
        self.focus_active(window, cx);
        cx.notify();
    }

    /// The workspace name the last session showed comes back with the tabs that came from it
    /// (#269). `ids` are the restored tabs, by session index; `kept` a tab open before that
    /// stands for one of them.
    fn restore_shown_workspace(
        &mut self,
        shown: Option<&crate::settings::SessionWorkspace>,
        ids: &[Option<u64>],
        kept: Option<u64>,
    ) {
        let Some(shown) = shown else {
            return;
        };
        let tabs: Vec<u64> = shown
            .tabs
            .iter()
            .filter_map(|&ix| ids.get(ix).copied().flatten())
            .chain(kept)
            .collect();
        if !tabs.is_empty() {
            self.saved
                .restore_shown(saved::ShownWorkspace::new(shown.name.clone(), tabs));
        }
    }

    /// Opens `session`'s tabs: from the first tab on when `reuse_first` (it is open already on
    /// the session's first folder), else as new tabs before the ones open now. Returns the id of
    /// the tab made for each of the session's tabs.
    fn restore_tabs(
        &mut self,
        session: &crate::settings::Session,
        reuse_first: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Option<u64>> {
        let mut next = 0;
        let mut ids = Vec::with_capacity(session.tabs.len());
        for (ix, saved) in session.tabs.iter().enumerate() {
            let Some(first) = saved.panes.first() else {
                ids.push(None);
                continue;
            };
            let tab_ix = if ix == 0 && reuse_first {
                0
            } else {
                let at = if reuse_first { self.tabs.len() } else { next };
                self.insert_tab(first.clone(), at, false, window, cx)
            };
            next = tab_ix + 1;
            if let Some(second) = saved.panes.get(1) {
                self.split(tab_ix, second.clone(), window, cx);
                if let Some(tab) = self.tabs.get_mut(tab_ix) {
                    tab.active_pane = saved.active_pane.min(1);
                    tab.ratio = saved.ratio.clamp(0.2, 0.8);
                }
            }
            if let Some(tab) = self.tabs.get_mut(tab_ix) {
                tab.pinned = saved.pinned;
                tab.synced = saved.synced && tab.is_split();
            }
            ids.push(self.tabs.get(tab_ix).map(|t| t.id));
            if saved.home {
                // Home over its folder, as it was left; back shows the folder.
                self.active = tab_ix;
                self.open_home_fresh(false, false, window, cx);
            }
            if saved.page == Some(SessionPage::Recycle) {
                self.active = tab_ix;
                self.show_recycle(true, window, cx);
                let view = self.active_view().clone();
                if view.update(cx, |e, _| {
                    e.enter_page(iris_core::NavPage::RecycleBin, true)
                }) {
                    self.note_navigation(view.entity_id(), cx);
                }
            }
        }
        ids
    }

    /// Settings loaded: if no path was given and the start location is the last session, switch once.
    pub(super) fn start_from_settings(
        &mut self,
        store: &Entity<SettingsStore>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.startup == Startup::Done {
            return;
        }
        let store = store.read(cx);
        if !store.loaded {
            return;
        }
        let startup = std::mem::replace(&mut self.startup, Startup::Done);
        let start = crate::update::start_location(store.settings.start_location);
        crate::update::start_handled();
        if startup == Startup::AroundAsked {
            // Opened on a folder before the settings were read: the last session comes back
            // around it, as when they are read in time (`open_explorer_window`).
            if other_explorer_windows(cx) {
                return;
            }
            if start != crate::settings::StartLocation::LastSession {
                // Only the pinned tabs come back, in front of the folder asked for.
                let pinned = store.settings.last_pinned_tabs();
                if !pinned.tabs.is_empty() {
                    self.restore_session_before(&pinned, window, cx);
                }
                return;
            }
            let others = store.settings.last_windows();
            let single_window = store.settings.single_window;
            if others.is_empty() {
                return;
            }
            let took = single_window.then_some(0);
            if single_window {
                // This window takes the one used last, with the folder in front.
                let front = &others[0];
                self.restore_session_before(&front.session, window, cx);
                if let Some(place) = front.place.clone() {
                    crate::window_place::move_to_place(window, place, cx);
                }
            }
            if others.len() > usize::from(single_window) {
                let services = self.services.clone();
                let handle = window.window_handle();
                cx.defer(move |cx| {
                    crate::app_windows::open_session_windows(cx, &services, others, took, handle);
                });
            }
            return;
        }
        // Pinned tabs come back whatever the start location is; with the last tabs they are part
        // of the session, and another open window has them already.
        let mut pinned = None;
        if start != crate::settings::StartLocation::LastSession && !other_explorer_windows(cx) {
            pinned = Some(store.settings.last_pinned_tabs()).filter(|s| !s.tabs.is_empty());
        }
        match start {
            crate::settings::StartLocation::Home => {}
            crate::settings::StartLocation::HomePage => self.open_home_as(false, true, window, cx),
            crate::settings::StartLocation::LastFolder => {
                if let Some(last) = store.last_session_folder.clone() {
                    self.active_view()
                        .update(cx, |v, cx| v.navigate(last, NavKind::New, cx));
                }
            }
            crate::settings::StartLocation::LastSession => {
                // The last tabs are already open in another window (restoring them again would
                // duplicate them): a new window starts on Home instead (#178).
                if other_explorer_windows(cx) {
                    self.open_home_as(false, true, window, cx);
                    return;
                }
                // This window takes the one used last; the others open behind it.
                let others = store.settings.last_windows();
                if others.is_empty() {
                    return;
                }
                let ix = crate::settings::SessionWindow::first_in_taskbar(&others);
                let took = Some(ix);
                let front = &others[ix];
                let Some(first) = front.first_folder().cloned() else {
                    return;
                };
                self.active_view()
                    .update(cx, |v, cx| v.navigate(first, NavKind::New, cx));
                self.restore_session(&front.session, window, cx);
                // Opened at the default place, before the settings said where it was.
                if let Some(place) = front.place.clone() {
                    crate::window_place::move_to_place(window, place, cx);
                }
                if others.len() > 1 {
                    let services = self.services.clone();
                    let handle = window.window_handle();
                    cx.defer(move |cx| {
                        crate::app_windows::open_session_windows(
                            cx, &services, others, took, handle,
                        );
                    });
                }
            }
        }
        // The start tab is in place (Home page, last folder...): the pinned tabs go in front of it
        // and it stays the active one.
        if let Some(pinned) = pinned {
            self.restore_session_before(&pinned, window, cx);
        }
    }

    /// The first window, opened on a folder before the settings were read: once they are, the last
    /// session may come back around it.
    pub(crate) fn restore_session_when_read(&mut self) {
        if self.startup == Startup::Done {
            self.startup = Startup::AroundAsked;
        }
    }

    /// The window's first frame has the folder's list if that is in by now: it was started before
    /// the window was there (`explorer/ahead.rs`). Call before the window's first frame.
    pub(crate) fn list_in_first_frame(&self, cx: &mut Context<Self>) {
        self.active_view().update(cx, Explorer::list_in_first_frame);
    }

    /// A window the resident process opened on request: time its start from `received`, when
    /// the request arrived. Call before the window's first frame.
    pub(crate) const fn time_from_request(&mut self, received: Instant) {
        self.start_clock = StartClock::Request(received);
    }

    /// The window's first frame shows the active tab's panes: the active one takes the window's
    /// start timing. A page on top (Home, Settings) means no folder's start is timed.
    pub(super) fn hand_start_clock(&self, clock: StartClock, cx: &mut Context<Self>) {
        if clock == StartClock::Untimed {
            return;
        }
        if let Some(view) = self.tabs.get(self.active).map(Tab::view) {
            view.update(cx, |pane, _| pane.time_start(clock));
        }
    }
}

/// Old versions saved Settings as a tab. If it was the window's only tab, keep its folder.
fn without_settings_tab(session: &Session) -> std::borrow::Cow<'_, Session> {
    let is_settings = |tab: &crate::settings::SessionTab| tab.page == Some(SessionPage::Settings);
    if !session.tabs.iter().any(is_settings) {
        return std::borrow::Cow::Borrowed(session);
    }
    let mut restored = session.clone();
    if !session
        .tabs
        .iter()
        .any(|tab| !is_settings(tab) && !tab.panes.is_empty())
    {
        for tab in restored.tabs.iter_mut().filter(|tab| is_settings(tab)) {
            tab.page = None;
        }
        return std::borrow::Cow::Owned(restored);
    }
    let mut kept = vec![None; session.tabs.len()];
    let mut index = 0;
    let mut original = 0;
    restored.tabs.retain(|tab| {
        let keep = !is_settings(tab);
        if keep {
            kept[original] = Some(index);
            index += 1;
        }
        original += 1;
        keep
    });
    restored.active = kept
        .iter()
        .take(session.active.saturating_add(1))
        .rev()
        .find_map(|index| *index)
        .unwrap_or_default();
    if let Some(workspace) = restored.workspace.as_mut() {
        workspace.tabs = workspace
            .tabs
            .iter()
            .filter_map(|&ix| kept.get(ix).copied().flatten())
            .collect();
    }
    std::borrow::Cow::Owned(restored)
}

/// Whether another Iris window is open besides this one. Menus open in windows of their own
/// (`popup.rs`), so not every window counts.
fn other_explorer_windows(cx: &App) -> bool {
    cx.windows()
        .iter()
        .filter(|w| w.downcast::<Workspace>().is_some())
        .count()
        > 1
}
