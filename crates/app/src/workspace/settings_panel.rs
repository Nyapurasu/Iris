//! Settings dialog (Ctrl+,, the sidebar Settings entry, or the title bar context menu).
//!
//! The dialog sits over the current workspace. Categories are on the left and the selected
//! category is on the right. Each setting is a card
//! (icon, name and description, control on the right). Controls are a switch, a dropdown, or an
//! expander for choices that need a preview.
//!
//! Every change applies immediately and autosaves (`SettingsStore`); there is no Apply button.
//! Toggles found elsewhere (tab layout, density, preview pane, whole-PC search) are mirrored here.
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
use crate::home::RecentFiles;
use crate::keynav::KeyStop as _;
use crate::redraw::Stores;
use crate::scrollbar::ScrollbarDrag;
use crate::settings::{Accent, Settings, SettingsStore};
use crate::text_input::TextInput;
use crate::theme::{self, UiFont as _};

mod about;
mod appearance;
mod backup;
mod context_menu;
mod extensions;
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

pub(crate) use rows::{flyout_switch, flyout_switch_action};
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
    Held, OnPick, TileLook, accent_swatches, radio_group_with, theme_tiles, tile_with,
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
        KeyBinding::new("ctrl-,", OpenSettings, Some("SettingsPage")),
        KeyBinding::new("ctrl-w", super::CloseTab, Some("SettingsPage")),
        KeyBinding::new("ctrl-f4", super::CloseTab, Some("SettingsPage")),
        KeyBinding::new("ctrl-n", super::NewWindow, Some("SettingsPage")),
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

