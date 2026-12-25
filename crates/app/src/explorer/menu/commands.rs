//! Running what was picked in a menu, and the commands only a menu has: copying paths, opening
//! a terminal or Windows' "Open with", revealing in File Explorer.

use std::path::PathBuf;
use std::sync::Arc;

use gpui::{BorrowAppContext as _, Context, Window};
use rust_i18n::t;

use super::archive::is_archive;
use super::{MenuCommand, open_with_list};
use crate::explorer::ops::{
    CopyFiles, CutFiles, DeleteFiles, DeletePermanently, NewFolder, PasteFiles, RenameFile,
};
use crate::explorer::{AppEvent, Explorer, ExplorerEvent, Refresh, ViewDetails, spawn_thread};
#[cfg(feature = "plugins")]
use crate::plugins::context_menu::{self, Surface};
use crate::settings::SettingsStore;

impl Explorer {
    #[expect(
        clippy::too_many_lines,
        reason = "One arm per command; splitting it up would scatter them"
    )]
    pub(crate) fn run_menu_command(
        &mut self,
        command: MenuCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use MenuCommand as C;
        if let C::PinPending(ix) = command {
            // Its source is still being read: it runs as soon as it is in (`run_pending_pin`).
            if let Some(menu) = self.context_menu.open.as_mut() {
                menu.pending = menu.coming.get(ix).cloned();
            }
            return;
        }
        let keep = match command {
            MenuCommand::Shell(_) => self
                .context_menu
                .open
                .as_ref()
                .and_then(|m| m.shell_session),
            MenuCommand::ShellPart { session, .. } => Some(session),
            _ => None,
        };
        self.release_shell_menus_but(keep);
        let Some(menu) = self.context_menu.open.take() else {
            return;
        };
        menu.dismiss_popups(cx);
        window.focus(&self.list_focus, cx);
        if self.archive_location.is_some() && self.run_archive_command(&command, window, cx) {
            cx.notify();
            return;
        }
        let targets = menu.targets;
        let direct_targets = menu.direct_targets;
        let pending_drop = self.pending_drop.take();
        match command {
            C::Tag(id) => {
                let paths = cx.update_global::<crate::tags::Tags, _>(|tags, _| {
                    tags.toggle(&targets, iris_core::tags::TagId(id));
                    targets
                        .into_iter()
                        .filter_map(|(p, _)| tags.items.get(&iris_core::path::key(&p)).map(|_| p))
                        .collect()
                });
                crate::tags::Tags::identify(paths, cx);
            }
            C::UndoTag => cx.update_global::<crate::tags::Tags, _>(|tags, _| tags.undo()),
            C::FindTag(id) => {
                if let Some(tag) = cx
                    .try_global::<crate::tags::Tags>()
                    .and_then(|s| s.list.iter().find(|t| t.id.0 == id))
                {
                    self.search_computer(format!("tag:{}", tag.name), window, cx);
                }
            }
            C::ShareFolder => {
                if let [(path, true)] = targets.as_slice() {
                    let path = path.clone();
                    crate::explorer::spawn_thread("sharing-sheet", move || {
                        crate::platform::sys::sharing_sheet(&path);
                    });
                }
            }
            C::Own(key) => crate::own_commands::confirm(key, targets, window, cx),
            C::DropMove | C::DropCopy => {
                if let Some(drop) = pending_drop
                    && let Some(dest) = drop.dest
                {
                    match drop.virtual_files {
                        Some(files) => self.drop_virtual_files(files, dest, cx),
                        // Held files are Iris's own copies: moved in either way.
                        None => self.transfer_paths(
                            drop.sources,
                            dest,
                            command == C::DropMove || drop.held,
                            cx,
                        ),
                    }
                }
            }
            C::AddToStart =>
            {
                #[cfg(windows)]
                if let Some(base) = crate::paths::roaming_root() {
                    let dest = base.join(r"Microsoft\Windows\Start Menu\Programs");
                    self.create_shortcuts(
                        targets.into_iter().map(|(path, _)| path).collect(),
                        dest,
                        cx,
                    );
                }
            }
            C::DropShortcut => {
                if let Some(drop) = pending_drop
                    && let Some(dest) = drop.dest
                {
                    self.create_shortcuts(drop.sources, dest, cx);
                }
            }
            C::DropRecycle | C::DropDelete => {
                if let Some(drop) = pending_drop {
                    self.delete_dropped(drop.sources, command == C::DropRecycle, window, cx);
                }
            }
            C::ArchiveExtractSelected | C::ArchiveTest | C::ArchiveSelectAll | C::ArchiveDelete => {
            }
            C::Open => self.open_targets(&targets, cx),
            C::ConvertVideos => {
                if targets
                    .iter()
                    .all(|(path, folder)| !folder && crate::video_conversion::is_video(path))
                {
                    cx.emit(ExplorerEvent::ConvertVideos(
                        targets.into_iter().map(|(path, _)| path).collect(),
                    ));
                }
            }
            C::OpenInSplit => {
                if let Some((path, true)) = targets.first() {
                    cx.emit(ExplorerEvent::OpenInSplit { path: path.clone() });
                }
            }
            C::OpenInNewTab => {
                if let Some((path, dir)) = targets.first().cloned() {
                    self.open_target_tab(path, dir, true, cx);
                }
            }
            C::ExtractToFolder | C::ExtractHere => {
                // Several selected: each in turn, in the order of the selection (#407).
                for (path, dir) in &targets {
                    if !dir && is_archive(path) {
                        self.extract_archive(path.clone(), command == C::ExtractHere, None, cx);
                    }
                }
            }
            C::Cut | C::Copy if direct_targets => {
                self.put_menu_targets_on_clipboard(&targets, command == C::Cut, cx);
            }
            C::Delete | C::DeleteForever if direct_targets => self.delete_dropped(
                targets.into_iter().map(|(path, _)| path).collect(),
                command == C::Delete,
                window,
                cx,
            ),
            C::Cut => self.cut_files(&CutFiles, window, cx),
            C::Copy => self.copy_files(&CopyFiles, window, cx),
            C::PasteShortcut => {
                let dest = match targets.as_slice() {
                    [(path, true)] => Some(path.clone()),
                    [] => self.current_path().map(std::path::Path::to_owned),
                    _ => None,
                };
                if let Some(dest) =
                    dest.filter(|p| p.is_absolute() && !iris_core::remote::is_remote(p))
                {
                    self.paste_shortcuts(dest, cx);
                }
            }
            C::ExtractPeer | C::CompressPeer => {
                if let Some(peer) = self
                    .pane
                    .peer
                    .clone()
                    .filter(|p| p.is_absolute() && !iris_core::remote::is_remote(p))
                {
                    if command == C::CompressPeer {
                        self.compress_into(&targets, peer, cx);
                    } else {
                        for (path, dir) in targets {
                            if !dir && is_archive(&path) {
                                self.extract_archive_to(
                                    path,
                                    peer.clone(),
                                    None,
                                    None,
                                    crate::archive_tools::NameEncoding::default(),
                                    None,
                                    cx,
                                );
                            }
                        }
                    }
                }
            }
            C::Paste => match targets.as_slice() {
                [(path, true)] => self.paste_into(path.clone(), cx),
                _ => self.paste_files(&PasteFiles, window, cx),
            },
            C::Rename => self.rename_file(&RenameFile, window, cx),
            C::BatchRename => self.open_batch_rename(window, cx),
            C::Delete => self.delete_files(&DeleteFiles, window, cx),
            C::DeleteForever => self.delete_permanently(&DeletePermanently, window, cx),
            C::NewFolder => self.new_folder(&NewFolder, window, cx),
            C::NewTextFile => self.new_text_file(cx),
            C::NewFolderIn | C::NewFileIn => {
                if let Some((path, true)) = targets.first() {
                    let kind = if command == C::NewFolderIn {
                        crate::explorer::ops::NewItem::Folder
                    } else {
                        crate::explorer::ops::NewItem::File
                    };
                    self.new_item_in(kind, path, cx);
                }
            }
            C::ShellNew(index) => {
                let dir = match targets.as_slice() {
                    [(path, true)] => Some(path.clone()),
                    _ => self.current_path().map(std::path::Path::to_path_buf),
                };
                if let Some(dir) = dir {
                    self.run_shell_new(dir, index, cx);
                }
            }
            C::SearchInFolder => {
                if let Some((path, true)) = targets.first().cloned() {
                    self.search_in_folder(path, window, cx);
                }
            }
            C::Undo => self.undo_file_op(&crate::explorer::UndoFileOp, window, cx),
            C::Redo => self.redo_file_op(&crate::explorer::RedoFileOp, window, cx),
            C::Refresh => self.refresh(&Refresh, window, cx),
            C::ViewDetails => self.view_details(&ViewDetails, window, cx),
            C::ViewIcons => self.show_icons(cx),
            C::ViewColumns => self.view_columns(&crate::explorer::ViewColumns, window, cx),
            C::SortBy(column) => self.pick_sort_column(column, cx),
            C::SortDirection(ascending) => self.pick_sort_direction(ascending, cx),
            C::ExpandAllGroups => self.expand_all_groups(cx),
            C::CollapseAllGroups => self.collapse_all_groups(cx),
            C::CopyPath => self.copy_paths(&targets),
            C::CopyPathPlain => self.copy_paths_styled(&targets, PathCopyStyle::Plain),
            C::CopyPathForwardSlash => {
                self.copy_paths_styled(&targets, PathCopyStyle::ForwardSlash);
            }
            C::CopyRelativePath => self.copy_relative_paths(&targets),
            C::CopyAddress => self.copy_address(&targets),
            C::EditAddress => self.start_edit_path(window, cx),
            C::ClearHistory => {
                crate::settings::SettingsStore::global(cx)
                    .update(cx, |s, cx| s.update(|st| st.recent.clear(), cx));
            }
            C::RevealInExplorer => self.reveal_in_explorer(&targets),
            C::KeepOnDevice | C::FreeUpSpace => {
                let pin = match (command, self.cloud_state(&targets)) {
                    (C::FreeUpSpace, _) => crate::shell::CloudPin::Free,
                    (_, Some(true)) => crate::shell::CloudPin::Default,
                    _ => crate::shell::CloudPin::Keep,
                };
                let paths: Vec<PathBuf> = targets.iter().map(|(p, _)| p.clone()).collect();
                let shell = Arc::clone(&self.services.shell);
                let tx = self.events_tx.clone();
                spawn_thread("cloud-pin", move || {
                    if let Err(e) = shell.set_cloud_pin(&paths, pin) {
                        let _ = tx.send(AppEvent::Notice(Err(t!(
                            "error.cloud_pin_failed",
                            error = e
                        )
                        .into_owned())));
                    }
                    // Done or not, some may have changed: their marks are read again.
                    let _ = tx.send(AppEvent::CloudPinned(paths));
                });
            }
            C::OpenTerminal => self.open_terminal(&targets),
            C::Compress => self.start_compress(&targets, cx),
            C::MoveToNewFolder => self.move_into_new_folder(cx),
            C::CopyToPeer | C::MoveToPeer => self.transfer_to_peer(command == C::MoveToPeer, cx),
            C::OpenInNewWindow => {
                if let Some((path, true)) = targets.first().cloned() {
                    crate::instance::open_new_window(Some(path));
                }
            }
            C::OpenWith(ix) => {
                let app = open_with_list(&SettingsStore::global(cx).read(cx).settings)
                    .into_iter()
                    .nth(ix)
                    .map(|a| a.exe);
                if let (Some((path, _)), Some(app)) = (targets.first().cloned(), app) {
                    crate::explorer::spawn_thread("open-with", move || {
                        if let Err(err) = std::process::Command::new(&app).arg(&path).spawn() {
                            log::warn!(
                                "failed to use {} to open {}: {err}",
                                app.display(),
                                path.display()
                            );
                        }
                    });
                }
            }
            C::Properties => {
                let mut targets = targets;
                // The background menu: the folder shown.
                if targets.is_empty()
                    && let Some(path) = self.current_path()
                {
                    targets.push((path.to_path_buf(), true));
                }
                self.open_properties(targets, cx);
            }
            // Windows' "Choose another app" dialog, with "Always", as Explorer opens it.
            C::ChooseApp => {
                if let Some((path, false)) = targets.first().cloned() {
                    self.choose_app(path, window);
                }
            }
            C::ToggleSearchNetwork => {
                if let Some((path, true)) = targets.first().cloned() {
                    if crate::global_search::is_network_path(&path) {
                        crate::global_search::toggle_network(path, cx);
                    } else {
                        crate::global_search::toggle_local_exclusion(path, cx);
                    }
                }
            }
            C::AddToShelf => self.add_paths_to_shelf(targets.clone(), cx),
            C::OpenFileLocation => {
                if let Some((path, false)) = targets.first().cloned() {
                    let shell = Arc::clone(&self.services.shell);
                    let tx = self.events_tx.clone();
                    spawn_thread("shortcut-target", move || {
                        let event = match shell.shortcut_target(&path) {
                            Some((target, _)) => AppEvent::RevealPath(target),
                            None => {
                                AppEvent::Notice(Err(t!("error.shortcut_no_target").into_owned()))
                            }
                        };
                        let _ = tx.send(event);
                    });
                }
            }
            C::GoToLinkTarget => {
                if let Some((path, _)) = targets.first().cloned() {
                    let fs = Arc::clone(&self.services.fs);
                    let tx = self.events_tx.clone();
                    spawn_thread("link-target", move || {
                        let event = match fs.read_link(&path) {
                            Ok(target) => AppEvent::RevealPath(target),
                            Err(error) => {
                                AppEvent::Notice(Err(
                                    t!("error.link_no_target", error = error).into_owned()
                                ))
                            }
                        };
                        let _ = tx.send(event);
                    });
                }
            }
            C::ToggleColumn(col) => {
                SettingsStore::global(cx).update(cx, |store, cx| {
                    store.update(
                        |st| {
                            if let Some(on) = col.setting(st) {
                                *on = !*on;
                            }
                        },
                        cx,
                    );
                });
            }
            C::ResetColumnOrder => {
                SettingsStore::global(cx).update(cx, |store, cx| {
                    store.update(|st| st.column_order.clear(), cx);
                });
            }
            C::ImportSettings => {
                if let Some((path, false)) = targets.first().cloned() {
                    cx.emit(ExplorerEvent::ImportSettings(path));
                }
            }
            // The same as the buttons in the pane row.
            C::ToggleSync => cx.emit(ExplorerEvent::ToggleSync),
            C::ToggleCompare => cx.emit(ExplorerEvent::ToggleCompare),
            C::SetBackground => {
                if let Some((path, false)) = targets.first().cloned() {
                    crate::settings::SettingsStore::global(cx).update(cx, |store, cx| {
                        store.update(|s| s.background_image = Some(path), cx);
                    });
                }
            }
            // Disabled rows like "Loading..."; never executed.
            C::DropCancel | C::MoreOptions | C::PinPending(_) => {}
            C::Shell(id) => {
                if let Some(session) = menu.shell_session {
                    self.invoke_shell_menu(
                        session,
                        id,
                        menu.position,
                        window,
                        targets.iter().map(|(p, _)| p.clone()).collect(),
                    );
                }
            }
            C::ShellPart { session, id } => {
                self.invoke_shell_menu(
                    session,
                    id,
                    menu.position,
                    window,
                    targets.iter().map(|(p, _)| p.clone()).collect(),
                );
            }
            #[cfg(feature = "plugins")]
            C::Plugin(index) | C::ToolbarPlugin(index) => {
                let surface = if matches!(command, C::Plugin(_)) {
                    Surface::ContextMenu
                } else {
                    Surface::Toolbar
                };
                if let Some(owner) = menu.owner {
                    let invocation = context_menu::Invocation {
                        owner,
                        view: cx.weak_entity(),
                        directory: menu.plugin_directory,
                        selection: targets,
                    };
                    let menu_windows: Vec<_> = menu
                        .popups
                        .iter()
                        .rev()
                        .filter_map(|popup| popup.state.window())
                        .collect();
                    // The click can arrive in a native submenu. Leave its input
                    // callback and close the menu windows before opening a form.
                    cx.spawn(async move |_, cx| {
                        cx.update(|cx| {
                            for handle in menu_windows {
                                let _ = handle.update(cx, |_, window, _| window.remove_window());
                            }
                            cx.defer(move |cx| {
                                context_menu::invoke(surface, index, invocation, cx);
                            });
                        });
                    })
                    .detach();
                }
            }
            C::SetFileFavorite(favorite) => {
                let favorites =
                    crate::home::FileFavorites::global(Arc::clone(&self.services.shell), cx);
                let paths = targets
                    .into_iter()
                    .filter_map(|(path, folder)| (!folder).then_some(path))
                    .collect();
                favorites.update(cx, |favorites, cx| favorites.set(paths, favorite, cx));
            }
            C::SetRecentExcluded(excluded) => {
                crate::home::set_recent_exclusions(targets, excluded, cx);
            }
            C::TogglePin => {
                let path = match targets.first() {
                    Some((path, true)) => Some(path.clone()),
                    Some(_) => None,
                    None => self.current_path().map(PathBuf::from),
                };
                if let Some(path) = path {
                    let places = Arc::clone(&self.places);
                    let mut went = None;
                    SettingsStore::global(cx).update(cx, |s, cx| {
                        s.update(|st| went = st.toggle_pin(&path, &places), cx);
                    });
                    if went == Some(crate::settings::PinPlace::List) {
                        self.notice.text = Some(t!("sidebar.pinned_to_list").into_owned());
                        crate::workspace::flash_pin(path);
                    }
                }
            }
        }
        cx.notify();
    }

    fn open_targets(&mut self, targets: &[(PathBuf, bool)], cx: &mut Context<Self>) {
        if let [(path, true)] = targets {
            self.navigate(path.clone(), iris_core::NavKind::New, cx);
            return;
        }
        // Multiple selection: open all files at once (#747). Only one folder could be entered,
        // so folders are ignored.
        let files = targets
            .iter()
            .filter(|(_, is_dir)| !is_dir)
            .map(|(path, _)| path.clone())
            .collect();
        self.open_files(files, cx);
    }

    pub(in crate::explorer) fn copy_paths(&self, targets: &[(PathBuf, bool)]) {
        self.copy_paths_styled(targets, PathCopyStyle::Quoted);
    }

    pub(in crate::explorer) fn copy_paths_styled(
        &self,
        targets: &[(PathBuf, bool)],
        style: PathCopyStyle,
    ) {
        let paths: Vec<PathBuf> = if targets.is_empty() {
            self.current_path()
                .map_or_default(|p| vec![p.to_path_buf()])
        } else {
            targets.iter().map(|(p, _)| p.clone()).collect()
        };
        if paths.is_empty() {
            return;
        }
        let count = paths.len();
        let text = format_copy_paths(&paths, style);
        let shell = Arc::clone(&self.services.shell);
        let tx = self.events_tx.clone();
        spawn_thread("copy-path", move || {
            let result = shell
                .set_clipboard_text(&text)
                .map(|()| tn!("notice.paths_copied", count).into_owned())
                .map_err(|e| e.to_string());
            let _ = tx.send(AppEvent::Notice(result));
        });
    }

    /// "Copy relative path" in the Details tree: each item's path below the folder shown
    /// (`src\ui\view.rs`), one per line and unquoted, like VS Code. Servers get `/`.
    fn copy_relative_paths(&self, targets: &[(PathBuf, bool)]) {
        let Some(here) = self.current_path() else {
            return;
        };
        let remote = iris_core::remote::is_remote(here);
        let lines: Vec<String> = targets
            .iter()
            .filter_map(|(path, _)| path.strip_prefix(here).ok())
            .map(|rel| {
                let rel = rel.display().to_string();
                if remote { rel.replace('\\', "/") } else { rel }
            })
            .collect();
        if lines.is_empty() {
            return;
        }
        let count = lines.len();
        let text = lines.join("\r\n");
        let shell = Arc::clone(&self.services.shell);
        let tx = self.events_tx.clone();
        spawn_thread("copy-relative-path", move || {
            let result = shell
                .set_clipboard_text(&text)
                .map(|()| tn!("notice.paths_copied", count).into_owned())
                .map_err(|e| e.to_string());
            let _ = tx.send(AppEvent::Notice(result));
        });
    }

    /// Path bar "Copy address": plain path without quotes; network locations as `\\server\share\…`.
    fn copy_address(&self, targets: &[(PathBuf, bool)]) {
        let Some(path) = targets
            .first()
            .map(|(p, _)| p.clone())
            .or_else(|| self.current_path().map(std::path::Path::to_path_buf))
        else {
            return;
        };
        let text = path.display().to_string();
        let shell = Arc::clone(&self.services.shell);
        let tx = self.events_tx.clone();
        spawn_thread("copy-address", move || {
            let result = shell
                .set_clipboard_text(&text)
                .map(|()| t!("notice.address_copied").into_owned())
                .map_err(|e| e.to_string());
            let _ = tx.send(AppEvent::Notice(result));
        });
    }

    /// Ctrl+Shift+C: same as the menu's "Copy as path" (quoted, one per line; current folder if
    /// nothing is selected).
    pub(in crate::explorer) fn copy_as_path(
        &mut self,
        _: &crate::explorer::CopyAsPath,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let targets = self.menu_targets();
        self.copy_paths(&targets);
        cx.notify();
    }

    pub(in crate::explorer) fn copy_path_plain_action(
        &mut self,
        _: &crate::explorer::CopyPathPlain,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let targets = self.menu_targets();
        self.copy_paths_styled(&targets, PathCopyStyle::Plain);
        cx.notify();
    }

    pub(in crate::explorer) fn copy_path_slash_action(
        &mut self,
        _: &crate::explorer::CopyPathForwardSlash,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let targets = self.menu_targets();
        self.copy_paths_styled(&targets, PathCopyStyle::ForwardSlash);
        cx.notify();
    }

    /// Creates a shortcut in `dest` for each of `sources` in the background. The watcher updates
    /// the list.
    pub(crate) fn create_shortcuts(
        &mut self,
        sources: Vec<PathBuf>,
        dest: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let shell = Arc::clone(&self.services.shell);
        let tx = self.events_tx.clone();
        crate::explorer::spawn_thread("create-shortcuts", move || {
            if let Err(err) = shell.create_shortcuts(&sources, &dest) {
                let _ = tx.send(crate::explorer::AppEvent::Notice(Err(t!(
                    "dnd.shortcut_failed",
                    error = err
                )
                .into_owned())));
            }
        });
        cx.notify();
    }

    /// Opens a terminal in the selected folder, or the current one if nothing is selected.
    pub(crate) fn open_terminal(&self, targets: &[(PathBuf, bool)]) {
        let dir = match targets.first() {
            Some((p, true)) => p.clone(),
            Some((_, false)) => return,
            None => match self.current_path() {
                Some(p) => p.to_path_buf(),
                None => return,
            },
        };
        let shell = Arc::clone(&self.services.shell);
        let tx = self.events_tx.clone();
        spawn_thread("terminal", move || {
            if let Err(e) = shell.open_terminal(&dir) {
                let _ = tx.send(AppEvent::Notice(Err(t!(
                    "error.terminal_failed",
                    error = e
                )
                .into_owned())));
            }
        });
    }

    /// Windows' own "Open with" dialog for `path`, owned by this window.
    pub(crate) fn choose_app(&self, path: PathBuf, window: &Window) {
        let shell = Arc::clone(&self.services.shell);
        let owner = Self::owner_from(window);
        let tx = self.events_tx.clone();
        crate::explorer::spawn_thread("choose-app", move || {
            if let Err(err) = shell.choose_app(&path, owner) {
                let name = path
                    .file_name()
                    .map_or_default(|n| n.to_string_lossy().into_owned());
                let _ = tx.send(crate::explorer::AppEvent::Notice(Err(t!(
                    "error.open_failed",
                    name = name,
                    error = err
                )
                .into_owned())));
            }
        });
    }

    fn reveal_in_explorer(&self, targets: &[(PathBuf, bool)]) {
        let (path, select) = match targets.first() {
            Some((p, _)) => (p.clone(), true),
            None => match self.current_path() {
                Some(p) => (p.to_path_buf(), false),
                None => return,
            },
        };
        let shell = Arc::clone(&self.services.shell);
        let tx = self.events_tx.clone();
        spawn_thread("reveal", move || {
            if let Err(e) = shell.reveal_in_explorer(&path, select) {
                let _ = tx.send(AppEvent::Notice(Err(
                    t!("error.reveal_failed", error = e).into_owned()
                )));
            }
        });
    }

    /// Runs one of Windows Explorer's startup-cached "New" (`ShellNew`) entries inside `dir`.
    /// When a file is created directly on disk, refreshes `dir`, selects it, starts inline rename,
    /// and pushes an undo entry.
    fn run_shell_new(&mut self, dir: PathBuf, index: usize, cx: &mut Context<Self>) {
        let shell = Arc::clone(&self.services.shell);
        // Only empty documents can be created by NewItem without losing template data.
        if !SettingsStore::global(cx).read(cx).settings.fast_create
            && let Some(item) = shell.shell_new_items().get(index)
            && matches!(item.action, crate::shell::ShellNewAction::NullFile)
        {
            self.new_shell_document(dir, item, cx);
            return;
        }
        let tx = self.events_tx.clone();
        let new_prefix = t!("menu.new").into_owned();
        spawn_thread("shell-new", move || {
            match shell.create_shell_new(&dir, index, &new_prefix) {
                Ok(Some(created)) => {
                    let follow = crate::explorer::ops::OpFollowUp::for_shell_new(dir, created);
                    let _ = tx.send(AppEvent::OpFinished {
                        verb: "op.new_file",
                        result: Ok(crate::shell::OpOutcome::Done),
                        follow: Box::new(follow),
                    });
                }
                Ok(None) => {}
                Err(e) => {
                    let _ = tx.send(AppEvent::Notice(Err(t!(
                        "error.system_menu_failed",
                        error = e
                    )
                    .into_owned())));
                }
            }
        });
    }

    /// Iris's own Properties window for `targets` (full path, whether it is a folder).
    pub(crate) fn open_properties(&self, targets: Vec<(PathBuf, bool)>, cx: &mut Context<Self>) {
        let services = self.services.clone();
        // Opened once the menu or key press that asked for it is done with this window.
        cx.defer(move |cx| {
            crate::properties::open(services, targets, cx);
        });
    }
}

