//! Settings page (Ctrl+,, the sidebar Settings entry, or the title bar context menu).
//!
//! Like Files and Windows 11 Settings it lives in the content area with the sidebar still visible.
//! Categories on the left of the paper, the selected category on the right. Each setting is a card
//! (icon, name and description, control on the right). Controls are a switch, a dropdown, or an
//! expander for choices that need a preview.
//!
//! Every change applies immediately and autosaves (`SettingsStore`); there is no Apply button.
//! Toggles found elsewhere (tab layout, density, preview pane, whole-PC search) are mirrored here.
//!
//! Switching tabs or navigating from the sidebar closes the page.
//!
//! The page is a view of its own, [`SettingsPanel`]: it keeps what it shows (the category, the
//! expanded cards, the dropdown, the text boxes, the search) and watches the settings itself.
//! What only the window can do (closing the page, showing a file in a tab, the file picker, What's
//! New) it asks for with a [`SettingsEvent`]. Each category is a module of its own
//! (`appearance.rs`, `files.rs`, ...) that draws its rows with `rows.rs`.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnimationExt as _, AnyElement, App, Bounds, ClickEvent, Context, Entity, FocusHandle,
    Focusable as _, KeyBinding, Pixels, ScrollHandle, SharedString, Subscription,
    UniformListScrollHandle, WeakEntity, Window, actions, div, point, prelude::*, px, svg,
};
use rust_i18n::t;

use super::Workspace;
use crate::a11y::A11yExt as _;
use crate::assets::Icon;
use crate::keynav::KeyStop as _;
use crate::redraw::Stores;
use crate::scrollbar::ScrollbarDrag;
use crate::settings::{Accent, Settings, SettingsStore};
use crate::text_input::TextInput;
use crate::theme;

mod about;
mod appearance;
mod backup;
mod context_menu;
mod favorites;
mod files;
mod gestures;
mod launcher;
mod rows;
mod search;
mod search_page;
mod shortcuts;
mod sorting;
mod startup;
mod tiles;

pub(crate) use rows::flyout_switch;
// The About page's removal card is the only user outside; it is Windows-only.
#[cfg(any(windows, feature = "plugins"))]
pub(crate) use rows::card;
pub(crate) use rows::switch;
pub(in crate::workspace) use rows::{
    Ui, card_min_h, choice_with, expander, expander_spoken, group_with, row, row_icon, row_text,
};
pub(crate) use rows::{group, set, text_button};
#[cfg(feature = "plugins")]
pub(crate) use rows::{inline_switch, switch_action};
pub(in crate::workspace) use tiles::{
    Held, OnPick, TileLook, radio_group_with, theme_tiles, tile_with,
};

#[cfg(feature = "plugins")]
pub(crate) use search::{light_with_reveal, note_plugin_setting};

actions!(
    workspace,
    [
        OpenSettings,
        CloseSettings,
        DropdownUp,
        DropdownDown,
        DropdownAccept,
        NextControl,
        PrevControl,
        OtherArea
    ]
);

/// Max width of the card column, centered in the content area so wide windows don't leave one
/// side empty.
fn page_max_w() -> gpui::Pixels {
    crate::theme::scaled_px(1000.)
}

pub(super) fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-,", OpenSettings, Some("Workspace")),
        KeyBinding::new("escape", CloseSettings, Some("SettingsPage")),
        KeyBinding::new("up", DropdownUp, Some("SettingsPage")),
        KeyBinding::new("down", DropdownDown, Some("SettingsPage")),
        KeyBinding::new("enter", DropdownAccept, Some("SettingsPage")),
        KeyBinding::new("tab", NextControl, Some("SettingsPage")),
        KeyBinding::new("shift-tab", PrevControl, Some("SettingsPage")),
        KeyBinding::new("f6", OtherArea, Some("SettingsPage")),
        KeyBinding::new("shift-f6", OtherArea, Some("SettingsPage")),
    ]);
}

/// The Settings page open in a tab: which tab owns it (it closes if that tab's folder changes)
/// and the view that draws it.
pub(super) struct SettingsPage {
    /// Settings is a tab, as in Files; this is the owning tab.
    pub(super) owner: super::pages::Owner,
    pub(super) panel: Entity<SettingsPanel>,
    /// The panel's focus, for the window's focus moves without reading the panel.
    pub(super) focus: FocusHandle,
    /// What the panel asks of the window.
    _events: Subscription,
}

/// What the Settings page asks of the window it is in: what touches tabs, panes or the window's
/// file picker. The workspace subscribes to these.
pub(super) enum SettingsEvent {
    EditLayout,
    /// Esc with nothing open on the page: leave it.
    Close,
    /// Leave the page and show this file, selected, in the active tab (the settings file, an
    /// export, the log).
    Reveal(PathBuf),
    SearchFiles(String),
    /// The Windows "Open" dialog for a Browse button.
    Browse(Browse),
    /// What's New, from About or an update's notes.
    WhatsNew(super::whats_new_page::Mode),
    /// Export the settings to the active tab's Downloads folder.
    Export,
    /// A "Report a problem" button: copying and saving use the active tab's shell and folders.
    Report(super::report_page::ReportAction),
}

impl gpui::EventEmitter<SettingsEvent> for SettingsPanel {}

/// Duration of an expander card's height, fade, and chevron transition.
const CARD_EXPAND_DURATION: std::time::Duration = std::time::Duration::from_millis(220);

/// Active expand/collapse animation of a settings card.
struct CardMotion {
    opening: bool,
    from: f32,
    started: std::time::Instant,
}