/// The window's Settings dialog and where to return keyboard focus when it closes.
pub(super) struct SettingsDialog {
    pub(super) panel: Entity<SettingsPanel>,
    focus: FocusHandle,
    previous_focus: Option<FocusHandle>,
    previous_view: gpui::EntityId,
    entrance: crate::motion::Cue,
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
    /// Only drawn for the exit animation after Settings gives up focus.
    dismissing: bool,
    system_scale: u32,
    drive_choices: Vec<crate::shell::Place>,
    /// The window's file system, which the background image's thumbnail is read from.
    fs: Arc<dyn iris_core::Fs>,
    recent_files: Entity<RecentFiles>,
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
    custom_accent: crate::components::DialogSlot<crate::theme::PickerColor>,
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
    pub(super) menu_fields: [Entity<TextInput>; 5],
    /// About › Updates: the download route (`update_route.rs`).
    route_input: Entity<TextInput>,
    index_interval_input: Entity<TextInput>,
    /// The external copy and preview programs' command lines (`external.rs`).
    tag_input: Entity<TextInput>,
    copy_input: Entity<TextInput>,
    preview_input: Entity<TextInput>,
    preview_switch_input: Entity<TextInput>,
    start_folder_input: Entity<TextInput>,
    new_tab_folder_input: Entity<TextInput>,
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
    /// The scrollbar of that list.
    list_scrollbar: ScrollbarDrag,
    /// The open dropdown's list, as last drawn, for the window it is shown in.
    dropdown_panel: Rc<RefCell<Option<rows::PanelBuilder>>>,
    /// Which dropdown it is (`Single::serial`), 0 while none is open.
    dropdown_shown: Rc<Cell<u64>>,
    /// Where each dropdown's button is in the window.
    dropdown_buttons: Rc<RefCell<HashMap<gpui::SharedString, Bounds<Pixels>>>>,
    /// The window the open dropdown's list is shown in, which the workspace draws again first
    /// thing next frame. Shared with it, so the list also goes once the page is gone.
    dropdown_window: Rc<Cell<Option<gpui::AnyWindowHandle>>>,
    /// Thumbnail of the background image, decoded in the background when it changes.
    backdrop: Option<appearance::BackdropThumb>,
    /// Whether the opacity slider is being dragged.
    slider_drag: Rc<Cell<bool>>,
    /// "Remove Iris from this PC" confirmation, when open.
    #[cfg(windows)]
    pub(super) uninstall: crate::components::DialogSlot<super::uninstall_page::UninstallAsk>,
    /// Video extension runtime choice ("Bundle FFmpeg" vs "Use local FFmpeg"), when open.
    video_install: crate::components::DialogSlot<extensions::VideoInstallAsk>,
    delete_indexes: crate::components::DialogSlot<search_page::DeleteIndexesAsk>,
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

/// Below this dialog width the category list shows icons only.
fn nav_compact_below() -> gpui::Pixels {
    crate::theme::scaled_px(760.)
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
    PageDef {
        title: extensions::TITLE,
        icon: Icon::KfDownload,
        draw: extensions::draw,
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
                    .hover(|s| s.bg(theme::sidebar_hover()))
            })
            .when(!open, |d| {
                d.text_color(theme::text_muted())
                    .hover(|s| s.bg(theme::sidebar_hover()).text_color(theme::text()))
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
            .on_click(self.on_window(|this, _: &ClickEvent, window, cx| {
                this.open_settings(&OpenSettings, window, cx);
            }))
    }
}

/// The guide collapses index options, while settings keeps their positions stable.
#[derive(gpui::IntoElement)]
pub(super) struct SearchSection {
    pub key: &'static str,
    pub on: bool,
    pub collapse: bool,
    pub content: AnyElement,
}

impl gpui::RenderOnce for SearchSection {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = crate::motion::control_fraction(self.key, self.on, window, cx);
        if self.collapse && !self.on && t <= 0. {
            return div().into_any_element();
        }
        let opacity = if self.collapse { t } else { 0.45 + 0.55 * t };
        let body = div()
            .when(self.collapse && t < 1., |d| {
                d.max_h(theme::scaled_px(240.) * t).overflow_hidden()
            })
            .child(self.content);
        if self.on {
            body.opacity(opacity).into_any_element()
        } else {
            rows::dimmed(false, body.into_any_element(), opacity)
        }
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
        if let Some(page) = &self.settings_dialog {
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
        if self.layout_editor.is_some() {
            return;
        }
        if let Some(dialog) = &self.settings_dialog {
            window.focus(&dialog.focus, cx);
            return;
        }
        self.settings_closing = None;
        self.dismiss_sidebar_peek(cx);
        let previous_focus = window.focused(cx);
        let previous_view = self.active_view().entity_id();
        let fs = Arc::clone(&self.services.fs);
        let shell = Arc::clone(&self.services.shell);
        let popup = Rc::clone(&self.dropdown_window);
        let drives = self
            .active_view()
            .read(cx)
            .places
            .iter()
            .filter(|p| matches!(p.kind, crate::shell::PlaceKind::Drive { .. }))
            .cloned()
            .collect();
        let panel = cx.new(|cx| {
            let mut panel = SettingsPanel::new(fs, shell, popup, window, cx);
            panel.drive_choices = drives;
            panel
        });
        let focus = panel.read(cx).focus.clone();
        window.focus(&focus, cx);
        let events = cx.subscribe_in(&panel, window, Self::on_settings_event);
        let mut entrance = crate::motion::Cue::default();
        entrance.fire();
        self.settings_dialog = Some(SettingsDialog {
            panel,
            focus,
            previous_focus,
            previous_view,
            entrance,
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
            SettingsEvent::Close => self.dismiss_settings(window, cx),
            SettingsEvent::EditLayout => self.open_layout_editor(window, cx),
            SettingsEvent::Reveal(path) => self.reveal_in_tab(path, window, cx),
            SettingsEvent::SearchFiles(query) => {
                self.dismiss_settings(window, cx);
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
            SettingsEvent::WhatsNew(mode) => {
                self.dismiss_settings(window, cx);
                self.open_whats_new(mode.clone(), window, cx);
            }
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
                if let Some(page) = &self.settings_dialog {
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

    /// The Settings view, while the dialog is open.
    fn settings_view(&self) -> Option<WeakEntity<SettingsPanel>> {
        self.settings_dialog.as_ref().map(|p| p.panel.downgrade())
    }

    pub(super) fn close_settings(
        &mut self,
        _: &CloseSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(dialog) = &self.settings_dialog {
            dialog
                .panel
                .update(cx, |panel, cx| panel.close(&CloseSettings, window, cx));
        }
    }

    fn dismiss_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(dialog) = self.settings_dialog.take() {
            let animate = crate::motion::enabled();
            dialog.panel.update(cx, |panel, cx| {
                panel.close_dropdown(cx);
                panel.dismissing = animate;
                if animate {
                    cx.notify();
                }
            });
            if let Some(focus) = dialog.previous_focus
                && dialog.previous_view == self.active_view().entity_id()
            {
                window.focus(&focus, cx);
            } else {
                self.focus_active(window, cx);
            }
            crate::motion::Leaving::start(
                self,
                dialog.panel,
                |this| &mut this.settings_closing,
                cx,
            );
            cx.notify();
        }
    }

    /// Closes Settings and shows `path`, selected, in the active tab (not in File Explorer:
    /// someone who opens folders in Iris expects Iris here too).
    fn reveal_in_tab(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
            return;
        };
        self.dismiss_settings(window, cx);
        let name = Arc::from(name.to_string_lossy().as_ref());
        let dir = dir.to_path_buf();
        self.active_view().clone().update(cx, |v, cx| {
            v.navigate_selecting(dir, iris_core::NavKind::New, Some(name), cx);
        });
    }

    /// Whether Settings is visible. The layout editor temporarily takes its place.
    pub(super) fn settings_open(&self) -> bool {
        self.settings_dialog.is_some() && self.layout_editor.is_none()
    }

    pub(super) fn settings_overlay_visible(&self) -> bool {
        self.settings_open() || self.settings_closing.is_some() && crate::motion::enabled()
    }

    pub(super) fn settings_focus(&self) -> Option<FocusHandle> {
        self.settings_dialog
            .as_ref()
            .filter(|_| self.settings_open())
            .map(|dialog| dialog.focus.clone())
    }

    pub(super) fn render_settings_dialog(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let Some(dialog) = self
            .settings_dialog
            .as_ref()
            .filter(|_| self.settings_open())
        else {
            return self.render_closing_settings();
        };
        let panel = dialog.entrance.slide(
            div().occlude().child(dialog.panel.clone()),
            window,
            crate::motion::ease_out_soft,
            0.,
            f32::from(theme::s_12()),
        );
        let backdrop = dialog.entrance.slide(
            div()
                .id("settings-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .bg(theme::veil())
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.close_settings(&CloseSettings, window, cx);
                })),
            window,
            crate::motion::ease_out_soft,
            0.,
            0.,
        );
        Some(
            div()
                .id("settings-overlay")
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .on_action(
                    cx.listener(|this, _: &super::edit_layout::EditLayout, window, cx| {
                        this.open_layout_editor(window, cx);
                    }),
                )
                .on_action(cx.listener(Self::new_window))
                .child(backdrop)
                .child(panel)
                .into_any_element(),
        )
    }

    fn render_closing_settings(&self) -> Option<AnyElement> {
        let ghost = self
            .settings_closing
            .as_ref()
            .filter(|_| crate::motion::enabled())?;
        let content = div()
            .size_full()
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .child(div().absolute().inset_0().bg(theme::veil()))
            .child(ghost.value.clone())
            .with_animation(ghost.id("settings-exit"), crate::motion::exit(), |el, t| {
                // The padding shifts the centered panel down, and one opacity fades its shadow
                // and the backdrop on the same timeline.
                el.pt(theme::s_12() * crate::motion::ease_in(t))
                    .opacity(1. - crate::motion::ease_out_soft(t))
            });
        Some(
            div()
                .id("settings-closing")
                .a11y_node(gpui::accesskit::Node::set_hidden)
                .absolute()
                .inset_0()
                .child(content)
                .child(
                    div()
                        .id("settings-exit-cover")
                        .absolute()
                        .inset_0()
                        .occlude(),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
impl Workspace {
    /// The Settings view, while the dialog is open.
    pub(crate) fn settings_panel_for_test(&self) -> Option<Entity<SettingsPanel>> {
        self.settings_dialog.as_ref().map(|p| p.panel.clone())
    }
}

impl SettingsPanel {
    #[expect(
        clippy::too_many_lines,
        reason = "the page's whole state is made here, field by field"
    )]
    fn new(
        fs: Arc<dyn iris_core::Fs>,
        shell: Arc<dyn crate::shell::Shell>,
        dropdown_window: Rc<Cell<Option<gpui::AnyWindowHandle>>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        crate::components::Switch::settle();
        let settings = SettingsStore::global(cx).read(cx).settings.clone();
        let mut subscriptions = Vec::new();
        let recent_files = RecentFiles::global(shell, cx);
        subscriptions.push(cx.observe(&recent_files, |_, _, cx| cx.notify()));
        recent_files.update(cx, RecentFiles::refresh);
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
        let menu_fields = [
            t!("menuorder.group_name"),
            t!("owncmd.name_hint"),
            t!("openwith.placeholder"),
            t!("owncmd.arguments"),
            t!("owncmd.types_hint"),
        ]
        .map(|hint| cx.new(|cx| TextInput::new(hint.into_owned(), cx).key_stop()));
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
        let new_tab_folder_input = cx.new(|cx| {
            let mut input = TextInput::new("C:\\", cx).key_stop();
            input.set_text(settings.new_tab_folder.clone(), cx);
            input
        });
        subscriptions.push(cx.subscribe_in(
            &new_tab_folder_input,
            window,
            |this, input, event, window, cx| {
                this.on_command_input(input, event, |s| &mut s.new_tab_folder, window, cx);
            },
        ));
        let start_folder_input = cx.new(|cx| {
            let mut input = TextInput::new("C:\\", cx).key_stop();
            input.set_text(settings.start_folder.clone(), cx);
            input
        });
        subscriptions.push(cx.subscribe_in(
            &start_folder_input,
            window,
            |this, input, event, window, cx| {
                this.on_command_input(input, event, |s| &mut s.start_folder, window, cx);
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
        subscriptions
            .push(cx.observe_global::<crate::explorer::menu::SeenMenu>(|_, cx| cx.notify()));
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
            dismissing: false,
            system_scale: crate::platform::sys::system_text_scale(),
            drive_choices: Vec::new(),
            fs,
            recent_files,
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
            custom_accent: crate::components::DialogSlot::new(),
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
            menu_fields,
            app_input,
            route_input,
            index_interval_input,
            tag_input: cx.new(|cx| TextInput::new(t!("tag.name").into_owned(), cx).key_stop()),
            copy_input,
            preview_input,
            preview_switch_input,
            start_folder_input,
            new_tab_folder_input,
            shortcuts,
            gestures,
            favorites,
            backup: None,
            dropdown: None,
            list_scroll: UniformListScrollHandle::new(),
            list_scrollbar: ScrollbarDrag::default(),
            dropdown_panel: Rc::default(),
            dropdown_shown: Rc::default(),
            dropdown_buttons: Rc::default(),
            dropdown_window,
            backdrop: None,
            slider_drag: Rc::default(),
            #[cfg(windows)]
            uninstall: crate::components::DialogSlot::new(),
            video_install: crate::components::DialogSlot::new(),
            delete_indexes: crate::components::DialogSlot::new(),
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
        if self.delete_indexes.is_open() {
            self.close_delete_indexes(window, cx);
        } else if self.video_install.is_open() {
            self.close_video_install(window, cx);
        } else if self.custom_accent.is_open() {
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
        old.popup.dismiss(cx);
        cx.notify();
        true
    }

    /// Before the page draws: the open dropdown's list is shown in a window of its own under its
    /// button (`popup.rs`), drawn with what the page draws now. The workspace draws the window
    /// shown last frame again first (see `dropdown_window`).
    fn sync_dropdown_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(dropdown) = self.dropdown.as_mut() {
            self.dropdown_shown.set(dropdown.popup.serial());
            let Some(button) = self.dropdown_buttons.borrow().get(&dropdown.id).copied() else {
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
        crate::keynav::next_within(&self.focus, window, cx);
    }

    /// Shift+Tab: the previous control on the page.
    fn prev_control(&mut self, _: &PrevControl, window: &mut Window, cx: &mut Context<Self>) {
        self.close_dropdown(cx);
        crate::keynav::prev_within(&self.focus, window, cx);
    }

    /// F6 and Shift+F6: between the categories and the page's controls.
    fn other_area(&mut self, _: &OtherArea, window: &mut Window, cx: &mut Context<Self>) {
        self.close_dropdown(cx);
        if self.nav_focus.is_focused(window) {
            // The categories come first in Tab order: the next stop is the page's first control.
            crate::keynav::next_within(&self.focus, window, cx);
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
            if PAGES[ix].title == extensions::TITLE {
                crate::extensions::enter(cx);
            }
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
            .border_color(theme::line_strong())
            .bg(theme::wash())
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
                                        theme::text_muted()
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
                .map(|d| (d.id.clone(), d.keyboard.then_some(d.cursor))),
            view: cx.entity().downgrade(),
            viewport: window.viewport_size(),
            list_scroll: self.list_scroll.clone(),
            list_scrollbar: Rc::clone(&self.list_scrollbar),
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
        reason = "keeps the layout and its interaction handlers together"
    )]
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::redraw::drawing(cx.entity_id());
        let dismissing = self.dismissing;
        if !dismissing {
            self.tick_card_motion(window, cx);
            self.sync_dropdown_popup(window, cx);
        }
        let s = SettingsStore::global(cx).read(cx).settings.clone();
        let query = self.search.query(cx);
        // Reschedule on paint only while Settings is visible.
        if !dismissing
            && self.category == SEARCH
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
        let viewport = window.viewport_size();
        let margin = theme::s_24() * 2.;
        let width = (viewport.width - margin).clamp(px(1.), theme::scaled_px(1120.));
        let height = (viewport.height - margin).clamp(px(1.), theme::scaled_px(780.));
        let compact = width < nav_compact_below();
        // The control with the focus went (a row's button that closed with what it did): the page
        // takes the focus, so the keys keep working (#322).
        if !dismissing && window.focused(cx).is_none() {
            let focus = self.focus.clone();
            cx.defer_in(window, move |_, window, cx| {
                if window.focused(cx).is_none() {
                    window.focus(&focus, cx);
                }
            });
        }
        if !dismissing {
            crate::keynav::set_view(Some(self.scroll.clone()));
        }
        let nav = self.render_nav(compact, window, cx);
        let content = self.render_content(&s, window, cx);
        let accent_dialog = appearance::accent_dialog(self, window, cx);
        let video_install_dialog = extensions::video_install_dialog(self, window, cx);
        let delete_indexes_dialog = self.delete_indexes_dialog(cx);
        let close = t!("props.close").into_owned();
        let header = div()
            .flex_none()
            .h(theme::h_ctl() + theme::s_20())
            .px(theme::s_16())
            .flex()
            .items_center()
            .gap(theme::s_16())
            .bg(theme::wash())
            .border_b_1()
            .border_color(theme::line_strong())
            .child(
                div()
                    .flex_none()
                    .map(theme::type_dialog_title)
                    .child(t!("settings.title").into_owned()),
            )
            .child(
                div().flex_1().min_w_0().flex().justify_center().child(
                    div()
                        .w_full()
                        .max_w(theme::scaled_px(440.))
                        .child(search::search_box(&self.search, window, cx)),
                ),
            )
            .child(
                crate::components::IconButton::new("settings-close", Icon::Close, close.clone())
                    .quiet()
                    .key_stop()
                    .into_div()
                    .tooltip(crate::workspace::tooltip(close))
                    .on_click(cx.listener(|panel, _: &ClickEvent, window, cx| {
                        panel.close(&CloseSettings, window, cx);
                    })),
            );
        let body = div()
            .id("settings-scroll")
            .debug_selector(|| "settings-scroll".to_owned())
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
            .debug_selector(move || {
                if dismissing {
                    "settings-dialog-closing"
                } else {
                    "settings-dialog"
                }
                .to_owned()
            })
            .a11y(gpui::Role::Dialog, t!("settings.title"))
            .key_context("SettingsPage")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::close))
            .on_action(cx.listener(|panel, _: &super::CloseTab, window, cx| {
                panel.close(&CloseSettings, window, cx);
            }))
            .on_action(
                cx.listener(|panel, _: &crate::explorer::GoBack, window, cx| {
                    panel.close(&CloseSettings, window, cx);
                }),
            )
            .on_action(cx.listener(|panel, _: &OpenSettings, window, cx| {
                window.focus(&panel.focus, cx);
            }))
            .on_action(cx.listener(Self::dropdown_up))
            .on_action(cx.listener(Self::dropdown_down))
            .on_action(cx.listener(Self::dropdown_accept))
            .on_action(cx.listener(Self::next_control))
            .on_action(cx.listener(Self::prev_control))
            .on_action(cx.listener(Self::other_area))
            .on_action(cx.listener(Self::focus_settings_search))
            .on_action(
                cx.listener(|panel, _: &crate::explorer::FocusSearch, window, cx| {
                    panel.focus_settings_search(&crate::explorer::FocusFilter, window, cx);
                }),
            )
            .on_action(cx.listener(
                |panel, _: &crate::explorer::FocusComputerSearch, window, cx| {
                    panel.focus_settings_search(&crate::explorer::FocusFilter, window, cx);
                },
            ))
            .on_action(
                cx.listener(|panel, _: &crate::explorer::FocusPathBar, window, cx| {
                    panel.focus_settings_search(&crate::explorer::FocusFilter, window, cx);
                }),
            )
            .w(width)
            .h(height)
            .flex()
            .flex_col()
            .text_color(theme::text())
            .ui_font()
            .text_size(theme::fs_14())
            .rounded(theme::r_paper())
            .bg(theme::overlay())
            .border_1()
            .border_color(theme::line_strong())
            .shadow(theme::elev_float())
            .overflow_hidden()
            .child(header)
            .child(
                div()
                    .debug_selector(|| "settings-paper".to_owned())
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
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
                                .children(crate::explorer::edge_scroller(
                                    self.scroll.clone(),
                                    crate::explorer::ScrollAxis::Vertical,
                                    cx,
                                ))
                                .children(file_search),
                        ),
                    )
                    .child(crate::scrollbar::scrollbar(
                        self.scroll.clone(),
                        Rc::clone(&self.scrollbar_drag),
                    ))
                    .children(uninstall_dialog)
                    .children(accent_dialog)
                    .children(video_install_dialog)
                    .children(delete_indexes_dialog),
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

    /// Lists these as the installed fonts (the real list comes from the system).
    pub(crate) fn set_fonts_for_test(&mut self, names: &[String]) {
        self.fonts = Rc::new(names.iter().cloned().map(SharedString::from).collect());
    }

    /// Scroll offset and the most it can scroll, of the long dropdown list (fonts).
    pub(crate) fn list_scroll_for_test(&self) -> (Pixels, Pixels) {
        let handle = self.list_scroll.0.borrow().base_handle.clone();
        (-handle.offset().y, handle.max_offset().y)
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
        let (panel, cx) = cx.add_window_view(|window, cx| {
            SettingsPanel::new(
                fs,
                Arc::new(crate::tests::FakeShell::default()),
                Rc::default(),
                window,
                cx,
            )
        });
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
        let (panel, cx) = cx.add_window_view(|window, cx| {
            SettingsPanel::new(
                fs,
                Arc::new(crate::tests::FakeShell::default()),
                Rc::default(),
                window,
                cx,
            )
        });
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
