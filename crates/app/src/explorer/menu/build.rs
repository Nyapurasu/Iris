//! Opening a menu and what it holds: the menu of the items or the folder, as set in Settings ›
//! Context menu, and the path bar's, the column header's and the drop menu.

use std::path::PathBuf;
use std::time::Duration;

use gpui::{Context, MouseDownEvent, Pixels, Point, Window, point};
use iris_core::archive::{archive_kind, folder_name_for};
use rust_i18n::t;

use super::access::{Cues, add_rows, own_access};
use super::archive::{is_archive, zip_stem_for_targets};
use super::{
    ContextMenu, EarlyMenu, Label, MenuCommand, MenuEntry, MenuItem, OpenContextMenu, OpenWithApp,
    ShellMenuEvent, action, checked_item, decorate, glyph_for, item, item_if, lab, lab_with,
    open_with_list, placeholder,
};
use crate::assets::Icon;
use crate::explorer::drop_policy::{Choice, Offers, Transfer};
use crate::explorer::{Explorer, PendingDrop, ViewMode};
use crate::settings::SettingsStore;
#[cfg(feature = "plugins")]
use {
    super::text_row,
    crate::plugins::context_menu::{self, Surface},
    gpui::App,
    std::path::Path,
};

/// An early menu older than this isn't shown: the press was let go somewhere unheard of.
const EARLY_MENU_FOR: Duration = Duration::from_secs(3);

impl Explorer {
    pub(in crate::explorer) fn open_toolbar_actions(
        &mut self,
        position: Point<Pixels>,
        commands: Vec<(MenuCommand, bool)>,
        include_folded_tools: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let targets = self.menu_targets();
        let mut entries = commands
            .into_iter()
            .map(|(command, enabled)| {
                let label = super::super::view::toolbar_action_label(command);
                if command == MenuCommand::ToggleCompare && enabled {
                    return checked_item(
                        lab("compare", label),
                        Some("Ctrl+Shift+D"),
                        command,
                        self.pane.comparing,
                    );
                }
                MenuEntry::Item(action(label, command, enabled))
            })
            .collect::<Vec<_>>();
        if include_folded_tools && (self.row_fold.sort || self.row_fold.sync) {
            if !entries.is_empty() {
                entries.push(MenuEntry::Separator);
            }
            if self.row_fold.sort {
                entries.push(self.sort_submenu());
            }
            if self.row_fold.sync {
                let sync = checked_item(
                    lab("sync", t!("compare.sync_tip")),
                    Some("Ctrl+Shift+S"),
                    MenuCommand::ToggleSync,
                    self.pane.synced,
                );
                add_rows(&mut entries, vec![sync]);
            }
        }
        decorate(&mut entries);
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        self.release_shell_menu();
        self.show_menu(
            ContextMenu::new(position, entries, focus, targets),
            window,
            cx,
        );
    }

    pub(in crate::explorer) fn open_group_header_menu(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use MenuCommand as C;
        let mut entries = vec![
            item(
                t!("menu.expand_all_groups").into_owned(),
                None,
                C::ExpandAllGroups,
            ),
            item(
                t!("menu.collapse_all_groups").into_owned(),
                None,
                C::CollapseAllGroups,
            ),
        ];
        decorate(&mut entries);
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        self.release_shell_menu();
        self.show_menu(
            ContextMenu::new(position, entries, focus, Vec::new()),
            window,
            cx,
        );
    }

    /// Right-click on an item: if it isn't selected, select only it (like Explorer), then open the
    /// menu.
    pub(crate) fn on_row_right_down(
        &mut self,
        ix: usize,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        if self.renaming.is_some() {
            return;
        }
        window.focus(&self.list_focus, cx);
        if self.search.mode {
            self.search_right_press(ix);
        } else if let Some(view) = self.view()
            && let Some(entry) = view.get(ix)
        {
            if !self.selection.contains(&entry.name) {
                self.selection.select_only(&view, ix);
            }
            self.cursor = Some(ix);
        }
        let settings = &SettingsStore::global(cx).read(cx).settings;
        if settings.mouse_gestures
            && settings.mouse_gestures_on_items
            && !self.gesture_input_blocked(window, cx)
        {
            self.begin_mouse_gesture(event.position);
            if !self.search.mode {
                self.make_early_menu(event.modifiers.shift, cx);
            }
            return;
        }
        // The menu opens on release (`right_press_released`), so the press can still become a
        // right-button drag. It is made now, so what it reads from Windows is under way (#278).
        self.note_right_press(event.position, cx);
        if !self.search.mode {
            self.make_early_menu(event.modifiers.shift, cx);
        }
    }

