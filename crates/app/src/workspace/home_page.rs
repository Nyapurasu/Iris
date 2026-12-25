//! Home page. Opened from the top of the sidebar and replaces the panes, like the Recycle Bin page.
//! The page itself is in `home.rs`; this handles open/close, the top bar, and yielding on navigation.

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, Subscription, Window, div, prelude::*, px,
};
use rust_i18n::t;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use super::Workspace;
use crate::a11y::A11yExt as _;
use crate::assets::Icon;
use crate::home::{Favorite, HomeEvent, HomePage};
use crate::settings::SettingsStore;
use crate::theme;

pub(super) struct HomeView {
    pub(super) view: Entity<HomePage>,
    /// Tab that owns the page.
    pub(super) owner: super::pages::Owner,
    _events: Subscription,
}

type HomeSyncState = (
    Entity<HomePage>,
    Arc<[crate::shell::Place]>,
    Vec<Favorite>,
    Vec<(String, Vec<Favorite>)>,
);

/// The favorites as the sidebar's tiles show them: same list and order, a name of its own first
/// (#259), otherwise the place's (mapped drives keep their custom name) or the folder's; same icons.
fn sidebar_favorites(places: &[crate::shell::Place], cx: &mut App) -> Vec<Favorite> {
    super::sidebar::favorite_tiles(places, cx)
}

fn sidebar_favorite_groups(
    places: &[crate::shell::Place],
    cx: &App,
) -> Vec<(String, Vec<Favorite>)> {
    super::sidebar::favorite_groups_resolved(places, cx)
}

/// The Home row at the top of the sidebar.
impl super::sidebar::Sidebar {
    /// Sidebar Home button. Shows as selected while open; clicking again closes it. `None` while
    /// Home is hidden (#323): a right click on it offers that.
    pub(super) fn render_home_button(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        use crate::settings::SidebarSection;
        if self.section_hidden_live(SidebarSection::Home, cx) {
            return None;
        }
        let open = self.props.home_open;
        // The shared caption is followed by the toolbar. Align the Home glyph and label to
        // the address field's center, including at compact density.
        let lead = ((theme::h_ctx() - theme::h_row_side()) / 2.).max(px(0.));
        let row = div()
            .id("open-home")
            .debug_selector(|| "open-home".to_owned())
            .a11y(gpui::Role::Link, t!("home.title"))
            .relative()
            .flex_none()
            .h(theme::h_row_side())
            .mt(lead)
            // The places and tabs' left edge, so its icon and text line up with theirs (#686).
            .ml(theme::s_12())
            .mr(theme::s_8())
            .mb(theme::s_4())
            .pl(theme::s_8())
            .flex()
            .items_center()
            .gap(theme::s_8())
            .rounded(theme::r_8())
            .cursor_pointer()
            .when(open, |d| {
                let glide = &self.places_glide;
                let fill = theme::selection();
                d.text_color(theme::text())
                    .when(self.props.vertical || !glide.moving(), |d| d.bg(fill))
                    .when(!self.props.vertical, |d| {
                        d.child(glide.mark(crate::motion::Look {
                            fill,
                            line: None,
                            radius: theme::r_8(),
                        }))
                    })
            })
            .when(!open, |d| {
                d.text_color(theme::text_muted())
                    .hover(|s| s.bg(theme::sidebar_hover()).text_color(theme::text()))
            })
            .child(
                self.window_home_icon(theme::icon(), cx)
                    .or_else(|| crate::media::stock_place_icon(Icon::KfHome, theme::icon()))
                    .map_or_else(
                        || crate::media::icon_placeholder(theme::icon()),
                        |image| {
                            #[cfg(test)]
                            self.rendered_home_win_icon.set(true);
                            crate::media::icon_element(image, theme::icon())
                        },
                    ),
            )
            .child(t!("home.title").into_owned())
            .on_click(self.on_window(move |this, e: &ClickEvent, window, cx| {
                // Home while it is shown stays: closing it would close the tab that was
                // opened for it (#581), and File Explorer's Home doesn't toggle either.
                if !this.ctrl_clicked_page(super::pages::PageKind::Home, e.modifiers(), window, cx) {
                    this.open_home(false, window, cx);
                }
            }))
            // Middle click opens it in a new tab behind.
            .on_mouse_down(
                gpui::MouseButton::Middle,
                self.on_window(|this, e: &gpui::MouseDownEvent, window, cx| {
                    this.open_page_in_background(super::pages::PageKind::Home, e.modifiers.control, window, cx);
                }),
            )
            .on_mouse_down(
                gpui::MouseButton::Right,
                self.on_window(|this, e: &gpui::MouseDownEvent, _, cx| {
                    let items = super::sidebar::section_menu(SidebarSection::Home, cx);
                    this.open_sidebar_menu(e.position, items, cx);
                }),
            );
        Some(self.editable_section(SidebarSection::Home, row))
    }
}

