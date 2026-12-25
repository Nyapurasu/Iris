//! A tab's side of the per-folder view memory (`folder_views.rs`).
//!
//! Rules, with "Remember view for each folder" on:
//! - Opening a folder (new tab, back/forward, path bar, sidebar, double-click) shows its remembered
//!   view, icon size and sort, or the Settings defaults when it has none. Refreshing changes nothing.
//! - Picking a view or sort records it for the folder shown. Leaving a folder records nothing.
//! - Search results neither record nor apply: they aren't a folder.
//! - Columns view is a way of browsing: moving to the parent, a subfolder or a sibling (what the
//!   columns themselves do) keeps the columns and the sort instead of switching per folder.
//! - Downloads, with no remembered view, opens by Date modified, newest first, as in File Explorer
//!   (found by its known folder, not its name). A view the user picked there always wins.
//! - New defaults in Settings reach tabs showing a folder without a remembered view; remembered
//!   folders keep theirs. "Reset folder views" puts tabs showing a remembered view back on the
//!   defaults.
//!
//! With it off, a tab keeps its own view and sort and follows the defaults until changed, as
//! before; nothing is recorded or applied.

use std::path::Path;

use gpui::{Context, Entity};
use iris_core::{NavKind, SortColumn, SortSpec};

use super::{Explorer, IconSize, ViewMode};
use crate::folder_views::{FolderView, FolderViewStore, folder_key};
use crate::shell::{KnownFolder, PlaceKind};

/// What a tab showed before a navigation applied the target's view, to put back if the target
/// can't be opened.
#[derive(Clone, Copy, Debug)]
struct Before {
    sort: SortSpec,
    view: ViewMode,
    icons: IconSize,
    group_rows: bool,
    applied: bool,
    downloads: bool,
}

/// Per-folder view bookkeeping carried by a navigation that hasn't finished yet.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct PendingView {
    before: Option<Before>,
    /// The user picked a view or sort while the folder was opening: save it once it opens.
    record: bool,
}

/// How a tab treats new defaults from Settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DefaultsPolicy {
    /// Memory off: follow only where the tab still shows the old defaults (the user didn't pick).
    FollowUnchanged,
    /// The folder has no remembered view, so it shows the defaults, whatever they become.
    Follow,
    /// The folder's own remembered view stays.
    Keep,
    /// The folder shows its own default sort (Downloads): the view follows, the sort stays.
    KeepSort,
}

/// A tab's state for the per-folder memory, and the Settings defaults it last saw. Only this
/// module reads or changes it; settings changes hand it the new defaults.
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent facts about where the current view came from"
)]
pub(super) struct State {
    /// The setting is on (and this isn't a benchmark, which must not be steered by saved views)
    enabled: bool,
    /// The current sort and view came from, or were saved to, the memory for this folder
    applied: bool,
    /// The current sort is the Downloads default (newest first): nothing remembered or picked
    downloads: bool,
    /// `FolderViewStore::resets` last seen
    resets: u64,
    /// The memory had finished loading when last seen
    loaded: bool,
    /// Last seen default sort and view. Tabs still on the old defaults follow when settings
    /// change.
    defaults: (SortSpec, ViewMode, IconSize),
    /// Last seen default `group_rows` setting.
    default_group_rows: bool,
}

impl State {
    pub(super) const fn new(
        enabled: bool,
        store: &FolderViewStore,
        defaults: (SortSpec, ViewMode, IconSize),
        default_group_rows: bool,
    ) -> Self {
        Self {
            enabled,
            applied: false,
            downloads: false,
            resets: store.resets(),
            loaded: store.loaded(),
            defaults,
            default_group_rows,
        }
    }

    /// Takes the Settings defaults `defaults`; returns the ones seen before when they differ.
    pub(super) fn new_defaults(
        &mut self,
        defaults: (SortSpec, ViewMode, IconSize),
    ) -> Option<(SortSpec, ViewMode, IconSize)> {
        (defaults != self.defaults).then(|| std::mem::replace(&mut self.defaults, defaults))
    }