    /// Right-click on empty space: clear the selection and either start a mouse gesture (when
    /// enabled, opening the folder menu on release if the pointer didn't slide) or open the menu
    /// immediately.
    pub(crate) fn on_list_right_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.renaming.is_some() || (self.model.is_none() && self.archive_location.is_none()) {
            return;
        }
        if !self.search.mode {
            self.selection.clear();
        }
        let gestures_on = SettingsStore::global(cx).read(cx).settings.mouse_gestures;
        if gestures_on && !self.gesture_input_blocked(window, cx) {
            window.focus(&self.list_focus, cx);
            self.begin_mouse_gesture(event.position);
            window.prevent_default();
            return;
        }
        if !gestures_on && self.begin_right_marquee(event, cx) {
            window.focus(&self.list_focus, cx);
            window.prevent_default();
            return;
        }
        self.open_context_menu(event.position, window, cx);
        // The list is focusable. Without this GPUI hands focus back to the list afterwards and the
        // menu
        // never sees Esc or arrow keys.
        window.prevent_default();
    }

    /// Shift+F10: opens the menu from the keyboard, a third of the way down the list.
    pub(in crate::explorer) fn open_context_menu_action(
        &mut self,
        _: &OpenContextMenu,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let size = window.viewport_size();
        self.open_context_menu_with_shift(
            point(size.width / 2., size.height / 3.),
            false,
            window,
            cx,
        );
        // Opened from the keyboard: the access keys are underlined from the start.
        if let Some(menu) = self.context_menu.open.as_mut() {
            menu.cues = Cues::opened(true, menu.cues.shown());
        }
    }

    pub(in crate::explorer) fn open_extended_context_menu_action(
        &mut self,
        _: &super::OpenExtendedContextMenu,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let size = window.viewport_size();
        self.open_context_menu_with_shift(
            point(size.width / 2., size.height / 3.),
            true,
            window,
            cx,
        );
        if let Some(menu) = self.context_menu.open.as_mut() {
            menu.cues = Cues::opened(true, menu.cues.shown());
        }
    }

    /// For targets in cloud folders like OneDrive: whether all are "Always keep on this device".
    /// `None` if any isn't in a cloud folder, for search results, or on a Windows without the
    /// Cloud Files API (`cldapi.dll`).
    pub(super) fn cloud_state(&self, targets: &[(PathBuf, bool)]) -> Option<bool> {
        if self.search.mode
            || targets.is_empty()
            || !crate::platform::sys::cloud_files_available()
            || !targets.iter().all(|(p, _)| self.in_cloud(p))
        {
            return None;
        }
        let view = self.view()?;
        Some(
            view.iter()
                .filter(|e| self.selection.contains(&e.name))
                .all(iris_core::Entry::is_cloud_pinned),
        )
    }

    pub(in crate::explorer) fn menu_targets(&self) -> Vec<(PathBuf, bool)> {
        if self.search.mode {
            return self.selected_hit_items();
        }
        let (Some(model), Some(view)) = (self.model.as_ref(), self.view()) else {
            return Vec::new();
        };
        view.iter()
            .filter(|e| self.selection.contains(&e.name))
            .map(|e| (model.path.join(&*e.name), e.is_dir_like()))
            .collect()
    }

    pub(crate) fn open_context_menu(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_context_menu_with_shift(position, window.modifiers().shift, window, cx);
    }

    fn open_context_menu_with_shift(
        &mut self,
        position: Point<Pixels>,
        extended: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let targets = self.menu_targets();
        let (mut menu, early_events) = match self.context_menu.early.take() {
            Some(early)
                if early.menu.targets == targets
                    && early.menu.extended == extended
                    && early.made.elapsed() < EARLY_MENU_FOR =>
            {
                (early.menu, early.events)
            }
            other => {
                if let Some(early) = other {
                    self.drop_early_menu(early);
                }
                (self.make_context_menu(position, extended, cx), Vec::new())
            }
        };
        menu.position = position;
        window.focus(&menu.focus, cx);
        self.release_shell_menu();
        self.show_menu(menu, window, cx);
        // What came back while the button was down.
        for event in early_events {
            self.handle_shell_menu_event(event, cx);
        }
    }

    /// A right press on items: makes their menu now, reading the Windows menu while the button
    /// is down, to show on release (`open_context_menu`). Replaces one made before.
    pub(super) fn make_early_menu(&mut self, shift: bool, cx: &mut Context<Self>) {
        if let Some(early) = self.context_menu.early.take() {
            self.drop_early_menu(early);
        }
        if self.archive_location.is_some() || !self.services.shell.shell_menu_prefetch() {
            return;
        }
        let menu = self.make_context_menu(Point::default(), shift, cx);
        if menu.shell_request.is_some() {
            self.context_menu.early = Some(EarlyMenu {
                menu,
                events: Vec::new(),
                made: std::time::Instant::now(),
            });
        }
    }

    /// The right press became a drag, or went away: its early menu isn't shown, and the Windows
    /// menus read for it are let go.
    pub(in crate::explorer) fn cancel_early_menu(&mut self) {
        if let Some(early) = self.context_menu.early.take() {
            self.drop_early_menu(early);
        }
    }

    fn drop_early_menu(&self, early: EarlyMenu) {
        let shell = &self.services.shell;
        for event in early.events {
            match event {
                ShellMenuEvent::Whole {
                    result: Ok(menu), ..
                }
                | ShellMenuEvent::Part {
                    result: Ok((menu, _)),
                    ..
                }
                | ShellMenuEvent::Packaged {
                    result: Ok((menu, _)),
                    ..
                } => shell.release_shell_menu(menu.session),
                _ => {}
            }
        }
    }

    /// What comes back for an early menu (`make_early_menu`) waits for it to show.
    pub(super) fn keep_for_early_menu(&mut self, event: ShellMenuEvent) -> Option<ShellMenuEvent> {
        match self.context_menu.early.as_mut() {
            Some(early) if early.wants(&event) => {
                early.events.push(event);
                None
            }
            _ => Some(event),
        }
    }

    /// The menu for the selected items (or the folder background), with its Windows menu and
    /// pinned commands' sources asked for.
    pub(in crate::explorer) fn open_draft_context_menu(
        &mut self,
        hit: super::super::search_draft::DraftHit,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let extended = window.modifiers().shift;
        self.cancel_early_menu();
        self.release_shell_menu();
        let menu = self.context_menu_for(
            position,
            extended,
            vec![(hit.path, hit.entry.is_dir_like())],
            true,
            cx,
        );
        window.focus(&menu.focus, cx);
        self.show_menu(menu, window, cx);
    }

    pub(in crate::explorer) fn open_column_menu(
        &mut self,
        path: PathBuf,
        folder: bool,
        event: &gpui::MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.archive_location.is_some() || iris_core::remote::is_remote(&path) {
            return;
        }
        self.cancel_early_menu();
        self.release_shell_menu();
        let menu = self.context_menu_for(
            event.position,
            event.modifiers.shift,
            vec![(path, folder)],
            true,
            cx,
        );
        window.focus(&menu.focus, cx);
        self.show_menu(menu, window, cx);
        cx.stop_propagation();
    }

    fn make_context_menu(
        &mut self,
        position: Point<Pixels>,
        extended: bool,
        cx: &mut Context<Self>,
    ) -> ContextMenu {
        if let Some(entries) = self.archive_context_entries(cx) {
            return ContextMenu::new(position, entries, cx.focus_handle(), Vec::new());
        }
        self.context_menu_for(position, extended, self.menu_targets(), false, cx)
    }

    #[expect(
        clippy::too_many_lines,
        reason = "assembles the file context menu in display order"
    )]
    fn context_menu_for(
        &mut self,
        position: Point<Pixels>,
        extended: bool,
        targets: Vec<(PathBuf, bool)>,
        direct_targets: bool,
        cx: &mut Context<Self>,
    ) -> ContextMenu {
        let pinned = {
            let store = SettingsStore::global(cx);
            let settings = &store.read(cx).settings;
            match targets.first() {
                Some((path, _)) => settings.is_pinned(path, &self.places),
                None => self
                    .current_path()
                    .is_some_and(|p| settings.is_pinned(p, &self.places)),
            }
        };
        // Background menu: "Undo <operation>" names the operation it would undo.
        let undo = crate::explorer::UndoHistory::last(cx)
            .map(|e| t!("menu.undo_op", op = t!(e.verb)).into_owned());
        let redo = crate::explorer::RedoStack::last(cx)
            .map(|e| t!("menu.redo_op", op = t!(e.verb)).into_owned());
        let (hidden, order) = {
            let settings = &SettingsStore::global(cx).read(cx).settings;
            (
                settings.menu_hidden.clone(),
                crate::menu_order::ranks(&settings.menu_order),
            )
        };
        let apps = open_with_list(&SettingsStore::global(cx).read(cx).settings);
        let cloud = (!direct_targets)
            .then(|| self.cloud_state(&targets))
            .flatten();
        // A single folder can be added to or removed from whole-PC search (network: add, local:
        // exclude).
        let net_search = match targets.as_slice() {
            [(path, true)] => {
                let st = &SettingsStore::global(cx).read(cx).settings;
                if !st.global_search {
                    None
                } else if crate::global_search::is_network_path(path) {
                    Some(crate::global_search::is_searched(st, path))
                } else {
                    crate::global_search::local_search_state(st, path)
                }
            }
            _ => None,
        };
        let mut entries = self.build_menu(
            self.can_paste_files(cx),
            crate::archive_tools::available(cx),
            &targets,
            pinned,
            (undo, redo),
            &apps,
            net_search,
            direct_targets,
        );
        if let Some(kept) = cloud {
            add_cloud_items(&mut entries, kept);
        }
        if !targets.is_empty() {
            let mut history_items = Vec::new();
            if targets
                .iter()
                .all(|(path, folder)| !folder && crate::video_conversion::is_video(path))
                && crate::extensions::video_tools::enabled()
            {
                history_items.push(item(
                    t!("video_convert.title").into_owned(),
                    None,
                    MenuCommand::ConvertVideos,
                ));
            }
            if targets.iter().all(|(_, folder)| !folder) {
                let favorite = !targets
                    .iter()
                    .all(|(path, _)| crate::home::is_file_favorite(path, cx));
                let title = if favorite {
                    t!("home.add_file_favorite")
                } else {
                    t!("home.remove_file_favorite")
                };
                history_items.push(item(
                    lab("file_favorite", title),
                    None,
                    MenuCommand::SetFileFavorite(favorite),
                ));
            }
            if crate::home::RecentFiles::existing(cx).is_some_and(|recent| {
                recent.read(cx).visibility == Some(crate::shell::RecentFilesVisibility::Shown)
            }) {
                let excluded = !targets
                    .iter()
                    .all(|(path, folder)| crate::home::is_recent_exclusion(path, *folder, cx));
                let title = match (excluded, targets.as_slice()) {
                    (true, [(_, true)]) => t!("home.exclude_recent_folder"),
                    (false, [(_, true)]) => t!("home.include_recent_folder"),
                    (true, _) => t!("home.exclude_recent_file"),
                    (false, _) => t!("home.include_recent_file"),
                };
                history_items.push(item(
                    lab("recent_exclusion", title),
                    None,
                    MenuCommand::SetRecentExcluded(excluded),
                ));
            }
            if !history_items.is_empty() {
                let at = entries.iter().position(|entry| {
                    matches!(entry, MenuEntry::Item(item) if item.command == MenuCommand::Properties)
                }).unwrap_or(entries.len());
                entries.splice(at..at, history_items);
            }
        }
        if extended
            && let Some(at) = entries.iter().position(|entry| {
                matches!(entry, MenuEntry::Item(item) if item.command == MenuCommand::CopyPath)
            })
        {
            entries.insert(
                at + 1,
                item(
                    t!("menu.copy_path_plain").into_owned(),
                    None,
                    MenuCommand::CopyPathPlain,
                ),
            );
            entries.insert(
                at + 2,
                item(
                    t!("menu.copy_path_slash").into_owned(),
                    None,
                    MenuCommand::CopyPathForwardSlash,
                ),
            );
        }
        // The order dragged to in Settings › Context menu (#263); the built-in one as built.
        if let Some(ranks) = order {
            entries =
                crate::menu_order::arrange(entries, ranks, order_slot, || MenuEntry::Separator);
        }
        let entries = hide_entries(entries, &hidden);
        let on_server = targets.first().map_or_else(
            || self.on_remote(),
            |(p, _)| iris_core::remote::is_remote(p),
        );
        let entries = if on_server {
            remote_menu(entries)
        } else {
            entries
        };
        let settings_store = SettingsStore::global(cx);
        let entries = customize(
            entries,
            &targets,
            on_server,
            cx,
            &settings_store.read(cx).settings,
        );
        let mut menu = ContextMenu::new(position, entries, cx.focus_handle(), targets);
        menu.direct_targets = direct_targets;
        #[cfg(feature = "plugins")]
        self.add_plugin_commands(&mut menu, cx);
        // Shift held, as File Explorer: the Windows menu includes commands registered to show
        // only then (#272).
        menu.extended = extended;
        menu.shell_slot = menu
            .entries
            .iter()
            .position(|e| matches!(e, MenuEntry::Submenu { shell: true, .. }));
        let (expand, rows, tip) = {
            let store = SettingsStore::global(cx).read(cx);
            let settings = &store.settings;
            (
                settings.expand_more_options,
                settings
                    .more_options_rows
                    .get(menu.target_kind())
                    .copied()
                    .unwrap_or(3)
                    .clamp(1, 30) as usize,
                !settings.inline_pin_hint_seen,
            )
        };
        if menu.shell_slot.is_some() && (expand || self.services.shell.shell_menu_prefetch()) {
            self.request_shell_menu(&mut menu);
            if let Some(request) = menu.shell_request {
                self.request_menu_parts(&mut menu, request, cx);
                if expand {
                    menu.expand(rows, tip);
                }
            }
        }
        menu
    }

    #[cfg(feature = "plugins")]
    fn add_plugin_commands(&self, menu: &mut ContextMenu, cx: &App) {
        let directory = self.current_path().filter(|_| !self.search.mode);
        let commands = context_menu::commands(
            Surface::ContextMenu,
            directory,
            &menu.targets,
            self.pane.peer.as_deref(),
            cx,
        );
        if commands.is_empty() {
            return;
        }
        menu.plugin_directory = directory.map(Path::to_owned);
        let children = commands
            .into_iter()
            .map(|(index, label)| {
                MenuEntry::Item(text_row(label, None, MenuCommand::Plugin(index), true))
            })
            .collect();
        if !menu.entries.is_empty() {
            menu.entries.push(MenuEntry::Separator);
        }
        menu.entries.push(MenuEntry::Submenu {
            label: t!("plugins.title").into(),
            access: None,
            enabled: true,
            icon: None,
            glyph: Some(Icon::Settings),
            children,
            shell: false,
            lazy: None,
            key: None,
            pin: None,
        });
    }

    /// Shows `menu`, opened in `window`: its levels open in windows of their own owned by it
    /// (`render_context_menu`). Like a Windows menu, it closes when `window` stops being the active
    /// window (a click in another program, on the taskbar, Alt+Tab) or moves.
    fn show_menu(&mut self, mut menu: ContextMenu, window: &mut Window, cx: &mut Context<Self>) {
        menu.owner = Some(window.window_handle());
        // Asked once, as the menu opens.
        if crate::platform::sys::keyboard_cues_always() {
            menu.cues.pressed();
        }
        menu.at = crate::popup::to_screen(window, menu.position);
        menu.watch = crate::popup::close_with_window(window, cx, Self::close_menu);
        menu.watch.push(Self::hold_menu_keys(cx));
        if let Some(previous) = self.context_menu.open.replace(menu) {
            previous.dismiss_popups(cx);
        }
        cx.notify();
    }

    /// Background menu "View" submenu: the three layouts, the current one checked, as in
    /// Explorer's and Files' menus.
    pub(crate) fn view_submenu(&self) -> MenuEntry {
        use MenuCommand as C;
        let mode = self.view_mode;
        let label = t!("menu.view");
        let access = own_access("view", &label, None);
        MenuEntry::Submenu {
            label: label.into(),
            access,
            enabled: true,
            icon: None,
            glyph: None,
            children: vec![
                checked_item(
                    lab("view_details", t!("menu.view_details")),
                    Some("Ctrl+Shift+6"),
                    C::ViewDetails,
                    mode == ViewMode::Details,
                ),
                checked_item(
                    lab("view_icons", t!("view.icons")),
                    None,
                    C::ViewIcons,
                    mode == ViewMode::Icons,
                ),
                checked_item(
                    lab("view_columns", t!("settings.view_columns")),
                    None,
                    C::ViewColumns,
                    mode == ViewMode::Columns,
                ),
            ],
            shell: false,
            lazy: None,
            key: Some("view"),
            pin: None,
        }
    }

    /// Builds the "New" submenu from Windows Explorer's startup-cached `ShellNew` entries on
    /// local folders, or Iris's built-in fallback items on remote folders / test fakes.
    fn new_menu_items(&self, in_folder: bool) -> Vec<MenuEntry> {
        use crate::media::MenuIcon;
        use crate::shell::ShellNewAction;
        use MenuCommand as C;
        if self.on_remote() {
            return Self::fallback_new_items(in_folder);
        }
        let cached = self.services.shell.shell_new_items();
        if cached.is_empty() {
            return Self::fallback_new_items(in_folder);
        }
        let mut out = Vec::with_capacity(cached.len() + 1);
        let mut had_top = false;
        let mut added_sep = false;
        for (ix, entry) in cached.iter().enumerate() {
            let is_top = matches!(
                entry.action,
                ShellNewAction::Folder | ShellNewAction::Shortcut
            );
            if !is_top && had_top && !added_sep {
                out.push(MenuEntry::Separator);
                added_sep = true;
            }
            if is_top {
                had_top = true;
            }
            let (command, shortcut) = match entry.action {
                ShellNewAction::Folder => (
                    if in_folder {
                        C::NewFolderIn
                    } else {
                        C::NewFolder
                    },
                    (!in_folder).then_some("Ctrl+Shift+N"),
                ),
                _ => (C::ShellNew(ix), None),
            };
            let icon = entry
                .icon
                .clone()
                .and_then(crate::media::to_render_image)
                .map(MenuIcon::new);
            let mut row = text_row(entry.label.clone().into(), shortcut, command, true);
            row.icon = icon;
            out.push(MenuEntry::Item(row));
        }
        decorate(&mut out);
        out
    }

    /// Fallback "New" items when Windows' native New menu is unavailable (remote folders or tests).
    pub(super) fn fallback_new_items(in_folder: bool) -> Vec<MenuEntry> {
        use MenuCommand as C;
        let mut items = if in_folder {
            vec![
                item(
                    lab("new_file_in", t!("menu.new_file_in")),
                    None,
                    C::NewFileIn,
                ),
                item(
                    lab("new_folder_in", t!("menu.new_folder_in")),
                    None,
                    C::NewFolderIn,
                ),
            ]
        } else {
            vec![
                item(
                    lab("new_folder", t!("menu.new_folder")),
                    Some("Ctrl+Shift+N"),
                    C::NewFolder,
                ),
                item(
                    lab("new_text", t!("menu.new_text_file")),
                    None,
                    C::NewTextFile,
                ),
            ]
        };
        decorate(&mut items);
        items
    }

    /// "New": a folder and a file, as in Windows' own New submenu, instead of two rows of their
    /// own (#190). Its rows keep their shortcuts and the keyboard goes in with Right.
    fn new_submenu(mut children: Vec<MenuEntry>) -> MenuEntry {
        decorate(&mut children);
        let label = t!("menu.new");
        let access = own_access("new", &label, None);
        MenuEntry::Submenu {
            label: label.into(),
            access,
            enabled: true,
            icon: None,
            glyph: Some(Icon::Plus),
            children,
            shell: false,
            lazy: None,
            key: Some("new"),
            pin: None,
        }
    }

    /// Background menu "Sort by": the Sort button's choices (#179), so Icons and Columns, which
    /// have no headers, can be sorted from here too.
    pub(crate) fn sort_submenu(&self) -> MenuEntry {
        use MenuCommand as C;
        let sort = self.sort;
        let mut children: Vec<MenuEntry> = crate::explorer::sortopts::SORT_COLUMNS
            .into_iter()
            .map(|column| {
                checked_item(
                    crate::explorer::sortopts::column_label(column),
                    None,
                    C::SortBy(column),
                    sort.column == column,
                )
            })
            .collect();
        children.extend([
            MenuEntry::Separator,
            checked_item(
                lab("asc", t!("settings.ascending")),
                None,
                C::SortDirection(true),
                sort.ascending,
            ),
            checked_item(
                lab("desc", t!("settings.descending")),
                None,
                C::SortDirection(false),
                !sort.ascending,
            ),
        ]);
        let label = t!("settings.sort_by");
        let access = own_access("sort_by", &label, None);
        MenuEntry::Submenu {
            label: label.into(),
            access,
            enabled: true,
            icon: None,
            glyph: Some(Icon::Sort),
            children,
            shell: false,
            lazy: None,
            // No entry of its own in Settings › Context menu: it goes with View.
            key: None,
            pin: None,
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "One section per menu kind (background, single, multi), listed top to bottom as on screen"
    )]
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "independent options may be active together"
    )]
    #[expect(
        clippy::too_many_arguments,
        reason = "keeps the layout and its interaction handlers together"
    )]
    fn build_menu(
        &self,
        can_paste: bool,
        archives: bool,
        targets: &[(PathBuf, bool)],
        pinned: bool,
        (undo, redo): (Option<String>, Option<String>),
        apps: &[OpenWithApp],
        net_search: Option<bool>,
        direct_targets: bool,
    ) -> Vec<MenuEntry> {
        use MenuCommand as C;
        let in_search = self.search.mode || direct_targets;
        if targets.is_empty() {
            let new_children = self.new_menu_items(false);
            let mut entries = vec![
                Self::new_submenu(new_children),
                item_if(
                    can_paste,
                    lab("paste", t!("menu.paste")),
                    Some("Ctrl+V"),
                    C::Paste,
                ),
                item_if(
                    undo.is_some(),
                    lab(
                        if undo.is_some() { "undo_op" } else { "undo" },
                        undo.unwrap_or_else(|| t!("menu.undo").into_owned()),
                    ),
                    Some("Ctrl+Z"),
                    C::Undo,
                ),
                MenuEntry::Separator,
                // Icon size, grouping and the other view switches are in the view options flyout.
                self.view_submenu(),
            ];
            if can_paste
                && !in_search
                && self
                    .current_path()
                    .is_some_and(|p| p.is_absolute() && !iris_core::remote::is_remote(p))
            {
                entries.insert(2, item(t!("menu.paste_shortcut"), None, C::PasteShortcut));
            }
            // Search results keep their own order (relevance, or their headers).
            if !in_search {
                entries.push(self.sort_submenu());
            }
            if self.is_grouped() {
                entries.push(item(
                    t!("menu.expand_all_groups").into_owned(),
                    None,
                    C::ExpandAllGroups,
                ));
                entries.push(item(
                    t!("menu.collapse_all_groups").into_owned(),
                    None,
                    C::CollapseAllGroups,
                ));
            }
            entries.extend([
                item(lab("refresh", t!("menu.refresh")), Some("F5"), C::Refresh),
                MenuEntry::Separator,
                item(lab("copy_path", t!("menu.copy_path")), None, C::CopyPath),
                item(
                    lab("open_explorer", t!("menu.open_in_explorer")),
                    None,
                    C::RevealInExplorer,
                ),
                item(
                    lab("terminal", t!("menu.open_terminal")),
                    None,
                    C::OpenTerminal,
                ),
                MenuEntry::Separator,
                item(pin_label(pinned), None, C::TogglePin),
                // The folder's own, as Alt+Enter with nothing selected; Windows' would open
                // Explorer's dialog from "Show more options" otherwise.
                item(
                    lab("props", t!("menu.properties")),
                    Some("Alt+Enter"),
                    C::Properties,
                ),
                MenuEntry::Separator,
                // Windows background menu: New (file types), Open in Terminal, third-party items.
                more_options(),
            ]);
            // Redo, right under Undo, only when there is something to redo.
            if let Some(label) = redo {
                let at = entries
                    .iter()
                    .position(|e| matches!(e, MenuEntry::Separator))
                    .unwrap_or(entries.len());
                entries.insert(at, item(lab("redo_op", label), Some("Ctrl+Y"), C::Redo));
            }
            return entries;
        }
        let single = targets.len() == 1;
        let (path, is_dir) = &targets[0];
        // Inside this folder, as at the top of VS Code's explorer menu. A server's shares are
        // only listed, so nothing can be made in `\\server` itself.
        let new_in = single && *is_dir && iris_core::net::bare_server(path).is_none();
        let mut entries = vec![item(lab("open", t!("menu.open")), Some("Enter"), C::Open)];
        if single
            && (*is_dir
                || path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("lnk")))
        {
            entries.push(item(
                lab("open_tab", t!("menu.open_in_new_tab")),
                Some("Ctrl+Enter"),
                C::OpenInNewTab,
            ));
        }
        if single && *is_dir {
            entries.push(item(
                lab("open_split", t!("menu.open_in_split")),
                None,
                C::OpenInSplit,
            ));
            entries.push(MenuEntry::Separator);
            if new_in {
                entries.push(Self::new_submenu(self.new_menu_items(true)));
            }
            if new_in && can_paste {
                entries.push(item(t!("menu.paste"), None, C::Paste));
                if path.is_absolute() && !iris_core::remote::is_remote(path) {
                    entries.push(item(t!("menu.paste_shortcut"), None, C::PasteShortcut));
                }
            }
            entries.push(item(
                lab("search_folder", t!("menu.search_in_folder")),
                None,
                C::SearchInFolder,
            ));
            entries.push(MenuEntry::Separator);
            entries.push(item(pin_label(pinned), None, C::TogglePin));
            // Network folders can be added to whole-PC search on their own, so large shares needn't
            // be indexed whole.
            if let Some(searched) = net_search {
                entries.push(item(
                    if searched {
                        t!("sidebar.unsearch_network")
                    } else {
                        t!("sidebar.search_network")
                    },
                    None,
                    C::ToggleSearchNetwork,
                ));
            }
            entries.push(item(
                lab("terminal", t!("menu.open_terminal")),
                None,
                C::OpenTerminal,
            ));
        }
        let name = path
            .file_name()
            .map_or_default(|n| n.to_string_lossy().into_owned());
        if archives && single && !*is_dir && archive_kind(&name).is_some() {
            entries.push(MenuEntry::Separator);
            let folder = menu_name(&folder_name_for(&name));
            entries.push(item(
                lab_with("extract_to", t!("menu.extract_to", name = folder), &folder),
                None,
                C::ExtractToFolder,
            ));
            entries.push(item(
                lab("extract_here", t!("menu.extract_here")),
                None,
                C::ExtractHere,
            ));
        } else if archives && !single && targets.iter().all(|(path, dir)| !dir && is_archive(path))
        {
            // Several archives: each into a folder of its own, one after another (#407).
            entries.push(MenuEntry::Separator);
            entries.push(item(
                lab("extract_each", t!("menu.extract_each")),
                None,
                C::ExtractToFolder,
            ));
            entries.push(item(
                lab("extract_here", t!("menu.extract_here")),
                None,
                C::ExtractHere,
            ));
        }
        if single && !*is_dir && is_backdrop_image(&name) {
            entries.push(MenuEntry::Separator);
            entries.push(item(
                lab("set_bg", t!("menu.set_background")),
                None,
                C::SetBackground,
            ));
        }
        // Settings backup. Whether it's really an Iris backup is checked in the background on
        // import.
        if single && !*is_dir && name.to_lowercase().ends_with(".json") {
            entries.push(MenuEntry::Separator);
            entries.push(item(
                lab("import", t!("menu.import_settings")),
                None,
                C::ImportSettings,
            ));
        }
        // Search results may span folders, so compress is only offered in the normal list.
        if !in_search {
            entries.push(MenuEntry::Separator);
            if archives {
                let zip = menu_name(&format!(
                    "{}.zip",
                    zip_stem_for_targets(self.current_path(), targets)
                ));
                entries.push(item(
                    lab_with("compress", t!("menu.compress", name = zip), &zip),
                    None,
                    C::Compress,
                ));
                if self
                    .pane
                    .peer
                    .as_ref()
                    .is_some_and(|p| p.is_absolute() && !iris_core::remote::is_remote(p))
                {
                    if targets.iter().all(|(path, dir)| !*dir && is_archive(path)) {
                        entries.push(item(t!("menu.extract_to_other_pane"), None, C::ExtractPeer));
                    }
                    entries.push(item(
                        t!("menu.compress_to_other_pane"),
                        None,
                        C::CompressPeer,
                    ));
                }
            }
            entries.push(item(
                lab("move_new", t!("menu.move_to_new_folder")),
                None,
                C::MoveToNewFolder,
            ));
            if !single {
                entries.push(item(
                    lab("batch_rename", t!("menu.batch_rename")),
                    None,
                    C::BatchRename,
                ));
            }
        }
        // Split view: Alt+C / Alt+M are hard to find from the keyboard alone.
        if self.pane.peer.is_some() {
            entries.push(MenuEntry::Separator);
            entries.push(item(
                t!("menu.copy_to_other_pane"),
                Some("Alt+C"),
                C::CopyToPeer,
            ));
            entries.push(item(
                t!("menu.move_to_other_pane"),
                Some("Alt+M"),
                C::MoveToPeer,
            ));
        }
        entries.push(MenuEntry::Separator);
        if single && *is_dir {
            entries.push(item(
                lab("new_window", t!("menu.open_new_window")),
                None,
                C::OpenInNewWindow,
            ));
        }
        // Apps the user added, single selection only.
        if single {
            for (ix, app) in apps.iter().enumerate() {
                entries.push(item(
                    t!("menu.open_with", name = app.name.as_str()),
                    None,
                    C::OpenWith(ix),
                ));
            }
        }
        // Symlinks and junctions (files or folders): where they point.
        if single && self.target_is_link(path) {
            entries.push(item(
                lab("link", t!("menu.go_to_link_target")),
                None,
                C::GoToLinkTarget,
            ));
        }
        // Single file: Windows "Open with"; shortcuts also get "Open file location".
        if single && !*is_dir {
            if name.to_lowercase().ends_with(".lnk") {
                entries.push(item(
                    lab("file_location", t!("menu.open_file_location")),
                    None,
                    C::OpenFileLocation,
                ));
            }
            entries.push(item(
                lab("choose_app", t!("menu.choose_app")),
                None,
                C::ChooseApp,
            ));
        }
        entries.push(item(
            lab("shelf", t!("menu.add_to_shelf")),
            Some("Ctrl+Shift+A"),
            C::AddToShelf,
        ));
        entries.push(item(
            lab("copy_path", t!("menu.copy_path")),
            None,
            C::CopyPath,
        ));
        // The tree names nested rows by their path below the folder shown.
        if self.tree_active() {
            entries.push(item(
                lab("copy_rel", t!("menu.copy_relative_path")),
                None,
                C::CopyRelativePath,
            ));
        }
        // A folder's "New folder…" is a button here too, a click away (#190); the keyboard has it
        // in "New".
        let new_folder = new_in.then(|| {
            action(
                lab("new_folder", t!("menu.new_folder")),
                C::NewFolderIn,
                true,
            )
        });
        entries.extend([
            item(
                lab("reveal", t!("menu.reveal_in_explorer")),
                None,
                C::RevealInExplorer,
            ),
            item(
                lab("props", t!("menu.properties")),
                Some("Alt+Enter"),
                C::Properties,
            ),
            MenuEntry::Separator,
            more_options(),
            MenuEntry::Separator,
            MenuEntry::Actions(
                new_folder
                    .into_iter()
                    .chain([
                        action(lab("cut", t!("menu.cut")), C::Cut, true),
                        action(lab("copy", t!("menu.copy")), C::Copy, true),
                        // Multiple items open PowerRename-style batch rename; single item renames inline.
                        action(
                            lab(
                                "rename",
                                if !in_search && targets.len() > 1 {
                                    t!("menu.batch_rename")
                                } else {
                                    t!("menu.rename")
                                },
                            ),
                            if !in_search && targets.len() > 1 {
                                C::BatchRename
                            } else {
                                C::Rename
                            },
                            !direct_targets && (!self.search.mode || single),
                        ),
                        action(lab("delete", t!("menu.delete")), C::Delete, true),
                    ])
                    .collect(),
            ),
        ]);
        entries
    }

    /// Right-click on the path bar: copy address, copy as path, edit address, clear history (like
    /// Explorer's address bar).
    pub(crate) fn open_path_menu(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use MenuCommand as C;
        let Some(here) = self.current_path().map(std::path::Path::to_path_buf) else {
            return;
        };
        let entries = vec![
            item(
                lab("copy_address", t!("menu.copy_address")),
                None,
                C::CopyAddress,
            ),
            item(
                lab("copy_as_path", t!("menu.copy_as_path")),
                Some("Ctrl+Shift+C"),
                C::CopyPath,
            ),
            item(
                lab("edit_address", t!("menu.edit_address")),
                Some("Ctrl+L"),
                C::EditAddress,
            ),
            MenuEntry::Separator,
            item(
                lab("clear_history", t!("menu.clear_history")),
                None,
                C::ClearHistory,
            ),
        ];
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        self.release_shell_menu();
        let menu = ContextMenu::new(position, entries, focus, vec![(here, true)]);
        self.show_menu(menu, window, cx);
    }

    #[cfg(feature = "plugins")]
    pub(in crate::explorer) fn open_plugin_toolbar(
        &mut self,
        event: &gpui::ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let targets = self.menu_targets();
        let directory = self.current_path().filter(|_| !self.search.mode);
        let commands = context_menu::commands(
            Surface::Toolbar,
            directory,
            &targets,
            self.pane.peer.as_deref(),
            cx,
        );
        if commands.is_empty() {
            return;
        }
        let rows = commands
            .into_iter()
            .map(|(index, label)| {
                MenuEntry::Item(text_row(
                    label,
                    None,
                    MenuCommand::ToolbarPlugin(index),
                    true,
                ))
            })
            .collect();
        let mut menu = ContextMenu::new(event.position(), rows, cx.focus_handle(), targets);
        menu.plugin_directory = directory.map(Path::to_owned);
        window.focus(&menu.focus, cx);
        self.release_shell_menu();
        self.show_menu(menu, window, cx);
    }

    /// Whether the menu target `path` is a symlink or junction (from the listing, no I/O).
    fn target_is_link(&self, path: &std::path::Path) -> bool {
        if self.search.mode {
            return self
                .selected_hits()
                .iter()
                .any(|(at, hit)| at == path && hit.entry.is_link());
        }
        let (Some(model), Some(name)) = (self.model.as_ref(), path.file_name()) else {
            return false;
        };
        model
            .index_of(&name.to_string_lossy())
            .and_then(|ix| model.entries.get(ix))
            .is_some_and(iris_core::Entry::is_link)
    }

    /// Right-click on the Details header: every optional column with a check mark when shown (the
    /// same switches as Settings), and putting the order back.
    pub(crate) fn open_header_menu(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::prefs::Col;
        let mut entries: Vec<MenuEntry> = Col::ALL
            .into_iter()
            .filter(|col| Col::MOVABLE.contains(col))
            .map(|col| {
                MenuEntry::Item(MenuItem {
                    checked: col.shown(),
                    ..action(col.label(), MenuCommand::ToggleColumn(col), true)
                })
            })
            .collect();
        entries.push(MenuEntry::Separator);
        entries.push(item_if(
            crate::prefs::order() != Col::MOVABLE,
            lab("reset_cols", t!("menu.reset_column_order")),
            None,
            MenuCommand::ResetColumnOrder,
        ));
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        self.release_shell_menu();
        let menu = ContextMenu::new(position, entries, focus, Vec::new());
        self.show_menu(menu, window, cx);
    }

    /// The drop menu (Alt, or a right drag): asks at the cursor what to do with `drop`, offering
    /// what the drop policy said (`offers`), with `default`, what the drop does with no key held,
    /// first.
    pub(crate) fn open_drop_menu(
        &mut self,
        drop: PendingDrop,
        default: Choice,
        offers: Offers,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use MenuCommand as C;
        // Into the folder the items are in already, the policy offers a copy or shortcuts (#667).
        if drop.virtual_files.is_none()
            && let Some(dest) = &drop.dest
            && !crate::explorer::dnd::useful_drop(&drop.sources, dest)
            && !crate::explorer::dnd::already_in(&drop.sources, dest)
        {
            return;
        }
        let name = drop.dest.as_deref().map_or_default(|dest| {
            dest.file_name().map_or_else(
                || dest.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            )
        });
        let entry = |choice: Choice| match choice {
            Choice::Transfer(Transfer::Move) => item(
                lab_with("drop_move", t!("dnd.menu_move", dest = name), &name),
                None,
                C::DropMove,
            ),
            Choice::Transfer(Transfer::Copy) => item(
                lab_with("drop_copy", t!("dnd.menu_copy", dest = name), &name),
                None,
                C::DropCopy,
            ),
            Choice::Transfer(Transfer::Link) => item(
                lab("drop_shortcut", t!("dnd.menu_shortcut")),
                None,
                C::DropShortcut,
            ),
            Choice::Recycle => item(lab("drop_recycle", t!("op.recycle")), None, C::DropRecycle),
            Choice::DeletePermanently => {
                item(lab("drop_delete", t!("recycle.purge")), None, C::DropDelete)
            }
        };
        let choices = [
            Choice::Transfer(Transfer::Move),
            Choice::Transfer(Transfer::Copy),
            Choice::Transfer(Transfer::Link),
            Choice::Recycle,
            Choice::DeletePermanently,
        ];
        let mut entries = vec![entry(default)];
        entries.extend(
            choices
                .into_iter()
                .filter(|c| *c != default && offers.has(*c))
                .map(entry),
        );
        entries.push(MenuEntry::Separator);
        entries.push(item(
            lab("drop_cancel", t!("dnd.menu_cancel")),
            Some("Esc"),
            C::DropCancel,
        ));
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        self.release_shell_menu();
        let mut menu = ContextMenu::new(position, entries, focus, Vec::new());
        if matches!(offers, Offers::Transfers(_)) {
            self.request_drop_parts(&mut menu, &drop);
        }
        self.show_menu(menu, window, cx);
        self.pending_drop = Some(drop);
    }
}