/// The Settings page's own state, drawn as a view of its own (see the module docs).
pub(crate) struct SettingsPanel {
    /// The window's file system, which the background image's thumbnail is read from.
    fs: Arc<dyn iris_core::Fs>,
    pub(super) focus: FocusHandle,
    /// The categories, one tab stop: Up and Down pick the category (#322).
    nav_focus: FocusHandle,
    /// The theme, accent and tint tile groups, one tab stop each (#322).
    radios: [FocusHandle; 3],
    activity_refresh_pending: bool,
    scroll: ScrollHandle,
    scrollbar_drag: ScrollbarDrag,
    /// The report text box in About › Report a problem, which scrolls inside the page.
    report_scroll: ScrollHandle,
    report_scrollbar: ScrollbarDrag,
    /// Accent hex input (`#RRGGBB`).
    accent_input: Entity<TextInput>,
    /// Expanded cards.
    expanded: HashSet<&'static str>,
    custom_accent: Option<crate::theme::PickerColor>,
    accent_closing: Option<crate::motion::Leaving<crate::theme::PickerColor>>,
    picker_target: appearance::ColorTarget,
    tint_slider_drag: Rc<Cell<bool>>,
    accent_picker_focus: FocusHandle,
    /// Active expand/collapse transitions for expander cards.
    card_motion: HashMap<&'static str, CardMotion>,
    /// Last measured natural body height of each expander card.
    card_heights: Rc<RefCell<HashMap<&'static str, Pixels>>>,
    /// Background image path input.
    image_input: Entity<TextInput>,
    /// Installed fonts, listed in the background when the page opens.
    fonts: Rc<Vec<SharedString>>,
    /// Selected category index.
    category: usize,
    category_glide: crate::motion::Glide<usize>,
    category_bounds: ScrollHandle,
    /// Settings import path input; the last export/import result is in `backup`.
    import_input: Entity<TextInput>,
    /// Path input for adding an "Open with" app.
    app_input: Entity<TextInput>,
    /// About › Updates: the download route (`update_route.rs`).
    route_input: Entity<TextInput>,
    index_interval_input: Entity<TextInput>,
    /// The external copy and preview programs' command lines (`external.rs`).
    copy_input: Entity<TextInput>,
    preview_input: Entity<TextInput>,
    preview_switch_input: Entity<TextInput>,
    /// Keyboard shortcuts: search and the key being recorded.
    shortcuts: shortcuts::Page,
    /// Unified mouse & touchpad gesture editors.
    gestures: gestures::GesturesState,
    /// Chrome-style favorites manager state.
    favorites: favorites::FavoritesState,
    backup: Option<backup::BackupNote>,
    /// Open dropdown.
    dropdown: Option<rows::Dropdown>,
    /// Scroll position of a long dropdown list (fonts), so the open list can show the selection.
    list_scroll: UniformListScrollHandle,
    /// The open dropdown's list, as last drawn, for the window it is shown in.
    dropdown_panel: Rc<RefCell<Option<rows::PanelBuilder>>>,
    /// Which dropdown it is (`Single::serial`), 0 while none is open.
    dropdown_shown: Rc<Cell<u64>>,
    /// Where each dropdown's button is in the window.
    dropdown_buttons: Rc<RefCell<HashMap<&'static str, Bounds<Pixels>>>>,
    /// The window the open dropdown's list is shown in, which the workspace draws again first
    /// thing next frame. Shared with it, so the list also goes once the page is gone.
    dropdown_window: Rc<Cell<Option<gpui::AnyWindowHandle>>>,
    /// Thumbnail of the background image, decoded in the background when it changes.
    backdrop: Option<appearance::BackdropThumb>,
    /// Whether the opacity slider is being dragged.
    slider_drag: Rc<Cell<bool>>,
    /// "Remove Iris from this PC" confirmation, when open.
    #[cfg(windows)]
    pub(super) uninstall: Option<super::uninstall_page::UninstallAsk>,
    /// The confirmation, cancelled and fading out.
    #[cfg(windows)]
    pub(super) uninstall_closing:
        Option<crate::motion::Leaving<super::uninstall_page::UninstallAsk>>,
    /// Last applied UI language, to keep cached text input placeholders in sync on switch.
    language: crate::settings::Language,
    /// The search box in the title bar and what it found (#400).
    search: search::Search,
    /// The text boxes' events, and the settings, which the page redraws for.
    _subscriptions: Vec<Subscription>,
}

/// What a Browse button picks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Browse {
    BackgroundImage,
    OpenWithProgram,
    ImportSettings,
    ImportFavorites,
}

impl Browse {
    fn request(self, s: &Settings, downloads: Option<PathBuf>) -> crate::shell::PickRequest {
        let (title, filter_name, patterns, folder) = match self {
            Self::BackgroundImage => (
                t!("settings.background_pick_title"),
                t!("settings.filter_images"),
                "*.png;*.jpg;*.jpeg;*.jfif;*.gif;*.bmp;*.webp;*.tif;*.tiff",
                s.background_image
                    .as_deref()
                    .and_then(std::path::Path::parent)
                    .map(PathBuf::from),
            ),
            Self::OpenWithProgram => (
                t!("openwith.pick_title"),
                t!("openwith.filter"),
                "*.exe",
                None,
            ),
            // Exports land in Downloads, so start there.
            Self::ImportSettings => (
                t!("backup.pick_title"),
                t!("backup.filter"),
                "*.json",
                downloads,
            ),
            Self::ImportFavorites => (
                t!("favorites_mgr.import_title"),
                t!("backup.filter"),
                "*.json",
                downloads,
            ),
        };
        crate::shell::PickRequest {
            title: title.into_owned(),
            filter_name: filter_name.into_owned(),
            patterns: patterns.to_owned(),
            folder,
        }
    }
}

/// Below this window width the category list shows icons only.
fn nav_compact_below() -> gpui::Pixels {
    crate::theme::scaled_px(1040.)
}
fn nav_w() -> gpui::Pixels {
    crate::theme::scaled_px(208.)
}
fn nav_w_compact() -> gpui::Pixels {
    crate::theme::scaled_px(56.)
}

/// A focus handle Tab stops at (#322): a tracked handle is a tab stop by its own setting, not
/// the element's.
fn stop_handle(cx: &mut App) -> FocusHandle {
    cx.focus_handle().tab_index(0).tab_stop(true)
}

/// What a page draws from: the settings, the panel's state, the dropdowns' context and the
/// window.
pub(super) struct Page<'a> {
    pub(super) s: &'a Settings,
    pub(super) panel: &'a SettingsPanel,
    pub(super) ui: &'a Ui,
    pub(super) window: &'a Window,
}

