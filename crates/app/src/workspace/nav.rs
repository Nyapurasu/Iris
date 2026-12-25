//! Back and forward across tabs (`core::timeline`). Each pane keeps its own folder history; the
//! timeline records the order of navigations (in any pane) and switches between tabs,
//! so back first undoes what happened in the current tab and, past its first folder, returns to
//! the tab you came from. "Within the current tab" in settings turns it off: back and forward
//! then only ever move the pane they act on.
//!
//! Alt+Left/Right, the mouse buttons and the panes' toolbar buttons all come through here when
//! the timeline is on (caught before the panes see them). So does a two-finger swipe on a
//! touchpad (#70).

use gpui::{App, Context, EntityId, Window};
use iris_core::NavKind;
use iris_core::timeline::{Step, Timeline};

use super::Workspace;
use crate::explorer::{GoBack, GoForward};
use crate::settings::{NavScope, SettingsStore};

#[derive(Default)]
pub(super) struct NavState {
    timeline: Timeline<EntityId>,
    /// The active pane when last checked, to notice switches.
    last_active: Option<EntityId>,
    /// Back or forward is switching panes itself: not a new step.
    replaying: bool,
}

/// A row of an open menu, held by a test (`Workspace::menu_row_for_test`).
#[cfg(test)]
pub(crate) struct MenuRow(pub(in crate::workspace) super::sidebar::SidebarAction);

impl Workspace {
    /// Whether back and forward follow the timeline across tabs (the default).
    pub(super) fn across_tabs(cx: &mut App) -> bool {
        SettingsStore::global(cx).read(cx).settings.nav_scope == NavScope::AcrossTabs
    }

    fn pane_of(&self, id: EntityId) -> Option<(usize, usize)> {
        self.tabs.iter().enumerate().find_map(|(t, tab)| {
            tab.panes
                .iter()
                .position(|p| p.view.entity_id() == id)
                .map(|p| (t, p))
        })
    }

    /// Records a change of the active pane as a step. Called wherever the active pane may change.
    pub(super) fn note_active(&mut self, cx: &mut Context<Self>) {
        let now = self.active_view().entity_id();
        let before = self.nav.last_active.replace(now);
        // Only a change of tab is a step: moving between the sides of a split view is not.
        if let Some(before) = before
            && before != now
            && !self.nav.replaying
            && self
                .pane_of(before)
                .is_some_and(|(tab, _)| tab != self.active)
        {
            self.nav.timeline.record_switch(before, now);
            self.sync_nav_buttons(cx);
        }
    }

    /// A navigation that `view`'s history recorded.
    pub(super) fn note_navigation(&mut self, view: EntityId, cx: &mut Context<Self>) {
        self.nav.timeline.record_nav(view);
        self.sync_nav_buttons(cx);
    }

    /// The tabs `ids` came with histories of their own (reopened, or from another window): their
    /// steps go on the timeline, or back and forward across tabs would not reach them. The side
    /// in use of the tab in front is stepped first.
    pub(super) fn note_kept_histories(&mut self, ids: &[u64], cx: &mut Context<Self>) {
        let front = self.tabs.get(self.active).map(|t| t.id);
        let mut tabs: Vec<_> = self.tabs.iter().filter(|t| ids.contains(&t.id)).collect();
        tabs.sort_by_key(|t| Some(t.id) == front);
        let mut panes = Vec::new();
        for tab in tabs {
            let mut sides: Vec<_> = tab.panes.iter().enumerate().collect();
            sides.sort_by_key(|&(side, _)| side == tab.active_pane);
            for (_, pane) in sides {
                let history = &pane.view.read(cx).history;
                panes.push((
                    pane.view.entity_id(),
                    history.depth(),
                    history.forward_depth(),
                ));
            }
        }
        self.nav.timeline.restore(&panes);
        self.sync_nav_buttons(cx);
    }

    /// `view` went back by itself (a page over it closed onto the folder it was opened from): the
    /// timeline's step for opening the page is undone with it, so Forward can redo both.
    pub(super) fn undo_nav_step(&mut self, view: EntityId, cx: &mut Context<Self>) {
        if self.nav.timeline.behind().next() == Some(&Step::Nav(view)) {
            self.nav.timeline.back();
            self.sync_nav_buttons(cx);
        }
    }