/// How clipboard path copying formats one or more paths.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::explorer) enum PathCopyStyle {
    /// Windows Explorer style: each path wrapped in double quotes.
    Quoted,
    /// Raw path without quotes.
    Plain,
    /// Raw path without quotes, using forward slashes (`/`).
    ForwardSlash,
}

/// Formats `paths` for the clipboard using `style`, separated by CRLF on Windows lines.
pub(super) fn format_copy_paths(paths: &[PathBuf], style: PathCopyStyle) -> String {
    paths
        .iter()
        .map(|p| {
            let raw = p.display().to_string();
            match style {
                PathCopyStyle::Quoted => format!("\"{raw}\""),
                PathCopyStyle::Plain => raw,
                PathCopyStyle::ForwardSlash => raw.replace('\\', "/"),
            }
        })
        .collect::<Vec<_>>()
        .join("\r\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_copy_paths_supports_quoted_plain_and_forward_slashes() {
        let single = [PathBuf::from(r"C:\Users\Alice\docs\file name.txt")];
        assert_eq!(
            format_copy_paths(&single, PathCopyStyle::Quoted),
            r#""C:\Users\Alice\docs\file name.txt""#
        );
        assert_eq!(
            format_copy_paths(&single, PathCopyStyle::Plain),
            r"C:\Users\Alice\docs\file name.txt"
        );
        assert_eq!(
            format_copy_paths(&single, PathCopyStyle::ForwardSlash),
            "C:/Users/Alice/docs/file name.txt"
        );

        let multi = [PathBuf::from(r"C:\a\one.txt"), PathBuf::from(r"D:\b\two")];
        assert_eq!(
            format_copy_paths(&multi, PathCopyStyle::Quoted),
            "\"C:\\a\\one.txt\"\r\n\"D:\\b\\two\""
        );
        assert_eq!(
            format_copy_paths(&multi, PathCopyStyle::Plain),
            "C:\\a\\one.txt\r\nD:\\b\\two"
        );
        assert_eq!(
            format_copy_paths(&multi, PathCopyStyle::ForwardSlash),
            "C:/a/one.txt\r\nD:/b/two"
        );
    }
}