/// Which "Context menu" setting toggles this entry (`workspace/menuprefs.rs`). Basic entries have
/// none and can't be hidden.
fn collected(rows: &mut Vec<MenuEntry>, path: &str, row: MenuEntry) {
    let mut group = rows;
    for part in path
        .split('/')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .take(3)
    {
        let pos=group.iter().position(|e|matches!(e,MenuEntry::Submenu{label,shell:false,key:None,glyph:Some(Icon::Folder),..} if label.as_ref()==part)).unwrap_or_else(||{
            group.push(MenuEntry::Submenu{label:part.to_owned().into(),access:None,enabled:true,icon:None,glyph:Some(Icon::Folder),children:Vec::new(),shell:false,lazy:None,key:None,pin:None});
            group.len()-1
        });
        let MenuEntry::Submenu { children, .. } = &mut group[pos] else {
            unreachable!()
        };
        group = children;
    }
    group.push(row);
}

// Query each drive at most once per menu, even for a cross-folder search selection.
fn local_tag_targets(targets: &[(PathBuf, bool)]) -> bool {
    let mut local = [false; 26];
    targets.iter().all(|(path, _)| {
        let bytes = path.as_os_str().as_encoded_bytes();
        if let [letter, b':', b'\\' | b'/', ..] = bytes
            && letter.is_ascii_alphabetic()
        {
            let known = &mut local[usize::from(letter.to_ascii_uppercase() - b'A')];
            if !*known {
                *known = !iris_core::fs::is_network_path(path);
            }
            *known
        } else {
            !iris_core::remote::is_remote(path) && !iris_core::fs::is_network_path(path)
        }
    })
}