    /// Takes the Settings `group_rows` default; returns the previous one when it differs.
    pub(super) fn new_group_rows(&mut self, group_rows: bool) -> Option<bool> {
        (group_rows != self.default_group_rows)
            .then(|| std::mem::replace(&mut self.default_group_rows, group_rows))
    }
}

impl Explorer {
    const fn spec_of(&self, view: FolderView) -> SortSpec {
        SortSpec {
            column: view.column,
            ascending: view.ascending,
            mixed: match view.mixed {
                Some(mixed) => mixed,
                None => self.folder_view.defaults.0.mixed,
            },
            always_first: match view.always_first {
                Some(always_first) => always_first,
                None => self.folder_view.defaults.0.always_first,
            },
            then: view.then,
            sections: None,
        }
    }

    /// A navigation to `path` is about to be sent: show the target's view, and return what the
    /// navigation needs to carry. Called before the listing is requested, because the listing is
    /// sorted with `self.sort`.
    pub(super) fn folder_view_on_navigate(
        &mut self,
        path: &Path,
        kind: NavKind,
        cx: &mut Context<Self>,
    ) -> PendingView {
        // The same target sent again (hidden files toggled while it was opening): keep what was
        // applied, and anything the user picked since.
        let target = folder_key(path);
        if let Some(pending) = self
            .pending
            .as_ref()
            .filter(|p| folder_key(&p.path) == target)
        {
            return pending.folder_view;
        }
        if kind == NavKind::Refresh {
            return PendingView::default();
        }
        // Still on the way somewhere else: what is on screen is what the earlier navigation saved
        let before = self
            .pending
            .as_ref()
            .and_then(|p| p.folder_view.before)
            .unwrap_or(Before {
                sort: self.sort,
                view: self.view_mode,
                icons: self.icons.size,
                group_rows: self.display.group_rows,
                applied: self.folder_view.applied,
                downloads: self.folder_view.downloads,
            });
        self.apply_folder_view(path, cx);
        PendingView {
            before: Some(before),
            record: false,
        }
    }

    fn apply_folder_view(&mut self, target: &Path, cx: &mut Context<Self>) {
        if !self.folder_view.enabled || self.columns_move(target) {
            return;
        }
        let inherit = crate::settings::SettingsStore::global(cx)
            .read(cx)
            .settings
            .inherit_folder_view;
        let remembered =
            FolderViewStore::global(cx).update(cx, |s, _| s.lookup_with_inherit(target, inherit));
        let (sort, view) = match remembered {
            Some(v) => (self.spec_of(v), v.view),
            None => self.unremembered_view(target),
        };
        self.folder_view.applied = remembered.is_some();
        self.folder_view.downloads = remembered.is_none() && self.is_downloads(target);
        // Only the field: the listing about to be requested comes sorted this way, and the folder
        // being left shouldn't be re-sorted for the moment it stays on screen.
        self.sort = sort;
        self.display.group_rows = remembered
            .and_then(|v| v.group_by)
            .unwrap_or(self.folder_view.default_group_rows);
        self.set_icon_size(remembered.map_or(self.folder_view.defaults.2, |v| v.icons));
        self.set_view_mode(view, cx);
    }

    /// Whether `path` is the Downloads known folder (from the places loaded off the UI thread; none
    /// until they arrive).
    fn is_downloads(&self, path: &Path) -> bool {
        let key = folder_key(path);
        self.places.iter().any(|p| {
            matches!(p.kind, PlaceKind::Folder(KnownFolder::Downloads))
                && folder_key(&p.path) == key
        })
    }

    /// The sort and view of a folder with no remembered view: the Settings defaults, except
    /// Downloads, which is newest first like in File Explorer.
    fn unremembered_view(&self, path: &Path) -> (SortSpec, ViewMode) {
        let (sort, view, _) = self.folder_view.defaults;
        if self.is_downloads(path) {
            return (
                SortSpec::by(SortColumn::Modified, false, sort.mixed)
                    .with_always_first(sort.always_first),
                view,
            );
        }
        (sort, view)
    }