impl Workspace {
    pub(super) fn focus_virtual_search(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(home) = self.page_focus(cx) else {
            return false;
        };
        let view = self.active_view().clone();
        view.update(cx, |view, cx| {
            view.edit_path_on_home(home, window, cx);
            view.focus_address_search(window, cx);
        });
        true
    }

    /// The Home page the active tab shows. Each tab that shows Home has its own page (#530).
    pub(super) fn home_here(&self) -> Option<&HomeView> {
        self.pages.homes.iter().find(|p| self.shows(&p.owner))
    }

    /// Whether the active tab is showing Home.
    pub(super) fn home_open(&self) -> bool {
        self.home_here().is_some()
    }

    /// Removes the Home page the active tab shows and returns it.
    pub(super) fn take_home_here(&mut self) -> Option<HomeView> {
        let ix = self.pages.homes.iter().position(|p| self.shows(&p.owner))?;
        Some(self.pages.homes.remove(ix))
    }

    /// Whether tab `ix` shows Home (one of its panes owns a Home page).
    pub(super) fn tab_has_home(&self, ix: usize) -> bool {
        self.pages
            .homes
            .iter()
            .any(|p| self.tab_of(&p.owner) == Some(ix))
    }

    /// A new window opened for a folder another program (File Explorer) was asked to show: the
    /// folder is already loading; select what it was asked to select, or show Home / the Recycle Bin.
    pub(crate) fn show_taken_over(
        &mut self,
        target: iris_core::takeover::Target,
        select: Vec<std::sync::Arc<str>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use iris_core::takeover::Target;
        match target {
            // With nothing to select the folder may be in already (`Self::list_in_first_frame`);
            // with something it is still on its way.
            Target::Folder(_) => {
                self.active_view()
                    .update(cx, |explorer, _| explorer.select_on_arrival(select));
            }
            Target::Home => self.open_home_as(false, true, window, cx),
            Target::RecycleBin => self.open_recycle(false, window, cx),
        }
    }

    /// Tab or Shift+Tab inside the Home page: on to its next or previous section. `false` when
    /// the page has none left, so the keyboard goes on to the rest of the window.
    pub(super) fn home_tab_section(&self, forward: bool, cx: &mut Context<Self>) -> bool {
        self.home_here()
            .is_some_and(|p| p.view.update(cx, |home, cx| home.tab_section(forward, cx)))
    }

    /// Tab or Shift+Tab brings the keyboard to the Home page: its first or last section.
    pub(super) fn home_enter(&self, forward: bool, cx: &mut Context<Self>) {
        if let Some(p) = self.home_here() {
            p.view.update(cx, |home, cx| home.enter(forward, cx));
        }
    }