/// A category: its name (a locale key), its icon, and what draws its rows.
struct PageDef {
    title: &'static str,
    icon: Icon,
    draw: fn(&Page<'_>, &mut Context<SettingsPanel>) -> Vec<AnyElement>,
}

/// The categories, in the order the list shows them. The search notes each page's rows under its
/// index here (#400).
const PAGES: &[PageDef] = &[
    PageDef {
        title: "settings.general",
        icon: Icon::Settings,
        draw: startup::draw,
    },
    PageDef {
        title: "settings.appearance",
        icon: Icon::Palette,
        draw: appearance::draw,
    },
    PageDef {
        title: "settings.files",
        icon: Icon::FileExt,
        draw: files::draw,
    },
    PageDef {
        title: "settings.sorting",
        icon: Icon::Sort,
        draw: sorting::draw,
    },
    PageDef {
        title: "settings.search",
        icon: Icon::Search,
        draw: search_page::draw,
    },
    PageDef {
        title: "launcher.title",
        icon: Icon::WindowStart,
        draw: launcher::draw,
    },
    PageDef {
        title: "settings.context_menu",
        icon: Icon::Menu,
        draw: context_menu::draw,
    },
    PageDef {
        title: "settings.shortcuts",
        icon: Icon::Keyboard,
        draw: shortcuts::draw,
    },
    PageDef {
        title: "settings.gestures",
        icon: Icon::Swipe,
        draw: gestures::draw,
    },
    PageDef {
        title: "settings.favorites",
        icon: Icon::Star,
        draw: favorites::draw,
    },
    #[cfg(feature = "plugins")]
    PageDef {
        title: "plugins.title",
        icon: Icon::Puzzle,
        draw: |page, cx| crate::plugins::settings_page::section(&page.s.plugins, cx),
    },
    PageDef {
        title: "settings.about",
        icon: Icon::Info,
        draw: about::draw,
    },
];

/// Global contains backup and import.
pub(super) const GENERAL: usize = 0;

const SEARCH: usize = 4;

/// A category's name in the UI language.
fn page_title(def: &PageDef) -> SharedString {
    SharedString::from(t!(def.title).into_owned())
}

/// The Settings row at the bottom of the sidebar.
impl super::sidebar::Sidebar {
    /// Sidebar Settings button at the bottom; clicking it again closes Settings. While open its
    /// text darkens but it gets no accent bar: the category list on the page is the one place
    /// that shows where you are, and the tab already says Settings.
    pub(super) fn render_settings_button(&self, cx: &App) -> gpui::Stateful<gpui::Div> {
        let open = self.props.settings_open;
        let ml = if self.props.vertical {
            theme::s_8()
        } else {
            theme::s_12()
        };
        // Keep the Settings glyph at the exact horizontal center of the collapsed rail so
        // hovering to peek-expand never shifts the icon.
        let pl = ((theme::rail_w() - theme::icon()) / 2. - ml).max(px(0.));
        div()
            .id("open-settings")
            .debug_selector(|| "open-settings".to_owned())
            .a11y(gpui::Role::Link, t!("settings.title"))
            .relative()
            .flex_none()
            .h(theme::h_row_side())
            // Align with the fused vertical sidebar (8px) or the horizontal places column (12px) (#686).
            .ml(ml)
            .mr(theme::s_8())
            // Its bottom lines up with the paper's.
            .mb(theme::paper_gap())
            .pl(pl)
            .flex()
            .items_center()
            .gap(theme::s_8())
            .rounded(theme::r_8())
            .cursor_pointer()
            .when(open, |d| {
                d.text_color(theme::text())
                    .hover(|s| s.bg(theme::wash()))
            })
            .when(!open, |d| {
                d.text_color(theme::text_muted())
                    .hover(|s| s.bg(theme::wash()).text_color(theme::text()))
            })
            .child(
                svg()
                    .path(Icon::Settings.path())
                    .size(theme::icon())
                    .text_color(if open {
                        theme::text()
                    } else {
                        theme::text_subtle()
                    }),
            )
            .child(t!("settings.title").into_owned())
            // Update badge when a new version is available.
            .children(super::update_page::sidebar_badge(cx))
            .on_click(self.on_window(move |this, e: &ClickEvent, window, cx| {
                // Ctrl: a new tab behind, as for a folder (#591), and never closes it.
                if this.ctrl_clicked_page(super::pages::PageKind::Settings, e.modifiers(), window, cx) {
                    return;
                }
                if open {
                    this.close_settings(&CloseSettings, window, cx);
                } else {
                    this.open_settings(&OpenSettings, window, cx);
                }
            }))
            // Middle click opens it in a new tab behind (#599).
            .on_mouse_down(
                gpui::MouseButton::Middle,
                self.on_window(|this, e: &gpui::MouseDownEvent, window, cx| {
                    this.open_page_in_background(super::pages::PageKind::Settings, e.modifiers.control, window, cx);
                }),
            )
    }
}

impl Workspace {
    #[cfg(feature = "plugins")]
    pub(crate) fn open_plugin_search_settings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_search_settings(window, cx);
    }