fn customize(
    mut entries: Vec<MenuEntry>,
    targets: &[(PathBuf, bool)],
    remote: bool,
    cx: &gpui::App,
    s: &crate::settings::Settings,
) -> Vec<MenuEntry> {
    let mut extra = Vec::new();
    if !remote {
        if let [(path, true)] = targets
            && !iris_core::fs::is_network_path(path)
        {
            extra.push(item(t!("props.share"), None, MenuCommand::ShareFolder));
        }
        if let Some(tags) = cx.try_global::<crate::tags::Tags>()
            && (!tags.list.is_empty() || tags.can_undo())
            && local_tag_targets(targets)
        {
            for tag in &tags.list {
                let row = if targets.is_empty() {
                    item(tag.name.clone(), None, MenuCommand::FindTag(tag.id.0))
                } else {
                    checked_item(tag.name.clone(), None, MenuCommand::Tag(tag.id.0), false)
                };
                collected(&mut extra, &t!("tag.list"), row);
            }
            if tags.can_undo() {
                collected(
                    &mut extra,
                    &t!("tag.list"),
                    item(t!("menu.undo"), None, MenuCommand::UndoTag),
                );
            }
        }
        for cmd in s.own_commands.iter().filter(|c| c.applies(targets)) {
            collected(
                &mut extra,
                &cmd.group,
                item(cmd.name.clone(), None, MenuCommand::Own(cmd.key())),
            );
        }
    }
    let mut icons = Vec::new();
    if !s.menu_groups.is_empty() || !s.menu_icons.is_empty() {
        let mut kept = Vec::with_capacity(entries.len());
        for row in entries {
            if let Some(key) = pref_key(&row) {
                if let Some(group) = s.menu_groups.get(key) {
                    collected(&mut extra, group, row);
                    continue;
                }
                if s.menu_icons.iter().any(|k| k == key)
                    && icons.len() < 4
                    && let MenuEntry::Item(button) = &row
                    && super::glyph_for(button.command).is_some()
                {
                    icons.push(button.clone());
                    continue;
                }
            }
            kept.push(row);
        }
        entries = kept;
    }
    if !icons.is_empty() {
        if let Some(MenuEntry::Actions(buttons)) = entries
            .iter_mut()
            .find(|e| matches!(e, MenuEntry::Actions(_)))
        {
            icons.append(buttons);
            if icons.len() > 5 {
                extra.extend(icons.drain(5..).map(MenuEntry::Item));
            }
            *buttons = icons;
        } else {
            entries.push(MenuEntry::Actions(icons));
        }
    }
    if !extra.is_empty() {
        let at = entries
            .iter()
            .position(|r| {
                matches!(
                    r,
                    MenuEntry::Submenu { shell: true, .. } | MenuEntry::Actions(_)
                )
            })
            .unwrap_or(entries.len());
        extra.push(MenuEntry::Separator);
        entries.splice(at..at, extra);
    }
    hide_entries(entries, &[])
}

