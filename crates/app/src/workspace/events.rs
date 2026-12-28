//! What a pane asks of its window: its events, signing in to network and remote folders, and a
//! path bar folder's menu.

use std::path::{Path, PathBuf};

use gpui::{Context, Entity, Window};
use iris_core::NavKind;

use super::{Workspace, home, sidebar};
use crate::explorer::{Explorer, ExplorerEvent};
use crate::net_dialog::NetDialogKind;
use crate::settings::SettingsStore;

/// Where to reopen `asked` after signing in at `signed_in`: the same folder, but with the user
/// that signed in when it is on the same server and typed without that user (an address like
/// `http://host/` has no password saved under it, so asking again would never end).
pub(crate) fn reopen_path_after_sign_in(asked: PathBuf, signed_in: &Path) -> PathBuf {
    use iris_core::remote::RemoteUrl;
    let (Some(url), Some(done)) = (
        RemoteUrl::from_path(&asked),
        RemoteUrl::from_path(signed_in),
    ) else {
        return asked;
    };
    if url.scheme != done.scheme
        || url.host != done.host
        || url.port != done.port
        || url.user == done.user
    {
        return asked;
    }
    RemoteUrl {
        user: done.user,
        ..url
    }
    .to_path()
}

impl Workspace {
    /// A remote folder needs a login: asks for it, with the key file saved for that server.
    fn remote_login(
        &mut self,
        path: &Path,
        view: &Entity<Explorer>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key_file = iris_core::remote::RemoteUrl::from_path(path).and_then(|url| {
            SettingsStore::global(cx)
                .read(cx)
                .settings
                .remote_places
                .iter()
                .filter_map(|p| Some((iris_core::remote::RemoteUrl::from_path(&p.url)?, p)))
                .find(|(saved, _)| saved.same_origin(&url))
                .and_then(|(_, p)| p.key_file.clone())
        });
        self.open_net_dialog(
            NetDialogKind::RemoteLogin {
                url: path.to_path_buf(),
                key_file,
            },
            Some((view.clone(), path.to_path_buf())),
            window,
            cx,
        );
    }

    /// Right-click on a folder of a path bar: the sidebar's menu for it (#257). A drive or share
    /// root is the place itself, with its own rows.
    fn show_folder_menu(
        &mut self,
        path: &Path,
        position: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        let depth = usize::from(path.parent().is_some());
        let items = self.folder_menu(path, sidebar::MenuFor::Tree { depth }, cx);
        self.open_sidebar_menu(position, items, cx);
    }

    /// A pane arrived at a folder: the timeline, Recent, remembered places.
    fn on_navigated(
        &mut self,
        source: &Entity<Explorer>,
        (tab_ix, pane_ix): (usize, usize),
        path: &Path,
        (stepped, kind): (bool, NavKind),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if stepped {
            self.note_navigation(source.entity_id(), cx);
        }
        // A page that gave way to this folder had the keyboard focus: the list takes it back, or
        // Alt+Left and Alt+Right would find nothing to act on. A step of the history lands here
        // before the page is dropped by a frame, and its focus handle may live on, so drop what
        // this arrival made stale first and move the focus whatever it is on now.
        let stepped_by_history = matches!(
            kind,
            NavKind::Back | NavKind::Forward | NavKind::Jump { .. }
        );
        if stepped_by_history && self.active_view().entity_id() == source.entity_id() {
            self.recycle_follow_navigation(window, cx);
            self.home_follow_navigation(cx);
            if !self.page_shown() {
                self.focus_active(window, cx);
            }
        } else if kind != NavKind::Refresh
            && window.focused(cx).is_none()
            && self.active_view().entity_id() == source.entity_id()
        {
            self.focus_active(window, cx);
        }
        self.history_landed(source.entity_id(), kind, cx);
        crate::search_history::SearchHistory::record(path, true, cx);
        SettingsStore::global(cx).update(cx, |s, cx| {
            s.update(
                |st| {
                    st.remember(path);
                    st.remember_share(path);
                },
                cx,
            );
        });
        self.pane_navigated(tab_ix, pane_ix, path, cx);
    }