    pub(crate) fn open_search_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_settings(&OpenSettings, window, cx);
        if let Some(page) = &self.pages.settings {
            let search = PAGES
                .iter()
                .position(|page| page.title == "settings.search");
            if let Some(index) = search {
                page.panel
                    .update(cx, |panel, cx| panel.show_category(index, cx));
            }
        }
    }

    pub(super) fn open_settings(
        &mut self,
        _: &OpenSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Already open: switch to that tab.
        let existing = self.pages.settings.as_ref().map(|p| p.owner.clone());
        if self.go_to_page(existing.as_ref(), window, cx) {
            return;
        }
        // Open in a new tab as Files does, keeping the folder tab.
        self.open_page_tab(window, cx);
        self.show_settings(window, cx);
    }

    /// Draws the Settings page over the active tab, which was opened for it (a new tab, or one the
    /// last session had it in).
    pub(super) fn show_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let fs = Arc::clone(&self.services.fs);
        let popup = Rc::clone(&self.dropdown_window);
        let panel = cx.new(|cx| SettingsPanel::new(fs, popup, window, cx));
        let focus = panel.read(cx).focus.clone();
        window.focus(&focus, cx);
        let owner = self.owner_here(true, cx);
        let events = cx.subscribe_in(&panel, window, Self::on_settings_event);
        self.pages.settings = Some(SettingsPage {
            owner,
            panel,
            focus,
            _events: events,
        });
        cx.notify();
    }

    /// What the Settings page asks of the window.
    fn on_settings_event(
        &mut self,
        _: &Entity<SettingsPanel>,
        event: &SettingsEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            SettingsEvent::Close => self.close_settings(&CloseSettings, window, cx),
            SettingsEvent::EditLayout => self.open_layout_editor(window, cx),
            SettingsEvent::Reveal(path) => self.reveal_in_tab(path, window, cx),
            SettingsEvent::SearchFiles(query) => {
                while let Some(owner) = self.take_shown_page() {
                    self.dismiss_page(&owner, window, cx);
                }
                let view = self.active_view().clone();
                view.update(cx, |view, cx| {
                    view.submit_file_query(query.clone(), false, cx);
                });
                cx.notify();
            }
            SettingsEvent::Browse(what) => self.browse(*what, window, cx),
            SettingsEvent::WhatsNew(mode) => self.open_whats_new(mode.clone(), window, cx),
            SettingsEvent::Export => self.export_settings(cx),
            SettingsEvent::Report(action) => self.report(*action, cx),
        }
    }

    /// Browse button: the Windows "Open" dialog (in its own process, owned by this window) on a
    /// background thread; the chosen file is applied when it closes.
    pub(super) fn browse(&mut self, what: Browse, window: &mut Window, cx: &mut Context<Self>) {
        let settings = SettingsStore::global(cx).read(cx).settings.clone();
        let downloads = self
            .active_view()
            .read(cx)
            .places
            .iter()
            .find(|p| {
                matches!(
                    p.kind,
                    crate::shell::PlaceKind::Folder(crate::shell::KnownFolder::Downloads)
                )
            })
            .map(|p| p.path.clone());
        let request = what.request(&settings, downloads);
        let shell = Arc::clone(&self.services.shell);
        let owner = crate::explorer::Explorer::owner_from(window);
        let (tx, rx) = flume::bounded(1);
        crate::explorer::spawn_thread("pick-file", move || {
            let _ = tx.send(shell.pick_file(&request, owner));
        });
        cx.spawn(async move |this, cx| match rx.recv_async().await {
            Ok(Ok(Some(path))) => {
                let _ = this.update(cx, |this, cx| this.picked(what, path, cx));
            }
            Ok(Err(err)) => log::warn!("file dialog failed: {err}"),
            _ => {}
        })
        .detach();
    }

    fn picked(&self, what: Browse, path: PathBuf, cx: &mut Context<Self>) {
        match what {
            Browse::BackgroundImage => set(cx, |s| s.background_image = Some(path)),
            Browse::OpenWithProgram => set(cx, |s| {
                if !s.open_with_extra.contains(&path) {
                    s.open_with_extra.push(path);
                }
            }),
            // Imported even if the page closed meanwhile; only its note then goes nowhere.
            Browse::ImportSettings => backup::import_settings(path, self.settings_view(), cx),
            Browse::ImportFavorites => {
                let res = favorites::import_json_file(&path, cx);
                if let Some(page) = &self.pages.settings {
                    page.panel.update(cx, |panel, cx| {
                        panel.favorites.status = Some(match res {
                            Ok(count) => (
                                true,
                                t!("favorites_mgr.imported", count = count).into_owned(),
                            ),
                            Err(err) => (false, err),
                        });
                        cx.notify();
                    });
                }
            }
        }
        cx.notify();
    }

    /// The Settings view, while a tab has it open.
    fn settings_view(&self) -> Option<WeakEntity<SettingsPanel>> {
        self.pages.settings.as_ref().map(|p| p.panel.downgrade())
    }

    pub(super) fn close_settings(
        &mut self,
        _: &CloseSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Esc closes the dropdown first; a second Esc leaves the page.
        if let Some(page) = &self.pages.settings
            && page.panel.update(cx, SettingsPanel::close_dropdown)
        {
            return;
        }
        if let Some(page) = self.pages.settings.take() {
            self.dismiss_page(&page.owner, window, cx);
        }
    }

    /// Closes Settings and shows `path`, selected, in the active tab (not in File Explorer:
    /// someone who opens folders in Iris expects Iris here too).
    fn reveal_in_tab(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
            return;
        };
        self.close_settings(&CloseSettings, window, cx);
        let name = Arc::from(name.to_string_lossy().as_ref());
        let dir = dir.to_path_buf();
        self.active_view().clone().update(cx, |v, cx| {
            v.navigate_selecting(dir, iris_core::NavKind::New, Some(name), cx);
        });
    }

    /// Whether the active tab is showing Settings.
    pub(super) fn settings_open(&self) -> bool {
        self.pages
            .settings
            .as_ref()
            .is_some_and(|p| self.shows(&p.owner))
    }

    /// Called before paint: closes Settings once its tab is gone or has navigated elsewhere.
    pub(super) fn settings_follow_navigation(&mut self, cx: &App) {
        let Some(page) = &self.pages.settings else {
            return;
        };
        // Only closing the tab or navigating counts, not switching to another tab.
        if !self.owner_alive(&page.owner, cx) {
            self.pages.settings = None;
        }
    }

    pub(super) fn settings_toolbar_focused(&self, window: &Window, cx: &App) -> bool {
        self.pages
            .settings
            .as_ref()
            .filter(|page| self.shows(&page.owner))
            .is_some_and(|page| {
                page.panel
                    .read(cx)
                    .search
                    .input
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(window)
            })
    }

    pub(super) fn focus_settings_toolbar(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(page) = self
            .pages
            .settings
            .as_ref()
            .filter(|page| self.shows(&page.owner))
        else {
            return false;
        };
        page.panel.update(cx, |panel, cx| {
            panel.focus_settings_search(&crate::explorer::FocusFilter, window, cx);
        });
        true
    }

    pub(super) fn render_settings_page(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(AnyElement, AnyElement)> {
        let page = self
            .pages
            .settings
            .as_ref()
            .filter(|page| self.shows(&page.owner))?;

        let search = page.panel.update(cx, |panel, cx| {
            search::search_box(&panel.search, window, cx)
        });
        let width = self.page_toolbar_width(window, cx);
        let path = self.active_view().clone().update(cx, |view, cx| {
            view.render_page_toolbar(width, page.focus.clone(), Some(search), None, window, cx)
        });
        let toolbar = self.page_toolbar(path, window, cx);
        Some((toolbar, page.panel.clone().into_any_element()))
    }
}

#[cfg(test)]
impl Workspace {
    /// The Settings view, while a tab has it open.
    pub(crate) fn settings_panel_for_test(&self) -> Option<Entity<SettingsPanel>> {
        self.pages.settings.as_ref().map(|p| p.panel.clone())
    }
}