fn pref_key(entry: &MenuEntry) -> Option<&'static str> {
    use MenuCommand as C;
    match entry {
        MenuEntry::Item(item) => match item.command {
            C::OpenInNewTab => Some("new_tab"),
            C::OpenInNewWindow => Some("new_window"),
            C::TogglePin => Some("pin"),
            C::OpenTerminal => Some("terminal"),
            C::Compress
            | C::CompressPeer
            | C::ExtractPeer
            | C::ExtractToFolder
            | C::ExtractHere => Some("archive"),
            C::OpenWith(_) | C::ChooseApp => Some("open_with"),
            C::CopyPath | C::CopyPathPlain | C::CopyPathForwardSlash => Some("copy_path"),
            C::CopyRelativePath => Some("relative_path"),
            C::SearchInFolder => Some("search_folder"),
            C::RevealInExplorer => Some("reveal"),
            C::Properties => Some("properties"),
            C::SetBackground => Some("set_background"),
            C::ImportSettings => Some("import_settings"),
            C::ConvertVideos => Some("convert_videos"),
            C::ViewDetails
            | C::ViewIcons
            | C::ViewColumns
            | C::SortBy(_)
            | C::SortDirection(_)
            | C::Refresh => Some("view"),
            C::KeepOnDevice | C::FreeUpSpace => Some("cloud"),
            C::AddToShelf => Some("shelf"),
            C::MoveToNewFolder => Some("move_new_folder"),
            _ => None,
        },
        MenuEntry::Submenu { shell: true, .. } => Some("more_options"),
        // "New" is a basic entry: always shown.
        MenuEntry::Submenu { key, .. } => (*key).filter(|k| *k != "new"),
        MenuEntry::Actions(_) | MenuEntry::Separator => None,
    }
}