    /// History stepped onto a page, or off one back to the folder under it.
    fn on_history_page(
        &mut self,
        source: &Entity<Explorer>,
        event: &ExplorerEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let kind = match event {
            ExplorerEvent::PageShown { page, kind } => {
                self.show_history_page(source, *page, window, cx);
                *kind
            }
            ExplorerEvent::PageHidden { kind } => {
                self.hide_pages_of(source, window, cx);
                *kind
            }
            _ => return,
        };
        self.history_landed(source.entity_id(), kind, cx);
    }

    /// A remote folder changed (servers send no change notifications): every pane showing it
    /// relists, but `except`: the pane that told us, which has relisted itself.
    pub(crate) fn reload_remote(
        &self,
        path: &Path,
        except: Option<&Entity<Explorer>>,
        cx: &mut Context<Self>,
    ) {
        let views: Vec<_> = self
            .tabs
            .iter()
            .flat_map(|t| t.panes.iter().map(|p| p.view.clone()))
            .filter(|view| except != Some(view))
            .collect();
        for view in views {
            view.update(cx, |v, cx| v.reload_if_showing(path, cx));
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "dispatches explorer events to the workspace"
    )]
    pub(super) fn on_explorer_event(
        &mut self,
        source: &Entity<Explorer>,
        event: &ExplorerEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((tab_ix, pane_ix)) = self.locate(source) else {
            return;
        };
        match event {
            ExplorerEvent::ConvertVideos(files) => self.show_video_conversion(files, window, cx),
            ExplorerEvent::OpenArchive(path) => {
                if tab_ix != self.active || pane_ix != self.tabs[tab_ix].active_pane {
                    self.activate_pane(tab_ix, pane_ix, window, cx);
                }
                self.open_archive(path.clone(), window, cx);
            }
            ExplorerEvent::OpenInNewTab { path, activate } => {
                self.open_child_tab(tab_ix, path.clone(), *activate, window, cx);
            }
            ExplorerEvent::OpenInSplit { path } => {
                self.open_in_split(tab_ix, pane_ix, path.clone(), window, cx);
            }
            ExplorerEvent::LockedNav { path, select } => {
                self.open_child_tab(tab_ix, path.clone(), true, window, cx);
                if !select.is_empty() {
                    self.active_view()
                        .update(cx, |e, cx| e.select_in_folder(path, select.clone(), cx));
                }
            }
            ExplorerEvent::LockedNewItem { dir, kind } => {
                self.open_child_tab(tab_ix, dir.clone(), true, window, cx);
                let (dir, kind) = (dir.clone(), *kind);
                self.active_view()
                    .update(cx, |e, cx| e.create_on_arrival(kind, dir, cx));
            }
            ExplorerEvent::ToggleSplit => {
                if self.tabs[tab_ix].is_split() {
                    self.unsplit(tab_ix, window, cx);
                } else {
                    let path = source
                        .read(cx)
                        .display_path()
                        .map_or_else(home, Path::to_path_buf);
                    let path = self
                        .archive_tab(source.entity_id())
                        .and_then(|a| a.path.parent())
                        .map_or(path, Path::to_path_buf);
                    self.split(tab_ix, path, window, cx);
                }
            }
            ExplorerEvent::Activated => self.activate_pane(tab_ix, pane_ix, window, cx),
            // The question is drawn over the pane that asks: its tab comes forward (#642).
            ExplorerEvent::ConflictAsked if tab_ix != self.active => {
                self.activate_pane(tab_ix, pane_ix, window, cx);
            }
            ExplorerEvent::ConflictAsked => {}
            // A slow reply in another tab must not take focus or replace a password being typed.
            ExplorerEvent::NetLogin(_)
                if self.active_view() != source || self.dialogs.net().is_some() => {}
            ExplorerEvent::NetLogin(path) if iris_core::remote::is_remote(path) => {
                self.remote_login(path, source, window, cx);
            }
            ExplorerEvent::ArchivePassword(ask) => self.ask_password(source, ask, window, cx),
            ExplorerEvent::NetLogin(path) => {
                // The pane that asked (`locate` found it at tab_ix, pane_ix) reopens the path.
                let view = Some(source.clone());
                // Log in to the share root (\\server\share), not a folder below it.
                let share = iris_core::net::share_root(path).unwrap_or_else(|| path.clone());
                self.open_net_dialog(
                    NetDialogKind::Login { share },
                    view.map(|v| (v, path.clone())),
                    window,
                    cx,
                );
            }
            // Record once per real navigation. Doing this in observe would make two panes trigger each other via settings.
            ExplorerEvent::PageShown { .. } | ExplorerEvent::PageHidden { .. } => {
                self.on_history_page(source, event, window, cx);
            }
            // In a pane not looked at, the folder under the page shows, as when a page closes.
            ExplorerEvent::PageBack(page) => {
                if self.active_view().entity_id() == source.entity_id() && !self.page_shown() {
                    self.show_history_page(source, *page, window, cx);
                }
            }
            // The bin is the page with a listing of its own to read again.
            ExplorerEvent::RefreshPage(page) => {
                if *page == iris_core::NavPage::RecycleBin {
                    self.recycle_reload(source, cx);
                }
            }
            ExplorerEvent::OpenHome => self.open_home(false, window, cx),
            ExplorerEvent::PathFromHome(path) => self.path_from_home(source, path, window, cx),
            ExplorerEvent::NavigationHistory(position) => {
                self.open_navigation_history(source, *position, cx);
            }
            ExplorerEvent::ToolbarBack => {
                if !self.archive_back(window, cx) {
                    self.go_in_history(true, window, cx);
                }
            }
            ExplorerEvent::ToolbarForward => {
                if !self.archive_forward(window, cx) {
                    self.go_in_history(false, window, cx);
                }
            }
            ExplorerEvent::OpenRecycledItem(id) => {
                self.open_recycle(true, window, cx);
                if let Some(page) = &self.pages.recycle {
                    page.view
                        .update(cx, |bin, cx| bin.reveal_result(id.clone(), cx));
                }
            }
            ExplorerEvent::OpenArchiveAt(path, member) => {
                if tab_ix != self.active || pane_ix != self.tabs[tab_ix].active_pane {
                    self.activate_pane(tab_ix, pane_ix, window, cx);
                }
                self.open_archive_at(path.clone(), member.clone(), window, cx);
            }
            ExplorerEvent::OpenSearchSettings => self.open_search_settings(window, cx),
            ExplorerEvent::AddressTabs => {
                let tabs = self
                    .tabs
                    .iter()
                    .filter(|tab| tab.id != self.tabs[tab_ix].id)
                    .map(|tab| {
                        let view = tab.view().read(cx);
                        crate::explorer::TabLocation {
                            id: tab.id,
                            title: view.tab_title(),
                            path: view.display_path().map(PathBuf::from),
                        }
                    })
                    .collect();
                source.update(cx, |view, _| view.set_address_tabs(tabs));
            }
            ExplorerEvent::AddressTab(id) => {
                if let Some(index) = self.tabs.iter().position(|tab| tab.id == *id) {
                    self.activate(index, window, cx);
                }
            }
            ExplorerEvent::AddressSearchFromPage => {
                if self.active_view() == source && self.page_shown() {
                    self.clear_pages_here();
                    let view = source.read(cx);
                    window.focus(&gpui::Focusable::focus_handle(view, cx), cx);
                    cx.notify();
                }
            }
            ExplorerEvent::Navigated {
                path,
                stepped,
                kind,
            } => self.on_navigated(
                source,
                (tab_ix, pane_ix),
                path,
                (*stepped, *kind),
                window,
                cx,
            ),
            ExplorerEvent::ToggleSync => self.toggle_sync(tab_ix, cx),
            ExplorerEvent::RenamePlace(path) => self.rename_shown_place(path, window, cx),
            ExplorerEvent::FolderMenu { path, position } => {
                self.show_folder_menu(path, *position, cx);
            }
            ExplorerEvent::ToggleCompare => self.toggle_compare(tab_ix, cx),
            ExplorerEvent::FolderRescanned(dir) => self.refresh_tree_folder(dir, cx),
            ExplorerEvent::RemoteChanged(path) => self.reload_remote(path, Some(source), cx),
            #[cfg(test)]
            ExplorerEvent::WindowMenu(position) => self.open_window_menu(*position, window, cx),
            ExplorerEvent::ImportSettings(path) => {
                self.import_settings_from_menu(path.clone(), window, cx);
            }
            ExplorerEvent::FocusOtherPane => {
                self.activate_pane(tab_ix, 1 - pane_ix.min(1), window, cx);
            }
            ExplorerEvent::StepStop(forward) => {
                self.step_stop(*forward, window, cx);
            }
            ExplorerEvent::Arrived { dir, names } => {
                self.select_arrived_beside(tab_ix, pane_ix, dir, names, cx);
            }
            ExplorerEvent::GestureAction(action) => {
                use crate::settings::GestureAction as A;
                match action {
                    A::NewTab => self.new_tab(&super::NewTab, window, cx),
                    A::CloseTab => self.close_tab(tab_ix, window, cx),
                    A::ReopenTab => self.reopen_closed_tab(&super::ReopenClosedTab, window, cx),
                    A::PrevTab => self.prev_tab(&super::PrevTab, window, cx),
                    A::NextTab => self.next_tab(&super::NextTab, window, cx),
                    A::ToggleSplit => {
                        if self.tabs[tab_ix].is_split() {
                            self.unsplit(tab_ix, window, cx);
                        } else {
                            let path = source
                                .read(cx)
                                .display_path()
                                .map_or_else(home, Path::to_path_buf);
                            self.split(tab_ix, path, window, cx);
                        }
                    }
                    A::GoHome => self.open_home(false, window, cx),
                    _ => {}
                }
            }
        }
    }

