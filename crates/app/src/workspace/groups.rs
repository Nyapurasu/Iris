//! A workspace is a regular strip tab. Only its selected page owns live panes.
//! Background pages share immutable path/layout snapshots with the session and undo stack.
use std::sync::Arc;
use std::time::Instant;

use gpui::{App, Context, Window};

use super::{Tab, Workspace, panes::SideMotion};
use crate::saved_workspaces::{SavedWorkspace, WorkspaceStore};
use crate::settings::SessionTab;

pub(super) struct Group {
    pub(super) state: Arc<SavedWorkspace>,
    pub(super) motion: SideMotion,
}

impl Group {
    pub(super) fn new(state: Arc<SavedWorkspace>) -> Option<Box<Self>> {
        if state.active >= state.tabs.len()
            || state
                .tabs
                .iter()
                .any(|page| !(1..=2).contains(&page.panes.len()) || page.workspace.is_some())
        {
            return None;
        }
        Some(Box::new(Self {
            state,
            motion: SideMotion::default(),
        }))
    }

    // Old split tabs may have their own side tabs. Keep those paths as sibling
    // pages with the same opposite pane, never a third level of tabs.
    fn from_preset(layout: &Arc<SavedWorkspace>) -> Option<Box<Self>> {
        if layout.tabs.iter().all(|page| page.groups.is_empty())
            && let Some(group) = Self::new(Arc::clone(layout))
        {
            return Some(group);
        }
        let mut state = layout.as_ref().clone();
        state.tabs.retain(|page| !page.panes.is_empty());
        state.active = state.active.min(state.tabs.len().saturating_sub(1));
        let mut extras = Vec::new();
        for page in &mut state.tabs {
            page.panes.truncate(2);
            page.workspace = None;
            for (i, side) in std::mem::take(&mut page.groups)
                .into_iter()
                .take(page.panes.len())
                .enumerate()
            {
                for path in side.before.into_iter().chain(side.after) {
                    let mut extra = page.clone();
                    extra.panes[i] = path;
                    extra.active_pane = i;
                    extras.push(extra);
                }
            }
        }
        state.tabs.extend(extras);
        Self::new(Arc::new(state))
    }
}

impl Tab {
    pub(super) fn workspace_state(&self) -> Option<Arc<SavedWorkspace>> {
        self.workspace.as_ref().map(|g| Arc::clone(&g.state))
    }

    // The saved session normally holds exactly this Arc. Avoid walking every
    // background path on every paint, including during tab animations.
    pub(super) fn matches_workspace(&self, saved: Option<&Arc<SavedWorkspace>>) -> bool {
        match (&self.workspace, saved) {
            (None, None) => true,
            (Some(group), Some(state)) => Arc::ptr_eq(&group.state, state) || group.state == *state,
            _ => false,
        }
    }

    fn record_page(&mut self, cx: &App) {
        let Some(group) = &mut self.workspace else {
            return;
        };
        let page = &group.state.tabs[group.state.active];
        let paths: Vec<_> = self
            .panes
            .iter()
            .filter_map(|p| {
                p.view
                    .read(cx)
                    .display_path()
                    .map(std::path::Path::to_path_buf)
            })
            .collect();
        if paths.len() == self.panes.len()
            && (page.panes != paths
                || page.active_pane != self.active_pane
                || page.ratio.to_bits() != self.ratio.to_bits()
                || page.synced != self.synced)
        {
            let state = Arc::make_mut(&mut group.state);
            let page = &mut state.tabs[state.active];
            page.panes = paths;
            page.active_pane = self.active_pane;
            page.ratio = self.ratio;
            page.synced = self.synced;
        }
    }

    fn apply_page_layout(&mut self, page: &SessionTab) {
        self.active_pane = page.active_pane.min(self.panes.len() - 1);
        self.ratio = page.ratio.clamp(0.2, 0.8);
        self.synced = self.is_split() && page.synced;
    }
}

impl Workspace {
    pub(super) fn remember_workspace(&mut self, ix: usize, cx: &mut App) {
        let Some(tab) = self.tabs.get_mut(ix).filter(|t| t.workspace.is_some()) else {
            return;
        };
        tab.record_page(cx);
        if let Some(state) = tab.workspace_state() {
            WorkspaceStore::global(cx).update(cx, |store, cx| {
                store.update(|list| list.remember(state), cx);
            });
        }
    }