impl SettingsPanel {
    #[expect(
        clippy::too_many_lines,
        reason = "the page's whole state is made here, field by field"
    )]
    fn new(
        fs: Arc<dyn iris_core::Fs>,
        dropdown_window: Rc<Cell<Option<gpui::AnyWindowHandle>>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        crate::components::Switch::settle();
        let settings = SettingsStore::global(cx).read(cx).settings.clone();
        let mut subscriptions = Vec::new();
        let accent_input = cx.new(|cx| {
            let mut input = TextInput::new("#RRGGBB", cx).key_stop();
            input.set_text(Accent::hex(appearance::accent_color(settings.accent)), cx);
            input
        });
        subscriptions.push(cx.subscribe_in(&accent_input, window, Self::on_accent_input));
        let image_input = cx.new(|cx| {
            let mut input =
                TextInput::new(t!("settings.background_path").to_string(), cx).key_stop();
            input.set_text(
                settings
                    .background_image
                    .as_ref()
                    .map_or_default(|p| p.display().to_string()),
                cx,
            );
            input
        });
        subscriptions.push(cx.subscribe_in(&image_input, window, Self::on_image_input));
        let import_input =
            cx.new(|cx| TextInput::new(t!("backup.import_placeholder").to_string(), cx).key_stop());
        subscriptions.push(cx.subscribe_in(&import_input, window, Self::on_import_input));
        let app_input =
            cx.new(|cx| TextInput::new(t!("openwith.placeholder").to_string(), cx).key_stop());
        subscriptions.push(cx.subscribe_in(&app_input, window, Self::on_app_input));
        let route_input = cx.new(|cx| {
            let mut input =
                TextInput::new(t!("update.route_placeholder").to_string(), cx).key_stop();
            input.set_text(settings.update_route.clone(), cx);
            input
        });
        subscriptions.push(cx.subscribe_in(&route_input, window, Self::on_route_input));
        let index_interval_input = cx.new(|cx| {
            let mut input =
                TextInput::new(t!("settings.index_interval").into_owned(), cx).key_stop();
            input.set_text(
                settings
                    .search_index_updates
                    .normalized_interval()
                    .to_string(),
                cx,
            );
            input
        });
        subscriptions.push(cx.subscribe_in(
            &index_interval_input,
            window,
            Self::on_index_interval_input,
        ));
        subscriptions.push(cx.on_blur(
            &index_interval_input.focus_handle(cx),
            window,
            |panel, _, cx| panel.commit_index_interval(true, cx),
        ));
        let copy_input = cx.new(|cx| {
            let mut input = TextInput::new(files::COPY_PLACEHOLDER.to_owned(), cx).key_stop();
            input.set_text(settings.external_copy.clone(), cx);
            input
        });
        subscriptions.push(cx.subscribe_in(
            &copy_input,
            window,
            |this, input, event, window, cx| {
                this.on_command_input(input, event, |s| &mut s.external_copy, window, cx);
            },
        ));
        let preview_input = cx.new(|cx| {
            let mut input = TextInput::new(files::PREVIEW_PLACEHOLDER.to_owned(), cx).key_stop();
            input.set_text(settings.external_preview.clone(), cx);
            input
        });
        subscriptions.push(cx.subscribe_in(
            &preview_input,
            window,
            |this, input, event, window, cx| {
                this.on_command_input(input, event, |s| &mut s.external_preview, window, cx);
            },
        ));
        let preview_switch_input = cx.new(|cx| {
            let mut input = TextInput::new("Switch|{file}", cx).key_stop();
            input.set_text(settings.external_preview_switch.clone(), cx);
            input
        });
        subscriptions.push(cx.subscribe_in(
            &preview_switch_input,
            window,
            |this, input, event, window, cx| {
                this.on_command_input(input, event, |s| &mut s.external_preview_switch, window, cx);
            },
        ));
        // The settings change from anywhere (the swatches, an image's context menu, another
        // window): the boxes follow and the page redraws.
        let store = SettingsStore::global(cx);
        subscriptions.push(cx.observe_in(&store, window, |this, store, window, cx| {
            let language = store.read(cx).settings.language;
            if language != this.language {
                this.language = language;
                this.refresh_placeholders(&language.locale(), cx);
            }
            this.sync_accent_input(window, cx);
            if !this
                .index_interval_input
                .focus_handle(cx)
                .is_focused(window)
            {
                this.sync_index_interval(cx);
            }
            cx.notify();
        }));
        if let Some(media) = crate::media::MediaStore::existing(cx) {
            subscriptions.push(cx.observe(&media, |_, _, cx| cx.notify()));
        }
        // What the pages show of the rest of the app: the update and the problem report (About),
        // why the global shortcut isn't registered (Shortcuts), the search history and the index
        // (Search), the views remembered per folder (Sorting).
        subscriptions.extend(crate::redraw::follow(
            Stores::UPDATE
                | Stores::REPORT
                | Stores::HOTKEY
                | Stores::SEARCH_HISTORY
                | Stores::GLOBAL_SEARCH
                | Stores::FOLDER_VIEWS,
            cx,
        ));
        let shortcuts = shortcuts::Page::new(window, cx);
        let gestures = gestures::GesturesState::new(&settings, cx);
        subscriptions.extend(gestures.subscribe(cx));
        let favorites = favorites::FavoritesState::new(cx);
        subscriptions.extend(favorites.subscribe(cx));
        let search = search::Search::new(window, cx);
        // List fonts in the background; there can be hundreds.
        let text_system = Arc::clone(cx.text_system());
        cx.spawn(async move |this, cx| {
            let names = cx
                .background_executor()
                .spawn(async move { text_system.all_font_names() })
                .await;
            let fonts: Vec<SharedString> = names
                .into_iter()
                // Names starting with @ are vertical-writing variants of the same font.
                .filter(|name| !name.starts_with('@'))
                .map(SharedString::from)
                .collect();
            let _ = this.update(cx, |this, cx| {
                this.fonts = Rc::new(fonts);
                cx.notify();
            });
        })
        .detach();
        let mut this = Self {
            fs,
            focus: cx.focus_handle(),
            nav_focus: stop_handle(cx),
            radios: std::array::from_fn(|_| stop_handle(cx)),
            activity_refresh_pending: false,
            scroll: ScrollHandle::new(),
            scrollbar_drag: ScrollbarDrag::default(),
            report_scroll: ScrollHandle::new(),
            report_scrollbar: ScrollbarDrag::default(),
            accent_input,
            // Theme and accent show their previews right away; the rest stay collapsed to keep
            // the page short.
            expanded: HashSet::from(["theme", "accent"]),
            custom_accent: None,
            accent_closing: None,
            picker_target: appearance::ColorTarget::Accent,
            tint_slider_drag: Rc::default(),
            accent_picker_focus: cx.focus_handle(),
            card_motion: HashMap::new(),
            card_heights: Rc::default(),
            image_input,
            fonts: Rc::default(),
            category: 0,
            category_glide: crate::motion::Glide::default(),
            category_bounds: ScrollHandle::new(),
            import_input,
            app_input,
            route_input,
            index_interval_input,
            copy_input,
            preview_input,
            preview_switch_input,
            shortcuts,
            gestures,
            favorites,
            backup: None,
            dropdown: None,
            list_scroll: UniformListScrollHandle::new(),
            dropdown_panel: Rc::default(),
            dropdown_shown: Rc::default(),
            dropdown_buttons: Rc::default(),
            dropdown_window,
            backdrop: None,
            slider_drag: Rc::default(),
            #[cfg(windows)]
            uninstall: None,
            #[cfg(windows)]
            uninstall_closing: None,
            language: settings.language,
            search,
            _subscriptions: subscriptions,
        };
        this.sync_backdrop_thumb(cx);
        this
    }

    /// Updates every cached text-box placeholder when the UI language changes.
    fn refresh_placeholders(&mut self, locale: &str, cx: &mut Context<Self>) {
        let updates = [
            (
                &self.search.input,
                t!("settings.find_setting", locale = locale),
            ),
            (
                &self.shortcuts.search,
                t!("shortcuts.search", locale = locale),
            ),
            (
                &self.image_input,
                t!("settings.background_path", locale = locale),
            ),
            (
                &self.import_input,
                t!("backup.import_placeholder", locale = locale),
            ),
            (&self.app_input, t!("openwith.placeholder", locale = locale)),
            (
                &self.route_input,
                t!("update.route_placeholder", locale = locale),
            ),
            (
                &self.index_interval_input,
                t!("settings.index_interval", locale = locale),
            ),
            (
                &self.gestures.folder_input,
                t!("gestures.folder_placeholder", locale = locale),
            ),
            (
                &self.gestures.swipe_right_folder,
                t!("gestures.folder_placeholder", locale = locale),
            ),
            (
                &self.gestures.swipe_left_folder,
                t!("gestures.folder_placeholder", locale = locale),
            ),
            (
                &self.gestures.edit_folder_input,
                t!("gestures.folder_placeholder", locale = locale),
            ),
            (
                &self.favorites.search_input,
                t!("favorites_mgr.search_placeholder", locale = locale),
            ),
            (
                &self.favorites.add_path_input,
                t!("favorites_mgr.path_placeholder", locale = locale),
            ),
            (
                &self.favorites.add_name_input,
                t!("favorites_mgr.name_placeholder", locale = locale),
            ),
            (
                &self.favorites.new_group_input,
                t!("favorites_mgr.new_group_placeholder", locale = locale),
            ),
            (
                &self.favorites.rename_input,
                t!("favorites_mgr.name_placeholder", locale = locale),
            ),
            (
                &self.favorites.rename_group_input,
                t!("favorites_mgr.new_group_placeholder", locale = locale),
            ),
        ];
        for (input, text) in updates {
            let text = text.into_owned();
            input.update(cx, |input, cx| input.set_placeholder(text, cx));
        }
    }

    /// Current animation fraction (0 = collapsed, 1 = expanded) of expander card `id`.
    fn card_fraction(&self, id: &'static str, open: bool, cx: &App) -> f32 {
        if !crate::motion::enabled() {
            return if open { 1. } else { 0. };
        }
        let Some(motion) = self.card_motion.get(id) else {
            return if open { 1. } else { 0. };
        };
        let elapsed = cx
            .background_executor()
            .now()
            .saturating_duration_since(motion.started);
        let p =
            crate::motion::ease_out_soft(crate::motion::progress(elapsed, CARD_EXPAND_DURATION));
        let target = if motion.opening { 1. } else { 0. };
        motion.from + (target - motion.from) * p
    }

    /// Opens or closes the expanding card `id`.
    pub(super) fn toggle_card(&mut self, id: &'static str, cx: &mut Context<Self>) {
        let was_open = self.expanded.contains(id);
        let from = self.card_fraction(id, was_open, cx);
        let opening = if was_open {
            self.expanded.remove(id);
            false
        } else {
            self.expanded.insert(id);
            true
        };
        if crate::motion::enabled() {
            self.card_motion.insert(
                id,
                CardMotion {
                    opening,
                    from,
                    started: cx.background_executor().now(),
                },
            );
        } else {
            self.card_motion.remove(id);
        }
        cx.notify();
    }

    /// Esc: an open dropdown closes first, then the page is left.
    fn close(&mut self, _: &CloseSettings, window: &mut Window, cx: &mut Context<Self>) {
        if self.custom_accent.is_some() {
            self.close_accent(window, cx);
        } else if !self.close_dropdown(cx) {
            cx.emit(SettingsEvent::Close);
        }
    }

    /// Replace the active dropdown before drawing the new list.
    fn open_dropdown(&mut self, dropdown: rows::Dropdown, cx: &mut Context<Self>) {
        self.close_dropdown(cx);
        self.dropdown = Some(dropdown);
        cx.notify();
    }

    /// Release the native list before the owner handles the next selection or open.
    pub(super) fn close_dropdown(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(old) = self.dropdown.take() else {
            return false;
        };
        self.dropdown_shown.set(0);
        self.dropdown_window.set(None);
        self.dropdown_panel.borrow_mut().take();
        old.popup.dismiss_dropdown(cx);
        cx.notify();
        true
    }

    /// Before the page draws: the open dropdown's list is shown in a window of its own under its
    /// button (`popup.rs`), drawn with what the page draws now. The workspace draws the window
    /// shown last frame again first (see `dropdown_window`).
    fn sync_dropdown_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(dropdown) = self.dropdown.as_mut() {
            self.dropdown_shown.set(dropdown.popup.serial());
            let Some(button) = self.dropdown_buttons.borrow().get(dropdown.id).copied() else {
                return;
            };
            let control = crate::popup::rect_to_screen(window, button);
            let content: crate::popup::Content = {
                let panel = Rc::downgrade(&self.dropdown_panel);
                let shown = Rc::downgrade(&self.dropdown_shown);
                let serial = dropdown.popup.serial();
                Rc::new(move |_, _, _| {
                    if shown.upgrade()?.get() != serial {
                        return None;
                    }
                    let build = panel.upgrade()?.borrow().clone()?;
                    Some(build())
                })
            };
            dropdown.popup.ensure_handed(
                || crate::popup::Anchor::Below {
                    control,
                    align_right: true,
                },
                |this: &mut Self| this.dropdown.as_mut().map(|d| &mut d.popup),
                content,
                |this, _, cx| {
                    this.close_dropdown(cx);
                },
                window,
                cx,
            );
            self.dropdown_window
                .set(self.dropdown.as_ref().and_then(|d| d.popup.window()));
            return;
        }
        self.dropdown_shown.set(0);
        self.dropdown_window.set(None);
    }

    /// Arrow keys move and Enter selects while a dropdown is open.
    fn dropdown_move(&mut self, down: bool, window: &Window, cx: &mut Context<Self>) {
        let Some(dropdown) = self.dropdown.as_mut() else {
            // No list open: the arrow moves through the search's hits, or is for the control with
            // the focus (#322).
            if !self.settings_search_move(down, window, cx) {
                cx.propagate();
            }
            return;
        };
        let last = dropdown.options.len().saturating_sub(1);
        dropdown.keyboard = true;
        dropdown.cursor = if down {
            (dropdown.cursor + 1).min(last)
        } else {
            dropdown.cursor.saturating_sub(1)
        };
        let cursor = dropdown.cursor;
        self.list_scroll
            .scroll_to_item(cursor, gpui::ScrollStrategy::Nearest);
        cx.notify();
    }

    fn dropdown_up(&mut self, _: &DropdownUp, window: &mut Window, cx: &mut Context<Self>) {
        self.dropdown_move(false, window, cx);
    }

    fn dropdown_down(&mut self, _: &DropdownDown, window: &mut Window, cx: &mut Context<Self>) {
        self.dropdown_move(true, window, cx);
    }

    fn dropdown_accept(&mut self, _: &DropdownAccept, _: &mut Window, cx: &mut Context<Self>) {
        let Some(apply) = self
            .dropdown
            .as_ref()
            .map(|d| d.options.get(d.cursor).cloned())
        else {
            // No list open: Enter presses the control with the focus (#322).
            cx.propagate();
            return;
        };
        if let Some(apply) = apply {
            apply(cx);
        }
        self.close_dropdown(cx);
    }

    /// Tab: the next control on the page; an open list closes first, as in Windows.
    fn next_control(&mut self, _: &NextControl, window: &mut Window, cx: &mut Context<Self>) {
        self.close_dropdown(cx);
        crate::keynav::next(window, cx);
    }

    /// Shift+Tab: the previous control on the page.
    fn prev_control(&mut self, _: &PrevControl, window: &mut Window, cx: &mut Context<Self>) {
        self.close_dropdown(cx);
        crate::keynav::prev(window, cx);
    }

    /// F6 and Shift+F6: between the categories and the page's controls.
    fn other_area(&mut self, _: &OtherArea, window: &mut Window, cx: &mut Context<Self>) {
        self.close_dropdown(cx);
        if self.nav_focus.is_focused(window) {
            // The categories come first in Tab order: the next stop is the page's first control.
            crate::keynav::next(window, cx);
        } else {
            window.focus(&self.nav_focus, cx);
        }
    }

    fn tick_card_motion(&mut self, window: &mut Window, cx: &App) {
        if !crate::motion::enabled() {
            self.card_motion.clear();
        } else if !self.card_motion.is_empty() {
            let now = cx.background_executor().now();
            self.card_motion.retain(|_, motion| {
                now.saturating_duration_since(motion.started) < CARD_EXPAND_DURATION
            });
            if !self.card_motion.is_empty() {
                window.request_animation_frame();
            }
        }
    }

    /// Shows category `ix` from its top, ending a search.
    fn show_category(&mut self, ix: usize, cx: &mut Context<Self>) {
        let mut changed = self.search.left(cx);
        if self.category != ix {
            self.shortcuts.cancel_recording();
            self.category = ix;
            self.card_motion.clear();
            self.close_dropdown(cx);
            crate::components::Switch::settle();
            // Start at the top when switching category.
            self.scroll.set_offset(point(px(0.), px(0.)));
            changed = true;
        }
        if changed {
            cx.notify();
        }
    }

    /// Up and Down on the categories (Home and End too): selects that category and shows its
    /// page, as Windows Settings does.
    fn nav_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let last = PAGES.len() - 1;
        let at = self.category.min(last);
        let to = match key {
            "up" => at.saturating_sub(1),
            "down" => (at + 1).min(last),
            "home" => 0,
            "end" => last,
            _ => return false,
        };
        self.show_category(to, cx);
        true
    }

    /// The category list on the left of the paper.
    fn render_nav(&self, compact: bool, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let selected = self.category.min(PAGES.len() - 1);
        self.category_glide.target(Some(&selected));
        let highlight = crate::motion::Look {
            fill: theme::selection(),
            line: None,
            radius: theme::r_8(),
        };
        let nav_held = self.nav_focus.is_focused(window);
        // The ring goes on the selected category rather than round the whole column.
        let nav_ring = nav_held && window.last_input_was_keyboard();
        div()
            .id("settings-nav")
            .a11y(gpui::Role::TabList, t!("settings.title"))
            .track_focus(&self.nav_focus)
            .key_stop_plain()
            .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
                if !event.keystroke.modifiers.modified() && this.nav_key(&event.keystroke.key, cx)
                {
                    cx.stop_propagation();
                }
            }))
            .flex_none()
            .w(if compact { nav_w_compact() } else { nav_w() })
            .h_full()
            .relative()
            .track_scroll(&self.category_bounds)
            .p(theme::s_8())
            .flex()
            .flex_col()
            .gap(theme::s_2())
            .border_r_1()
            .border_color(theme::line())
            .child(self.category_glide.layer(self.category_bounds.clone()))
            .children(
                PAGES
                    .iter()
                    .enumerate()
                    .map(|(ix, def)| {
                        let title = page_title(def);
                        let on = ix == selected;
                        div()
                            .id(("settings-category", ix))
                            .debug_selector(move || format!("settings-category-{ix}"))
                            .a11y_lazy(gpui::Role::Tab, {
                                let title = title.clone();
                                move || title.to_string()
                            })
                            .aria_selected(on)
                            // Read as focused while the categories have the focus, not while a
                            // control on the page under them does.
                            .when(on && nav_held, gpui::StatefulInteractiveElement::aria_active_descendant)
                            .when(on && nav_ring, |d| d.shadow(crate::theme::focus_ring()))
                            .relative()
                            .h(theme::h_row() + theme::s_4())
                            .px(theme::s_12())
                            .flex()
                            .items_center()
                            .gap(theme::s_12())
                            .rounded(theme::r_8())
                            .cursor_pointer()
                            .when(on, |d| {
                                d.when(!self.category_glide.moving(), |d| d.bg(highlight.fill))
                                    .child(self.category_glide.mark(highlight))
                            })
                            .when(!on, |d| {
                                d.text_color(theme::text_muted())
                                    .hover(|s| s.bg(theme::wash()).text_color(theme::text()))
                            })
                            .when(compact, |d| d.tooltip(super::tooltip(title.clone())))
                            .child(
                                svg()
                                    .path(def.icon.path())
                                    .flex_none()
                                    .size(theme::icon())
                                    .text_color(if on {
                                        theme::text()
                                    } else {
                                        theme::text_subtle()
                                    }),
                            )
                            .when(!compact, |d| {
                                d.child(
                                    div()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .when(on, |d| d.font_weight(theme::FW_STRONG))
                                        .child(title),
                                )
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.show_category(ix, cx);
                            }))
                    })
                    .collect::<Vec<_>>(),
            )
            .into_any_element()
    }

    /// The selected category, or the search's hits while a query is typed. Every row notes itself
    /// as it is built (`search.rs`): while searching, every page is built for the hits.
    fn render_content(
        &self,
        s: &Settings,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let card_fractions = self
            .card_motion
            .keys()
            .map(|&id| (id, self.card_fraction(id, self.expanded.contains(id), cx)))
            .collect();
        let ui = Ui {
            open: self
                .dropdown
                .as_ref()
                .map(|d| (d.id, d.keyboard.then_some(d.cursor))),
            view: cx.entity().downgrade(),
            viewport: window.viewport_size(),
            list_scroll: self.list_scroll.clone(),
            panel: Rc::clone(&self.dropdown_panel),
            buttons: Rc::clone(&self.dropdown_buttons),
            card_fractions,
            card_heights: Rc::clone(&self.card_heights),
        };
        let page = Page {
            s,
            panel: self,
            ui: &ui,
            window,
        };
        let selected = self.category.min(PAGES.len() - 1);
        let query = self.search.query(cx);
        self.search.begin(&query, selected);
        if query.is_empty() {
            let def = &PAGES[selected];
            search::page(selected);
            let cards = (def.draw)(&page, cx);
            search::finish();
            let title = page_title(def);
            return vec![
                div()
                    .id("settings-page-title")
                    .a11y(gpui::Role::Heading, title.clone())
                    .aria_level(1)
                    .pb(theme::s_4())
                    .map(theme::type_page_title)
                    .child(title)
                    .into_any_element(),
                div()
                    .flex()
                    .flex_col()
                    .gap(theme::s_8())
                    .children(cards)
                    .with_animation(
                        ("settings-category-body", selected),
                        rows::anim(),
                        |el, t| crate::motion::slide_in(el, t, 0., rows::ANIM_SLIDE),
                    )
                    .into_any_element(),
            ];
        }
        for (ix, def) in PAGES.iter().enumerate() {
            search::page(ix);
            (def.draw)(&page, cx);
        }
        let found = search::finish();
        let pages: Vec<(SharedString, Icon)> = PAGES
            .iter()
            .map(|def| (page_title(def), def.icon))
            .collect();
        let focused = self.search.input.focus_handle(cx).is_focused(window);
        vec![self.search.results(&query, found, &pages, focused, cx)]
    }
}