    /// A copy or move from pane `pane_ix` landed in `dir`: if the other side of the split shows
    /// it, select the items there, so Copy to/Move to and drags across show their result.
    fn select_arrived_beside(
        &self,
        tab_ix: usize,
        pane_ix: usize,
        dir: &Path,
        names: &[std::sync::Arc<str>],
        cx: &mut Context<Self>,
    ) {
        let others: Vec<Entity<Explorer>> = self.tabs[tab_ix]
            .panes
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != pane_ix)
            .map(|(_, p)| p.view.clone())
            .collect();
        for view in others {
            view.update(cx, |e, cx| {
                if e.current_path() == Some(dir) {
                    e.select_arrived(names.to_vec(), cx);
                }
            });
        }
    }
}

#[cfg(test)]
mod sign_in_reopen_tests {
    use super::reopen_path_after_sign_in as reopen;
    use std::path::PathBuf;

    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    #[test]
    fn fills_in_the_user_that_signed_in() {
        let done = p("http://arke@127.0.0.1:63110");
        assert_eq!(
            reopen(p("http://127.0.0.1:63110/docs/a"), &done),
            p("http://arke@127.0.0.1:63110/docs/a")
        );
        assert_eq!(
            reopen(p("http://127.0.0.1:63110"), &done),
            p("http://arke@127.0.0.1:63110")
        );
        assert_eq!(
            reopen(p("http://other@127.0.0.1:63110/docs"), &done),
            p("http://arke@127.0.0.1:63110/docs")
        );
    }

    #[test]
    fn leaves_everything_else_alone() {
        let done = p("http://arke@127.0.0.1:63110/x");
        for same in [
            "http://arke@127.0.0.1:63110/docs",
            "http://127.0.0.1:63111/docs",
            "https://127.0.0.1:63110/docs",
            "http://example.com:63110/docs",
            r"\\server\share\docs",
            r"C:\docs",
        ] {
            assert_eq!(reopen(p(same), &done), p(same), "{same}");
        }
    }
}