/// Where an entry goes in the order set in Settings › Context menu (`menu_order.rs`): its key
/// there, or staying with the entry before it.
fn order_slot(entry: &MenuEntry) -> crate::menu_order::Slot {
    use crate::menu_order::Slot;
    match entry {
        MenuEntry::Separator => Slot::Separator,
        MenuEntry::Actions(_) => Slot::Last,
        MenuEntry::Submenu { shell: true, .. } => Slot::Key("more_options"),
        MenuEntry::Submenu { key: Some(key), .. } => Slot::Key(key),
        MenuEntry::Item(item) if item.command == MenuCommand::Open => Slot::Key("open"),
        entry => pref_key(entry).map_or(Slot::Follow, Slot::Key),
    }
}

/// Commands that need a file on this PC (Windows shell, other apps, archives, search index).
const fn local_only(command: &MenuCommand) -> bool {
    use MenuCommand as C;
    matches!(
        command,
        C::OpenTerminal
            | C::Compress
            | C::ExtractToFolder
            | C::ExtractHere
            | C::SetBackground
            | C::ImportSettings
            | C::RevealInExplorer
            | C::OpenInNewWindow
            | C::Properties
            | C::OpenWith(_)
            | C::Shell(_)
            | C::KeepOnDevice
            | C::FreeUpSpace
            | C::ChooseApp
            | C::OpenFileLocation
            | C::ToggleSearchNetwork
    )
}