impl Render for SettingsPanel {
    #[expect(
        clippy::too_many_lines,
        reason = "Keep the settings panel layout with navigation and focus handling."
    )]
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::redraw::drawing(cx.entity_id());
        self.tick_card_motion(window, cx);
        self.sync_dropdown_popup(window, cx);
        let s = SettingsStore::global(cx).read(cx).settings.clone();
        let query = self.search.query(cx);
        // Reschedule on paint so a hidden Settings tab does not keep polling the index.
        if self.category == SEARCH
            && query.is_empty()
            && !self.activity_refresh_pending
            && crate::global_search::GlobalSearch::global(cx).is_some()
        {
            self.activity_refresh_pending = true;
            cx.spawn(async |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(5))
                    .await;
                let _ = this.update(cx, |this, cx| {
                    this.activity_refresh_pending = false;
                    if this.category == SEARCH {
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        let file_search = (!query.is_empty()).then(|| search::file_search_entry(query, cx));
        #[cfg(windows)]
        let uninstall_dialog = self.render_uninstall_dialog(cx);
        #[cfg(not(windows))]
        let uninstall_dialog: Option<AnyElement> = None;
        let compact = window.viewport_size().width < nav_compact_below();
        // The control with the focus went (a row's button that closed with what it did): the page
        // takes the focus, so the keys keep working (#322).
        if window.focused(cx).is_none() {
            let focus = self.focus.clone();
            cx.defer_in(window, move |_, window, cx| {
                if window.focused(cx).is_none() {
                    window.focus(&focus, cx);
                }
            });
        }
        crate::keynav::set_view(Some(self.scroll.clone()));
        let nav = self.render_nav(compact, window, cx);
        let content = self.render_content(&s, window, cx);
        let accent_dialog = appearance::accent_dialog(self, window, cx);
        let body = div()
            .id("settings-scroll")
            .w_full()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .flex()
            .flex_col()
            .child(
                // Centered column with symmetric padding.
                div()
                    .w_full()
                    .px(theme::s_32())
                    .pt(theme::s_24())
                    .pb(theme::s_32())
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .w_full()
                            .max_w(page_max_w())
                            .flex()
                            .flex_col()
                            .gap(theme::s_4())
                            .children(content),
                    ),
            );
        div()
            .id("settings-page")
            .a11y(gpui::Role::Group, t!("settings.title"))
            .key_context("SettingsPage")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::close))
            .on_action(cx.listener(Self::dropdown_up))
            .on_action(cx.listener(Self::dropdown_down))
            .on_action(cx.listener(Self::dropdown_accept))
            .on_action(cx.listener(Self::next_control))
            .on_action(cx.listener(Self::prev_control))
            .on_action(cx.listener(Self::other_area))
            .on_action(cx.listener(Self::focus_settings_search))
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(
                // Same paper surface as the file list.
                div()
                    .debug_selector(|| "settings-paper".to_owned())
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
                    .child(
                        div().size_full().flex().child(nav).child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .child(body)
                                .children(file_search),
                        ),
                    )
                    .child(crate::scrollbar::scrollbar(
                        self.scroll.clone(),
                        Rc::clone(&self.scrollbar_drag),
                    ))
                    .children(uninstall_dialog)
                    .children(accent_dialog),
            )
    }
}