    /// Saving is scoped to the current group or to the ordinary tabs. Never nest presets.
    pub(super) fn workspace_selection(&self, cx: &App) -> (Vec<SessionTab>, usize) {
        let snapshot = self.session_snapshot(cx);
        let active = snapshot.active;
        let mut tabs = snapshot.tabs;
        if let Some(page) = tabs.get_mut(active)
            && let Some(group) = page.workspace.take()
        {
            let mut pages = group.tabs.clone();
            page.pinned = pages[group.active].pinned;
            pages[group.active] = page.clone();
            return (pages, group.active);
        }
        let ordinary = tabs
            .iter()
            .take(active)
            .filter(|t| t.workspace.is_none())
            .count();
        tabs.retain(|t| t.workspace.is_none());
        (tabs, ordinary)
    }

    pub(super) fn find_workspace(&self, name: &str) -> Option<usize> {
        let key = name.to_lowercase();
        self.tabs.iter().position(|t| {
            t.workspace
                .as_ref()
                .is_some_and(|g| g.state.name.to_lowercase() == key)
        })
    }

    pub(crate) fn open_saved_workspace(
        &mut self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(ix) = self.find_workspace(name) {
            self.activate(ix, window, cx);
            return;
        }
        let Some(group) = WorkspaceStore::global(cx)
            .read(cx)
            .workspaces()
            .entry(name)
            .and_then(|item| Group::from_preset(item.layout()))
        else {
            return;
        };
        let page = &group.state.tabs[group.state.active];
        let at = self.insert_tab(page.panes[0].clone(), self.tabs.len(), false, window, cx);
        if let Some(path) = page.panes.get(1) {
            let other = self.make_pane(path.clone(), None, Instant::now(), window, cx);
            self.tabs[at].panes.push(other);
        }
        let tab = &mut self.tabs[at];
        tab.apply_page_layout(page);
        tab.workspace = Some(group);
        self.tab_lifecycle.opened(tab.id, cx);
        self.activate(at, window, cx);
    }

    pub(super) fn select_workspace_page(
        &mut self,
        index: Option<usize>,
        close: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = &mut self.tabs[self.active];
        let Some(group) = &mut tab.workspace else {
            return;
        };
        let active = group.state.active;
        let count = group.state.tabs.len();
        if index.is_some_and(|i| i >= count) || (close && count == 1) {
            return;
        }
        if let Some(i) = index
            && i != active
            && close
        {
            let state = Arc::make_mut(&mut group.state);
            state.tabs.remove(i);
            state.active -= usize::from(i < active);
            group.motion.remove(i);
            group.motion.start(false);
            // The clicked close button is disappearing. Give keyboard commands
            // back to the current pane without navigating or changing sides.
            self.focus_active(window, cx);
            cx.notify();
            return;
        }
        if (!close && index == Some(active))
            || tab.panes.iter().any(|p| {
                let view = p.view.read(cx);
                view.running.count() > 0 || view.renaming.is_some()
            })
        {
            return;
        }
        if !close {
            tab.record_page(cx);
        }
        let Some(group) = &mut tab.workspace else {
            return;
        };
        let state = Arc::make_mut(&mut group.state);
        if close {
            state.tabs.remove(active);
            group.motion.remove(active);
            state.active = active.min(state.tabs.len() - 1);
        } else if let Some(i) = index {
            state.active = i;
        } else {
            state.tabs.insert(active + 1, state.tabs[active].clone());
            group.motion.insert_after(active);
            state.active += 1;
        }
        group.motion.start(index.is_none() && !close);
        let page = state.tabs[state.active].clone();
        self.show_workspace_page(&page, window, cx);
    }

    fn show_workspace_page(
        &mut self,
        page: &SessionTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.split_exit = None;
        let tab = &mut self.tabs[self.active];
        if tab.compare.take().is_some() {
            for pane in &tab.panes {
                pane.view.update(cx, |view, cx| view.set_compare(None, cx));
            }
        }
        for pane in tab.panes.drain(page.panes.len().min(tab.panes.len())..) {
            self.pages.close_owned_by(pane.view.entity_id());
        }
        for (i, path) in page.panes.iter().enumerate() {
            let owner = self.tabs[self.active]
                .panes
                .get(i)
                .map(|p| p.view.entity_id());
            if let Some(id) = owner
                && self.page_icon(id).is_none()
            {
                let slot = &mut self.tabs[self.active].panes[i];
                slot.last = None;
                slot.early = None;
                slot.view
                    .update(cx, |v, cx| v.switch_side_folder(path.clone(), cx));
            } else {
                if let Some(id) = owner {
                    self.pages.close_owned_by(id);
                }
                let next = self.make_pane(path.clone(), None, Instant::now(), window, cx);
                let panes = &mut self.tabs[self.active].panes;
                if i == panes.len() {
                    panes.push(next);
                } else {
                    panes[i] = next;
                }
            }
        }
        self.tabs[self.active].apply_page_layout(page);
        self.focus_active(window, cx);
        cx.notify();
    }
}