/// The menu for items on a server: without local-only commands and "Show more options" (the
/// Windows menu needs local files).
pub(crate) fn remote_menu(entries: Vec<MenuEntry>) -> Vec<MenuEntry> {
    let kept = entries
        .into_iter()
        .filter(|e| match e {
            MenuEntry::Item(item) => !local_only(&item.command),
            MenuEntry::Submenu { shell, .. } => !shell,
            MenuEntry::Actions(_) | MenuEntry::Separator => true,
        })
        .collect();
    hide_entries(kept, &[])
}

/// Removes entries disabled in settings, then tidies separators (none at the ends, no repeats).
fn hide_entries(entries: Vec<MenuEntry>, hidden: &[String]) -> Vec<MenuEntry> {
    let mut out: Vec<MenuEntry> = Vec::with_capacity(entries.len());
    for entry in entries {
        let unpin = matches!(&entry, MenuEntry::Item(item) if matches!(item.command, MenuCommand::TogglePin)
            && item.label.as_ref() == t!("sidebar.remove_favorite").as_ref());
        if !unpin && pref_key(&entry).is_some_and(|key| hidden.iter().any(|h| h == key)) {
            continue;
        }
        let separator = matches!(entry, MenuEntry::Separator);
        if separator && out.last().is_none_or(|e| matches!(e, MenuEntry::Separator)) {
            continue;
        }
        out.push(entry);
    }
    while out
        .last()
        .is_some_and(|e| matches!(e, MenuEntry::Separator))
    {
        out.pop();
    }
    out
}