    /// Back (or forward) one step on the timeline. Steps of closed panes, and navigations the
    /// pane can no longer undo, are skipped.
    pub(super) fn step_timeline(
        &mut self,
        back: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        loop {
            let step = if back {
                self.nav.timeline.back()
            } else {
                self.nav.timeline.forward()
            };
            let Some(step) = step else {
                break;
            };
            match step {
                Step::Nav(id) => {
                    let Some((t, p)) = self.pane_of(id) else {
                        continue;
                    };
                    let view = self.tabs[t].panes[p].view.clone();
                    if !Self::pane_can(&view, back, cx) {
                        continue;
                    }
                    self.replay_activate(t, p, window, cx);
                    view.update(cx, |e, cx| {
                        if back {
                            e.go_back(&GoBack, window, cx);
                        } else {
                            e.go_forward(&GoForward, window, cx);
                        }
                    });
                    break;
                }
                Step::Switch { from, to } => {
                    let Some((t, p)) = self.pane_of(if back { from } else { to }) else {
                        continue;
                    };
                    self.replay_activate(t, p, window, cx);
                    break;
                }
            }
        }
        self.sync_nav_buttons(cx);
    }

    /// Back or forward from outside a pane (mouse buttons, swipes): follows the timeline or moves
    /// the active pane.
    pub(crate) fn go_in_history(
        &mut self,
        back: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings_open() {
            if back {
                self.close_settings(&super::settings_panel::CloseSettings, window, cx);
            }
            return;
        }
        if Self::across_tabs(cx) {
            self.step_timeline(back, window, cx);
            return;
        }
        let view = self.active_view().clone();
        view.update(cx, |e, cx| {
            if back {
                e.go_back(&GoBack, window, cx);
            } else {
                e.go_forward(&GoForward, window, cx);
            }
        });
    }

    pub(super) fn open_navigation_history(
        &mut self,
        view: &gpui::Entity<crate::explorer::Explorer>,
        position: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        let pane = view.entity_id();
        let mut items = Vec::new();
        for back in [true, false] {
            if !back {
                let explorer = view.read(cx);
                let current = explorer.page().map(iris_core::Location::Page).or_else(|| {
                    explorer
                        .display_path()
                        .map(|path| iris_core::Location::Folder(path.to_path_buf()))
                });
                let label = current.as_ref().map_or_else(
                    || rust_i18n::t!("nav.current_location").into_owned(),
                    super::sidebar::location_name,
                );
                items.push((label.into(), super::sidebar::SidebarAction::HistoryCurrent));
            }
            items.extend(self.timeline_entry(pane, back, cx));
            items.extend(
                view.read(cx)
                    .history_menu(back)
                    .into_iter()
                    .enumerate()
                    .map(|(ix, loc)| {
                        (
                            super::sidebar::location_name(&loc).into(),
                            super::sidebar::SidebarAction::HistoryJump {
                                pane,
                                back,
                                steps: ix + 1,
                                loc,
                            },
                        )
                    }),
            );
        }
        if items.len() > 1 {
            self.open_sidebar_menu(position, items, cx);
        } else {
            self.menu = None;
            cx.notify();
        }
    }

    fn timeline_entry(
        &self,
        pane: EntityId,
        back: bool,
        cx: &mut App,
    ) -> Option<(gpui::SharedString, super::sidebar::SidebarAction)> {
        if !Self::across_tabs(cx) {
            return None;
        }
        let step = self.next_step(back, cx)?;
        let (to, loc) = match step {
            Step::Nav(id) if id == pane => return None,
            Step::Nav(id) => {
                let (t, p) = self.pane_of(id)?;
                let view = self.tabs[t].panes[p].view.read(cx);
                (id, view.history_menu(back).into_iter().next()?)
            }
            Step::Switch { from, to } => {
                let id = if back { from } else { to };
                let (t, p) = self.pane_of(id)?;
                let view = self.tabs[t].panes[p].view.read(cx);
                let here = match view.page() {
                    Some(shown) => iris_core::Location::Page(shown),
                    None => iris_core::Location::Folder(view.display_path()?.to_path_buf()),
                };
                (id, here)
            }
        };
        Some((
            super::sidebar::location_name(&loc).into(),
            super::sidebar::SidebarAction::TimelineStep { back, to, loc },
        ))
    }