    /// Columns view moving the way the columns do (to the parent, a subfolder, a folder next to
    /// this one in the parent column, or another drive from a drive root). Switching views on
    /// every such step would throw the user out of the columns, so these keep the tab's view and
    /// sort.
    fn columns_move(&self, target: &Path) -> bool {
        if self.view_mode != ViewMode::Columns {
            return false;
        }
        let Some(here) = self.display_path() else {
            return false;
        };
        let parent_key = |p: &Path| p.parent().map(folder_key);
        let (here_key, target_key) = (folder_key(here), folder_key(target));
        let (here_parent, target_parent) = (parent_key(here), parent_key(target));
        target_parent.as_ref() == Some(&here_key)
            || here_parent.as_ref() == Some(&target_key)
            || (target_parent.is_some() && target_parent == here_parent)
            // From one drive to another in the parent column's drives (#523).
            || (super::columns::is_drive_root(here) && super::columns::is_drive_root(target))
    }

    /// The navigation opened its folder.
    pub(super) fn folder_view_on_commit(&mut self, pending: PendingView, cx: &mut Context<Self>) {
        if pending.record {
            self.remember_folder_view(cx);
        }
    }

    /// The navigation failed and the tab stays where it was: put that folder's view back.
    pub(super) fn folder_view_on_fail(&mut self, pending: PendingView, cx: &mut Context<Self>) {
        if let Some(before) = pending.before {
            self.folder_view.applied = before.applied;
            self.folder_view.downloads = before.downloads;
            self.sort = before.sort;
            self.display.group_rows = before.group_rows;
            self.set_icon_size(before.icons);
            self.set_view_mode(before.view, cx);
        }
    }

    /// The user picked a view or sort: remember it for the folder shown.
    pub(super) fn remembers_children(&self, cx: &mut gpui::App) -> bool {
        let settings = &crate::settings::SettingsStore::global(cx).read(cx).settings;
        let (remember, inherit) = (settings.remember_folder_views, settings.inherit_folder_view);
        remember
            && self
                .current_path()
                .and_then(|p| FolderViewStore::global(cx).read(cx).descendants(p))
                .unwrap_or(inherit)
    }

    pub(super) fn toggle_children(&mut self, cx: &mut Context<Self>) {
        if self.search.mode || self.pending.is_some() || !self.folder_view.enabled {
            return;
        }
        let Some(path) = self.current_path().map(Path::to_owned) else {
            return;
        };
        let enabled = !self.remembers_children(cx);
        self.remember_folder_view(cx);
        FolderViewStore::global(cx).update(cx, |store, cx| {
            if let Some(mut view) = store.lookup_with_inherit(&path, false) {
                view.descendants = Some(enabled);
                store.record(&path, view, cx);
            }
        });
        cx.notify();
    }

    pub(super) fn remember_folder_view(&mut self, cx: &mut Context<Self>) {
        if !self.folder_view.enabled || self.search.mode {
            return;
        }
        // Picked while a folder is still opening: it's meant for that folder
        if let Some(pending) = self.pending.as_mut().filter(|p| p.kind != NavKind::Refresh) {
            pending.folder_view.record = true;
            return;
        }
        // Nothing opened (error page): nothing to remember it for
        let Some(path) = self.current_path().map(Path::to_path_buf) else {
            return;
        };
        self.folder_view.applied = true;
        self.folder_view.downloads = false;
        let view = FolderView {
            view: self.view_mode,
            icons: self.icons.size,
            column: self.sort.column,
            ascending: self.sort.ascending,
            then: self.sort.then,
            group_by: Some(self.display.group_rows),
            descendants: FolderViewStore::global(cx).read(cx).descendants(&path),
            mixed: Some(self.sort.mixed),
            always_first: Some(self.sort.always_first),
        };
        FolderViewStore::global(cx).update(cx, |s, cx| s.record(&path, view, cx));
    }

    /// Settings changed: follow the switch, and say how new defaults apply to this tab.
    pub(super) const fn folder_view_settings(&mut self, remember: bool) -> DefaultsPolicy {
        let enabled = remember && self.bench.is_none();
        if enabled != self.folder_view.enabled {
            self.folder_view.enabled = enabled;
            // Off: back to a view of the tab's own, nothing is "remembered" anymore
            self.folder_view.applied &= enabled;
            self.folder_view.downloads &= enabled;
        }
        match (self.folder_view.enabled, self.folder_view.applied) {
            (false, _) => DefaultsPolicy::FollowUnchanged,
            (true, false) if self.folder_view.downloads => DefaultsPolicy::KeepSort,
            (true, false) => DefaultsPolicy::Follow,
            (true, true) => DefaultsPolicy::Keep,
        }
    }