/// Items for cloud folders: "Always keep on this device" (checked when all are, click again to
/// undo) and "Free up space", placed before the "Copy as path" section near the top like Windows
/// 11.
fn add_cloud_items(entries: &mut Vec<MenuEntry>, kept: bool) {
    let at = entries
        .iter()
        .position(|e| matches!(e, MenuEntry::Item(i) if i.command == MenuCommand::CopyPath))
        .unwrap_or(entries.len());
    let mut keep = item(
        lab("keep", t!("menu.keep_on_device")),
        None,
        MenuCommand::KeepOnDevice,
    );
    if let MenuEntry::Item(row) = &mut keep {
        row.checked = kept;
        row.glyph = glyph_for(MenuCommand::KeepOnDevice);
    }
    let mut free = item(
        lab("free", t!("menu.free_up_space")),
        None,
        MenuCommand::FreeUpSpace,
    );
    if let MenuEntry::Item(row) = &mut free {
        row.glyph = glyph_for(MenuCommand::FreeUpSpace);
    }
    entries.splice(at..at, [keep, free, MenuEntry::Separator]);
}

fn more_options() -> MenuEntry {
    let label = t!("menu.more_options");
    let access = own_access("more", &label, None);
    MenuEntry::Submenu {
        label: label.into(),
        access,
        enabled: true,
        icon: None,
        glyph: None,
        children: vec![placeholder(t!("menu.loading"))],
        shell: true,
        lazy: None,
        key: None,
        pin: None,
    }
}

/// Zip file stem: a folder's name, or a file's name without extension (`report.docx` becomes
/// `report.zip`).
/// A file name inside a menu label: a long one keeps its start and end (the extension) around an
/// ellipsis, so the menu keeps its usual width (#87).
fn menu_name(name: &str) -> String {
    use unicode_segmentation::UnicodeSegmentation as _;
    const MAX: usize = 28;
    const HEAD: usize = 14;
    const TAIL: usize = 10;
    // By grapheme, so an emoji sequence or a letter with its accents is never split.
    let graphemes: Vec<&str> = name.graphemes(true).collect();
    if graphemes.len() <= MAX {
        return name.to_owned();
    }
    let head = graphemes[..HEAD].concat();
    let tail = graphemes[graphemes.len() - TAIL..].concat();
    format!("{head}…{tail}")
}

fn pin_label(pinned: bool) -> Label {
    if pinned {
        lab("fav_remove", t!("sidebar.remove_favorite"))
    } else {
        lab("fav_add", t!("sidebar.add_favorite"))
    }
}

/// Images usable as a background (formats gpui can draw).
fn is_backdrop_image(name: &str) -> bool {
    std::path::Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            ["png", "jpg", "jpeg", "bmp", "gif", "webp"]
                .iter()
                .any(|known| ext.eq_ignore_ascii_case(known))
        })
}

#[cfg(test)]
mod menu_name_tests {
    use super::menu_name;

    #[gpui::test]
    fn placement_keeps_commands_and_merges_nested_groups(cx: &mut gpui::TestAppContext) {
        use super::{MenuCommand as C, MenuEntry, customize, item};
        let mut settings = crate::settings::Settings::default();
        settings.menu_icons.push("new_tab".into());
        for key in ["new_window", "properties"] {
            settings
                .menu_groups
                .insert(key.into(), "Tools/Files".into());
        }
        cx.update(|cx| {
            let entries = customize(
                vec![
                    item("tab", None, C::OpenInNewTab),
                    item("window", None, C::OpenInNewWindow),
                    item("properties", None, C::Properties),
                ],
                &[],
                false,
                cx,
                &settings,
            );
            let [
                MenuEntry::Submenu { children, .. },
                MenuEntry::Separator,
                MenuEntry::Actions(actions),
            ] = entries.as_slice()
            else {
                panic!("expected group and action row")
            };
            let [MenuEntry::Submenu { children, .. }] = children.as_slice() else {
                panic!("expected merged submenu")
            };
            assert_eq!(children.len(), 2);
            assert_eq!(actions.len(), 1);
            assert!(matches!(actions[0].command, C::OpenInNewTab));
        });
    }

    #[test]
    fn long_names_keep_their_start_and_extension() {
        assert_eq!(menu_name("short.zip"), "short.zip");
        let hash = "c4b7b6d1f5e8ce048749e09b4dae08795432903519a7e8c4f1d2b3a4c5d6e7f8.zip";
        assert_eq!(menu_name(hash), "c4b7b6d1f5e8ce…d6e7f8.zip");
        // Characters, not bytes: CJK names shorten without splitting a character.
        let cjk = "這是一個非常非常長的中文檔案名稱用來測試右鍵選單會不會變得很寬.zip";
        let short = menu_name(cjk);
        assert_eq!(short.chars().count(), 25);
        assert!(short.ends_with("變得很寬.zip"));
        // A family emoji (one grapheme of seven characters) stays whole at either end.
        let family = "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}\u{200d}\u{1f466}";
        let emoji = format!("{family}{}{family}.zip", "x".repeat(40));
        let short = menu_name(&emoji);
        assert!(short.starts_with(family), "{short}");
        assert!(short.ends_with(&format!("x{family}.zip")), "{short}");
    }
}