/// What tests read of the Settings view.
#[cfg(test)]
impl SettingsPanel {
    pub(crate) fn accent_input_for_test(&self) -> Entity<TextInput> {
        self.accent_input.clone()
    }

    /// Vertical scroll offsets of the page and of the report text box.
    pub(crate) fn scroll_for_test(&self) -> (Pixels, Pixels) {
        (self.scroll.offset().y, self.report_scroll.offset().y)
    }

    /// The open dropdown's list as placed on the screen (physical pixels), once placed.
    pub(crate) fn dropdown_placed_for_test(&self) -> Option<crate::popup::ScreenRect> {
        self.dropdown.as_ref()?.popup.placed()
    }

    /// The open dropdown's list as last drawn on the screen (physical pixels).
    pub(crate) fn dropdown_drawn_for_test(&self) -> Option<crate::popup::ScreenRect> {
        self.dropdown.as_ref()?.popup.drawn_on_screen()
    }

    /// The open dropdown's keyboard cursor and whether it is shown.
    pub(crate) fn dropdown_cursor_for_test(&self) -> Option<(usize, bool)> {
        let dropdown = self.dropdown.as_ref()?;
        Some((dropdown.cursor, dropdown.keyboard))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Global page's index is the one the "Import Iris settings" menu opens.
    #[test]
    fn global_is_the_page_the_import_opens() {
        assert_eq!(PAGES[GENERAL].title, "settings.general");
    }

    #[gpui::test]
    fn the_settings_category_highlight_glides_only_with_motion(cx: &mut gpui::TestAppContext) {
        crate::motion::force_for_test(true);
        let fs = iris_core::fake::FakeFs::new();
        let (panel, cx) =
            cx.add_window_view(|window, cx| SettingsPanel::new(fs, Rc::default(), window, cx));
        cx.run_until_parked();
        let first = cx
            .debug_bounds("settings-category-0")
            .expect("first category");
        let second = cx
            .debug_bounds("settings-category-1")
            .expect("second category");
        cx.simulate_click(second.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        panel.update(cx, |this, _| {
            assert_eq!(this.category, 1);
            assert_eq!(this.category_glide.moving_from(), Some(first));
        });
        crate::motion::force_for_test(false);
        cx.simulate_click(first.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        panel.update(cx, |this, _| {
            assert_eq!(this.category, 0);
            assert!(!this.category_glide.moving());
        });
    }

    #[gpui::test]
    fn expander_card_animates_both_open_and_close(cx: &mut gpui::TestAppContext) {
        cx.update(|_| crate::motion::force_for_test(true));
        let fs = iris_core::fake::FakeFs::new();
        let (panel, cx) =
            cx.add_window_view(|window, cx| SettingsPanel::new(fs, Rc::default(), window, cx));
        // "tint" starts collapsed; toggling it starts an opening transition.
        panel.update(cx, |this, cx| {
            assert!(!this.expanded.contains("tint"));
            this.toggle_card("tint", cx);
            assert!(this.expanded.contains("tint"));
            assert!(this.card_motion.contains_key("tint"));
            assert!(this.card_fraction("tint", true, cx) <= 0.01);
        });
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(110));
        panel.update(cx, |this, cx| {
            let mid = this.card_fraction("tint", true, cx);
            assert!(mid > 0.1 && mid < 0.99, "opening mid={mid}");
        });
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(150));
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        panel.update(cx, |this, cx| {
            assert!(!this.card_motion.contains_key("tint"));
            assert!((this.card_fraction("tint", true, cx) - 1.).abs() < 0.01);
            // Collapsing starts a smooth closing transition from 1 -> 0.
            this.toggle_card("tint", cx);
            assert!(!this.expanded.contains("tint"));
            assert!(this.card_motion.contains_key("tint"));
            assert!(this.card_fraction("tint", false, cx) >= 0.99);
        });
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(110));
        panel.update(cx, |this, cx| {
            let mid = this.card_fraction("tint", false, cx);
            assert!(mid > 0.01 && mid < 0.9, "closing mid={mid}");
        });
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(150));
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        panel.update(cx, |this, cx| {
            assert!(!this.card_motion.contains_key("tint"));
            assert!(this.card_fraction("tint", false, cx) <= 0.01);
        });
    }
}