    /// Something was typed in Home's search box: Home gives way in this tab, even one opened for
    /// it (results show where the search began, as on File Explorer's Home), and the folder under
    /// it searches `scope` with the keyboard in its box to go on typing (#559). Back returns to
    /// Home.
    fn search_from_home(
        &mut self,
        scope: crate::explorer::scope::Scope,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.take_home_here().is_none() {
            return;
        }
        self.focus_active(window, cx);
        let view = self.active_view().clone();
        view.update(cx, |e, cx| e.search_from_page(scope, text, window, cx));
        cx.notify();
    }

    pub(super) fn home_focus(&self, cx: &App) -> Option<gpui::FocusHandle> {
        use gpui::Focusable as _;
        self.home_here().map(|p| p.view.focus_handle(cx))
    }

    /// Switches to the tab that already has it open, otherwise opens it in a new or the current tab.
    pub(super) fn open_home(&mut self, new_tab: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.open_home_as(new_tab, new_tab, window, cx);
    }

    /// Ctrl+T (and the New tab buttons) set to Home: always a new tab with Home, even when Home
    /// is already open somewhere. Every tab has its own Home page, so the others stay as they are.
    pub(super) fn open_home_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_home_fresh(true, true, window, cx);
    }

    /// [`Self::open_home`]; `start`: Home is where the tab starts (a new window or tab, or Home
    /// at startup), so nothing comes before it in the history.
    pub(super) fn open_home_as(
        &mut self,
        new_tab: bool,
        start: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Home in another tab is gone to; Home in the other side of this split tab isn't: going
        // there changed nothing, and this side is the one Home was asked for (#1031).
        let existing = self
            .home_here()
            .or_else(|| {
                self.pages
                    .homes
                    .iter()
                    .find(|p| self.tab_of(&p.owner) != Some(self.active))
            })
            .map(|p| p.owner.clone());
        if self.go_to_page(existing.as_ref(), window, cx) {
            return;
        }
        // A pinned tab keeps its folder: Home gets a tab of its own, as a folder does (#1558).
        let new_tab = new_tab || self.active_keeps_folder(cx);
        self.open_home_fresh(new_tab, start || new_tab, window, cx);
    }

    /// Shows Home in a new tab or the active one, whether or not another tab shows it.
    pub(super) fn open_home_fresh(
        &mut self,
        new_tab: bool,
        start: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if new_tab {
            self.open_page_tab(window, cx);
        } else {
            self.clear_pages_here();
        }
        self.show_home(new_tab, window, cx);
        let view = self.active_view().clone();
        if view.update(cx, |e, _| e.enter_page(iris_core::NavPage::Home, start)) {
            self.note_navigation(view.entity_id(), cx);
        }
    }

    /// Esc during a drag: a favorite card being dragged on a Home page goes back with the others
    /// to where they were.
    pub(super) fn cancel_home_card_drags(&self, cx: &mut Context<Self>) {
        for home in &self.pages.homes {
            home.view
                .update(cx, super::super::home::HomePage::cancel_card_drag);
        }
    }

    /// Shows the Home page over the active tab (`new_tab`: the tab was opened for it). The
    /// history is the caller's: this only draws the page.
    pub(super) fn show_home(&mut self, new_tab: bool, window: &mut Window, cx: &mut Context<Self>) {
        let shell = Arc::clone(&self.services.shell);
        // Its drives are those read last: one may have gone since without a notice (#1782).
        crate::drive_check::check(&shell, cx);
        let places = Arc::clone(&self.active_view().read(cx).places);
        let shares = SettingsStore::global(cx)
            .read(cx)
            .settings
            .net_places
            .clone();
        let favorites = sidebar_favorites(&places, cx);
        let favorite_groups = sidebar_favorite_groups(&places, cx);
        let under = crate::spring::Target::Explorer(self.active_view().downgrade());
        let view = cx.new(|cx| {
            let mut page = HomePage::new(shell, places, favorites, shares, window, cx);
            page.set_favorite_groups(favorite_groups);
            page.set_drop_tab(under);
            page
        });
        let events = cx.subscribe_in(&view, window, Self::on_home_event);
        let owner = self.owner_here(new_tab, cx);
        // One page per tab: a page this tab already has is replaced.
        self.pages.homes.retain(|p| p.owner.view != owner.view);
        self.pages.homes.push(HomeView {
            view,
            owner,
            _events: events,
        });
        self.focus_active(window, cx);
        cx.notify();
    }

    fn on_home_event(
        &mut self,
        home: &Entity<HomePage>,
        event: &HomeEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate_home_side(home, window, cx);
        // Right click on a card or a recent file: its menu, Home stays.
        match event {
            HomeEvent::PlaceMenu { path, position } => {
                let items = self.tree_menu(path, 0, cx);
                self.open_sidebar_menu(*position, items, cx);
                return;
            }
            HomeEvent::FavoriteMenu { path, position } => {
                let items = self.folder_menu(path, super::sidebar::MenuFor::HomeFavorite, cx);
                self.open_sidebar_menu(*position, items, cx);
                return;
            }
            HomeEvent::RenameCard { path, favorite } => {
                if *favorite {
                    self.start_favorite_rename(path, window, cx);
                } else {
                    self.start_place_rename(path, window, cx);
                }
                return;
            }
            HomeEvent::FilterMenu { control, selected } => {
                use super::sidebar::SidebarAction;
                let items = crate::home::QuickFilter::ALL
                    .into_iter()
                    .map(|choice| {
                        (
                            choice.label().into(),
                            SidebarAction::FilterHomeFiles(choice, choice == *selected),
                        )
                    })
                    .collect();
                self.open_sidebar_dropdown(*control, items, cx);
                return;
            }
            HomeEvent::FileMenu { path, position } => {
                let pinned = crate::home::is_file_favorite(path, cx);
                let show_recent = crate::home::RecentFiles::existing(cx).is_some_and(|recent| {
                    recent.read(cx).visibility == Some(crate::shell::RecentFilesVisibility::Shown)
                });
                let exclusions = show_recent.then(|| {
                    (
                        crate::home::is_recent_exclusion(path, false, cx),
                        path.parent().is_some_and(|folder| {
                            crate::home::is_recent_exclusion(folder, true, cx)
                        }),
                    )
                });
                let items = super::sidebar::file_menu(path, pinned, exclusions);
                self.open_sidebar_menu(*position, items, cx);
                return;
            }
            // Home's favorites are the sidebar's: reordering them on Home saves the same order.
            HomeEvent::MoveFavorite { path, to } => {
                self.move_pin(path, crate::settings::PinSlot::Tile(*to), cx);
                return;
            }
            HomeEvent::Search { scope, text } => {
                self.search_from_home(*scope, text.clone(), window, cx);
                return;
            }
            _ => {}
        }
        self.run_home_event(event, window, cx);
    }

    /// What a pick on Home does (also from a recent file's menu): opens the folder, here or
    /// elsewhere, or goes to the file.
    pub(super) fn run_home_event(
        &mut self,
        event: &HomeEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let HomeEvent::OpenFolder(path) | HomeEvent::OpenInNewTab { path, .. } = event
            && self.launch_favorite(path, window, cx)
        {
            return;
        }
        // Middle or Ctrl+click: a new tab, in the background (Home stays) or in front.
        if let HomeEvent::OpenInNewTab { path, activate } = event {
            self.open_child_tab(self.active, path.clone(), *activate, window, cx);
            return;
        }
        let target = match event {
            HomeEvent::OpenFolder(path) => Some(path.as_path()),
            HomeEvent::Reveal(path) => path.parent(),
            _ => None,
        };
        if let Some(path) = target {
            let event = event.clone();
            if self.unlock_before_open(
                path,
                move |this, window, cx| {
                    if this.home_open() {
                        this.run_home_event_ready(&event, window, cx);
                    }
                },
                cx,
            ) {
                return;
            }
        }
        self.run_home_event_ready(event, window, cx);
    }

    fn run_home_event_ready(
        &mut self,
        event: &HomeEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.home_opens_elsewhere(event, window, cx) {
            return;
        }
        // Home yields and the folder opens in the same tab, even if the tab was created for Home.
        // Back from that folder brings Home back: the history has Home as the place it came from.
        self.take_home_here();
        self.focus_active(window, cx);
        let view = self.active_view().clone();
        match event {
            HomeEvent::OpenFolder(path) => {
                let path = path.clone();
                view.update(cx, |e, cx| e.navigate(path, iris_core::NavKind::New, cx));
            }
            HomeEvent::OpenRecycle => self.open_recycle(false, window, cx),
            HomeEvent::OpenInNewTab { .. }
            | HomeEvent::PlaceMenu { .. }
            | HomeEvent::FavoriteMenu { .. }
            | HomeEvent::RenameCard { .. }
            | HomeEvent::FilterMenu { .. }
            | HomeEvent::FileMenu { .. }
            | HomeEvent::MoveFavorite { .. }
            | HomeEvent::Search { .. } => {}
            HomeEvent::Reveal(path) => {
                let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
                    return;
                };
                let (parent, name) = (parent.to_path_buf(), name.to_string_lossy().into());
                view.update(cx, |e, cx| {
                    e.navigate_selecting(parent, iris_core::NavKind::New, Some(name), cx);
                });
            }
        }
    }

    /// A folder typed or picked in Home's path bar (#479): it opens as a folder picked on Home
    /// does (in this tab, or beside a pinned one). Home already gone: the pane just goes there.
    pub(super) fn path_from_home(
        &mut self,
        source: &Entity<crate::explorer::Explorer>,
        path: &std::path::Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.home_open() && self.active_view().entity_id() == source.entity_id() {
            self.run_home_event(&HomeEvent::OpenFolder(path.to_path_buf()), window, cx);
        } else {
            let path = path.to_path_buf();
            source.update(cx, |e, cx| e.navigate(path, iris_core::NavKind::New, cx));
        }
    }

    /// A folder picked on Home that doesn't open under it: in a pinned tab, which keeps Home, it
    /// opens in a new tab; with one tab per folder, a tab already showing it comes forward and
    /// Home gives way (a Home tab of its own, from Ctrl+T or "+", closes). Returns whether it was
    /// handled.
    fn home_opens_elsewhere(
        &mut self,
        event: &HomeEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let (folder, select) = match event {
            HomeEvent::OpenFolder(path) => (path.clone(), Vec::new()),
            HomeEvent::Reveal(path) => match (path.parent(), path.file_name()) {
                (Some(parent), Some(name)) => (
                    parent.to_path_buf(),
                    vec![std::sync::Arc::from(name.to_string_lossy().as_ref())],
                ),
                _ => return false,
            },
            HomeEvent::OpenRecycle
            | HomeEvent::OpenInNewTab { .. }
            | HomeEvent::PlaceMenu { .. }
            | HomeEvent::FavoriteMenu { .. }
            | HomeEvent::FilterMenu { .. }
            | HomeEvent::FileMenu { .. }
            | HomeEvent::RenameCard { .. }
            | HomeEvent::MoveFavorite { .. }
            | HomeEvent::Search { .. } => {
                return false;
            }
        };
        if self.active_pinned_elsewhere(&folder, cx) {
            self.open_child_tab(self.active, folder.clone(), true, window, cx);
        } else {
            // Home in a tab of its own closes with it; Home over a folder's tab just gives way
            // ([`Self::dismiss_page`]), so the tab keeps its folder.
            let Some(view) = self
                .tab_showing(&folder, cx)
                .filter(|&(tab, _)| tab != self.active && Self::one_tab_per_folder(cx))
                .map(|(tab, pane)| self.tabs[tab].panes[pane].view.clone())
            else {
                return false;
            };
            if let Some(page) = self.take_home_here() {
                self.dismiss_page(&page.owner, window, cx);
            }
            if let Some((tab, pane)) = self.locate(&view) {
                self.activate_pane(tab, pane, window, cx);
            }
        }
        if !select.is_empty() {
            self.active_view()
                .update(cx, |e, cx| e.select_in_folder(&folder, select, cx));
        }
        true
    }

    /// Called before paint: closes each Home once its tab is gone or has navigated elsewhere.
    pub(super) fn sync_home_page(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some((view, places, favorites, favorite_groups)) = self.sync_home_state(cx) else {
            return;
        };
        let mut all_favorites = favorites;
        for (_, items) in &favorite_groups {
            for item in items {
                if !all_favorites.iter().any(|(p, ..)| p == &item.0) {
                    all_favorites.push(item.clone());
                }
            }
        }
        let images = self.home_favorite_images(&all_favorites, &places, window.scale_factor(), cx);
        view.update(cx, |home, cx| home.set_favorite_images(images, cx));
    }

    /// Also follows drive changes of the one shown (the others catch up when their tab shows).
    pub(super) fn home_follow_navigation(&mut self, cx: &mut App) {
        let _ = self.sync_home_state(cx);
    }

    fn sync_home_state(&mut self, cx: &mut App) -> Option<HomeSyncState> {
        if self.pages.homes.is_empty() {
            return None;
        }
        if self
            .pages
            .homes
            .iter()
            .any(|p| !self.owner_alive(&p.owner, cx))
        {
            let pages = std::mem::take(&mut self.pages.homes);
            self.pages.homes = pages
                .into_iter()
                .filter(|p| self.owner_alive(&p.owner, cx))
                .collect();
        }
        let view = self.home_here()?.view.clone();
        let places = Arc::clone(&self.active_view().read(cx).places);
        let rename = self
            .sidebar
            .read(cx)
            .place_rename
            .as_ref()
            .map(|r| (r.path.clone(), r.input.clone()));
        let favorite_rename = self
            .sidebar
            .read(cx)
            .favorite_rename
            .as_ref()
            .map(|r| (r.path.clone(), r.input.clone()));
        let favorites = sidebar_favorites(&places, cx);
        let favorite_groups = sidebar_favorite_groups(&places, cx);
        // This runs on every frame Home is shown: the settings are lent, not copied.
        view.update(cx, |home, cx| {
            let settings = &SettingsStore::global(cx).read(cx).settings;
            home.set_locations(Arc::clone(&places), &settings.net_places);
            home.set_favorites(favorites.clone());
            home.set_favorite_groups(favorite_groups.clone());
            home.set_names(&settings.place_names, rename, favorite_rename);
        });
        Some((view, places, favorites, favorite_groups))
    }

    fn home_favorite_images(
        &self,
        favorites: &[Favorite],
        places: &[crate::shell::Place],
        scale: f32,
        cx: &mut Context<Self>,
    ) -> HashMap<PathBuf, Arc<gpui::RenderImage>> {
        use crate::media::MediaKey;
        let favorites =
            if super::sidebar::section_hidden(crate::settings::SidebarSection::Favorites, cx) {
                &[]
            } else {
                favorites
            };
        let media = self.active_view().read(cx).media.clone();
        let logical = f32::from(crate::home::card_icon());
        let places: Vec<_> = favorites
            .iter()
            .map(|(path, _, icon)| (path, *icon))
            .chain(places.iter().map(|place| {
                let icon = super::sidebar::place_icon(place.kind);
                (&place.path, icon)
            }))
            .collect();
        let keys: Vec<_> = places
            .iter()
            .map(|(path, icon)| MediaKey::windows_place(path, *icon, logical, scale))
            .collect();
        let workspace = cx.entity_id();
        let images = media.update(cx, |media, cx| media.window_icons(workspace, &keys, cx));
        places
            .into_iter()
            .zip(images)
            .filter_map(|((path, _), image)| Some((path.clone(), image?)))
            .collect()
    }

    /// Home's favorite card `path` during a drag: whether it is the one lifted, and where it
    /// slides in from (`None` while closed).
    #[cfg(test)]
    pub(crate) fn home_card_drag_for_test(
        &self,
        path: &std::path::Path,
        cx: &App,
    ) -> Option<(bool, Option<(f32, f32)>)> {
        Some(self.home_here()?.view.read(cx).card_drag_for_test(path))
    }

    /// Home page for the content area, or `None` when closed.
    pub(super) fn render_home_page(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(AnyElement, AnyElement)> {
        let page = self.home_here()?;
        // The path bar, where a folder's is (#479): the pane under Home draws it, and gives the
        // keyboard back to the page when done.
        let focus = self.home_focus(cx)?;
        let view = self.active_view().clone();
        let refresh = {
            let page = page.view.clone();
            crate::explorer::ghost_button(
                "refresh",
                Icon::Refresh,
                true,
                t!("nav.refresh"),
                move |_: &ClickEvent, _, cx| page.update(cx, HomePage::reload),
            )
            .into_any_element()
        };
        let width = self.caption_tools_width(window, cx);
        let path_row = view.update(cx, |e, cx| {
            e.render_page_toolbar(width, focus, None, Some(refresh), window, cx)
        });
        let top_bar = self.page_toolbar(path_row, window, cx);
        let body = if self.tabs[self.active].is_split() {
            self.render_panes(window, cx)
        } else {
            Self::home_body(page, &view, cx)
        };
        Some((top_bar, body))
    }

    fn activate_home_side(
        &mut self,
        home: &Entity<HomePage>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(owner) = self
            .pages
            .homes
            .iter()
            .find(|p| p.view == *home)
            .map(|p| p.owner.view)
        else {
            return;
        };
        let tab = &self.tabs[self.active];
        let pane = tab.panes.iter().position(|p| p.view.entity_id() == owner);
        if let Some(pane) = pane.filter(|&p| p != tab.active_pane) {
            self.activate_pane(self.active, pane, window, cx);
        }
    }

    pub(super) fn home_side(
        &self,
        view: &Entity<crate::explorer::Explorer>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let page = self
            .pages
            .homes
            .iter()
            .find(|p| p.owner.view == view.entity_id())?;
        Some(Self::home_body(page, view, cx))
    }

    fn home_body(
        page: &HomeView,
        view: &Entity<crate::explorer::Explorer>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let toasts = view.update(cx, crate::explorer::Explorer::render_toast_stack);
        div()
            .id(("home-page", view.entity_id()))
            .on_mouse_down(
                gpui::MouseButton::Right,
                cx.listener(|this, e: &gpui::MouseDownEvent, _, cx| {
                    use super::sidebar::SidebarAction;
                    use crate::settings::HomeSection;
                    let store = SettingsStore::global(cx);
                    let settings = &store.read(cx).settings;
                    let items = [
                        (t!("sidebar.favorites"), HomeSection::Folders),
                        (t!("home.recent_tab"), HomeSection::Recent),
                        (t!("home.favorite_files"), HomeSection::Files),
                    ]
                    .into_iter()
                    .map(|(label, section)| {
                        (
                            label.into_owned().into(),
                            SidebarAction::ShowHomeSection(section, section.shown(settings)),
                        )
                    })
                    .collect();
                    this.open_sidebar_menu(e.position, items, cx);
                }),
            )
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .debug_selector(|| "home-paper".to_owned())
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .mr(theme::paper_gap())
                    .mb(theme::paper_gap())
                    .rounded(theme::r_paper())
                    .bg(theme::paper())
                    .shadow(theme::elev_2())
                    .overflow_hidden()
                    .child(div().flex().flex_1().min_h_0().child(page.view.clone()))
                    .children(toasts),
            )
            .into_any_element()
    }
}