    /// The memory was reset or finished loading.
    pub(super) fn on_folder_views_changed(
        &mut self,
        store: Entity<FolderViewStore>,
        cx: &mut Context<Self>,
    ) {
        let (resets, loaded) = {
            let store = store.read(cx);
            (store.resets(), store.loaded())
        };
        if resets != self.folder_view.resets {
            self.folder_view.resets = resets;
            if self.folder_view.applied {
                self.folder_view.applied = false;
                let here = self.display_path().map(Path::to_path_buf);
                let (sort, view) = here.as_deref().map_or(
                    (self.folder_view.defaults.0, self.folder_view.defaults.1),
                    |p| self.unremembered_view(p),
                );
                self.folder_view.downloads = here.as_deref().is_some_and(|p| self.is_downloads(p));
                let default_group_rows = self.folder_view.default_group_rows;
                let group_changed = self.display.group_rows != default_group_rows;
                self.display.group_rows = default_group_rows;
                self.show_view(sort, view, self.folder_view.defaults.2, cx);
                if group_changed {
                    self.ensure_sorted(cx);
                }
            }
        }
        if loaded && !self.folder_view.loaded {
            self.folder_view.loaded = true;
            // The file arrived after this tab opened its folder: show it the way it was left,
            // unless the user already picked something here
            if self.folder_view.enabled
                && !self.folder_view.applied
                && !self.search.mode
                && let Some(path) = self.display_path().map(Path::to_path_buf)
            {
                let inherit = crate::settings::SettingsStore::global(cx)
                    .read(cx)
                    .settings
                    .inherit_folder_view;
                if let Some(view) = store.update(cx, |s, _| s.lookup_with_inherit(&path, inherit)) {
                    self.folder_view.applied = true;
                    self.folder_view.downloads = false;
                    let group_rows = view.group_by.unwrap_or(self.folder_view.default_group_rows);
                    let group_changed = self.display.group_rows != group_rows;
                    self.display.group_rows = group_rows;
                    let sort = self.spec_of(view);
                    self.show_view(sort, view.view, view.icons, cx);
                    if group_changed {
                        self.ensure_sorted(cx);
                    }
                } else {
                    self.apply_downloads_default(cx);
                }
            }
        }
    }

    /// The places (and with them the Downloads folder) arrived, maybe after this tab opened its
    /// folder.
    pub(super) fn folder_view_on_places(&mut self, cx: &mut Context<Self>) {
        // Before the memory is loaded, its own arrival decides (a remembered view wins)
        if self.folder_view.loaded {
            self.apply_downloads_default(cx);
        }
    }

    /// The tab shows Downloads with nothing remembered for it and no sort picked: newest first.
    fn apply_downloads_default(&mut self, cx: &mut Context<Self>) {
        if !self.folder_view.enabled
            || self.folder_view.applied
            || self.folder_view.downloads
            || self.search.mode
            || self.view_mode == ViewMode::Columns
        {
            return;
        }
        let Some(path) = self.display_path().map(Path::to_path_buf) else {
            return;
        };
        // A sort other than the default was picked here already
        if self.sort != self.folder_view.defaults.0 || !self.is_downloads(&path) {
            return;
        }
        self.folder_view.downloads = true;
        let sort = self.unremembered_view(&path).0;
        self.apply_sort(sort, cx);
    }

    /// Switch the folder shown to `sort`, `view` and `icons` without recording anything.
    fn show_view(
        &mut self,
        sort: SortSpec,
        view: ViewMode,
        icons: IconSize,
        cx: &mut Context<Self>,
    ) {
        if sort != self.sort {
            self.apply_sort(sort, cx);
        }
        self.set_icon_size(icons);
        self.set_view_mode(view, cx);
        cx.notify();
    }
}

#[cfg(test)]
impl Explorer {
    /// The current sort and view come from the per-folder memory.
    pub(crate) fn folder_view_applied(&self) -> bool {
        self.folder_view.applied
    }
}