    /// The step back (or forward) on the timeline would take, skipping the ones it skips.
    fn next_step(&self, back: bool, cx: &App) -> Option<Step<EntityId>> {
        let usable = |step: &&Step<EntityId>| match **step {
            Step::Nav(id) => self
                .pane_of(id)
                .is_some_and(|(t, p)| Self::pane_can(&self.tabs[t].panes[p].view, back, cx)),
            Step::Switch { from, to } => self.pane_of(if back { from } else { to }).is_some(),
        };
        if back {
            self.nav.timeline.behind().find(usable).copied()
        } else {
            self.nav.timeline.ahead().find(usable).copied()
        }
    }

    /// The top row of a history menu that goes to another tab: steps back (or forward) once,
    /// if that still goes to the pane the row named.
    pub(super) fn timeline_step_to(
        &mut self,
        back: bool,
        to: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let goes_to = match self.next_step(back, cx) {
            Some(Step::Nav(id)) => Some(id),
            Some(Step::Switch { from, to }) => Some(if back { from } else { to }),
            None => None,
        };
        if goes_to == Some(to) {
            self.step_timeline(back, window, cx);
        }
    }

    /// Chose a folder in a history menu: goes there in one step. The history may have changed
    /// since the menu opened (a folder finished loading, Back with the keyboard): the folder is
    /// looked up again, and nothing happens if it is no longer on that side. The timeline's steps
    /// for the folders passed over are used up once the folder opens ([`Self::history_landed`]),
    /// so Back and Forward stay in line.
    pub(super) fn jump_in_history(
        &mut self,
        pane: EntityId,
        back: bool,
        steps: usize,
        target: &iris_core::Location,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((t, p)) = self.pane_of(pane) else {
            return;
        };
        let view = self.tabs[t].panes[p].view.clone();
        let Some(steps) = view.read(cx).history_steps_to(back, steps, target) else {
            return;
        };
        if !view.update(cx, |e, cx| e.go_to_history(back, steps, cx)) {
            return;
        }
        if (t, p) != (self.active, self.tabs[t].active_pane) {
            self.replay_activate(t, p, window, cx);
        }
        self.sync_nav_buttons(cx);
    }

    /// A pane arrived somewhere. After a jump from a history menu, the timeline's steps for the
    /// folders passed over are used up; a jump that never arrived (the folder is gone) leaves
    /// the timeline as it was. Its history menu, if open, would list stale folders: it closes.
    pub(super) fn history_landed(&mut self, pane: EntityId, kind: NavKind, cx: &mut Context<Self>) {
        if let NavKind::Jump { back, steps } = kind {
            self.nav.timeline.shift(pane, steps, back);
            self.sync_nav_buttons(cx);
        }
        if kind != NavKind::Refresh && self.menu_lists_history_of(pane) {
            self.menu = None;
            cx.notify();
        }
    }

    /// Chooses a row taken earlier with [`Self::menu_row_for_test`].
    #[cfg(test)]
    pub(crate) fn run_menu_row_for_test(
        &mut self,
        row: MenuRow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.run_sidebar_action(row.0, window, cx);
    }

    fn pane_can(view: &gpui::Entity<crate::explorer::Explorer>, back: bool, cx: &App) -> bool {
        view.read(cx).can_go(back)
    }

    fn replay_activate(&mut self, t: usize, p: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.nav.replaying = true;
        self.activate_pane(t, p, window, cx);
        self.nav.replaying = false;
    }

    /// Whether back or forward has a step it can take.
    fn can_step(&self, back: bool, cx: &App) -> bool {
        self.next_step(back, cx).is_some()
    }

    /// The panes' back and forward buttons show what the timeline can do when it is on, and the
    /// pane's own history when it is off.
    pub(super) fn sync_nav_buttons(&self, cx: &mut Context<Self>) {
        let global =
            Self::across_tabs(cx).then(|| (self.can_step(true, cx), self.can_step(false, cx)));
        let views: Vec<_> = self
            .tabs
            .iter()
            .flat_map(|t| t.panes.iter().map(|p| p.view.clone()))
            .collect();
        for view in views {
            let name = self
                .timeline_entry(view.entity_id(), true, cx)
                .map(|(label, _)| label.to_string());
            let forward = self
                .timeline_entry(view.entity_id(), false, cx)
                .map(|(label, _)| label.to_string());
            view.update(cx, |e, cx| {
                if e.global_nav != global
                    || e.back_target_name != name
                    || e.forward_target_name != forward
                {
                    e.back_target_name = name;
                    e.forward_target_name = forward;
                    e.global_nav = global;
                    cx.notify();
                }
            });
        }
    }
}
