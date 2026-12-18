//! Window caption and pane navigation and search controls.

use crate::workspace::edit_layout::{ActionZone, ToolbarEdit, ToolbarItem};
use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, Bounds, ClickEvent, Context, FocusHandle, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, Window, div, prelude::*, px,
};
use rust_i18n::t;

use super::{Explorer, ExplorerEvent, GoBack};
use crate::a11y::A11yExt as _;
use crate::assets::Icon;
use crate::theme;

/// A path bar narrower than this shows only "… › current folder" (no trailing ›, little blank
/// end), so the current folder's name keeps some room. The selection's buttons fold into "⋯"
/// before they would push the path bar below its share of the row (`fold::path_bar_width`,
/// wider than this), so only a pane too narrow for that share gets here (#388, #528).
pub(super) fn path_compact_below() -> gpui::Pixels {
    crate::theme::scaled_px(200.)
}
/// The path bar keeps at least this much of the pane row even when the row has no room for its
/// share; the selection's buttons give way first.
fn path_min() -> gpui::Pixels {
    crate::theme::scaled_px(160.)
}
/// The same in a split pane, half as wide with more view buttons: still "… › current folder".
fn path_min_split() -> gpui::Pixels {
    crate::theme::scaled_px(64.)
}

/// Title row state kept between frames.
#[derive(Default)]
pub(crate) struct TopRow {
    pub(super) draft: Option<super::search_draft::DraftSearch>,
    pub(super) draft_workers: Option<super::search_draft::DraftWorkers>,
    pub(super) address_formats: Vec<iris_core::index_query::FileFormat>,
    pub(super) format_bar: crate::search_formats::Bar,
    pub(super) draft_generation: u64,
    pub(super) dropdown: super::search_dropdown::SearchDropdown,
    pub(super) address_popup: Rc<Cell<Bounds<Pixels>>>,
    back_hold: Option<(Point<Pixels>, gpui::Task<()>)>,
    history_opened_by_hold: bool,
}

impl Explorer {
    /// The window caption keeps a drag target across every gap between controls.
    #[cfg(test)]
    pub(crate) fn render_title_row(
        title: String,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let caption_w = theme::h_ctl() * 3. + theme::s_8();
        div()
            .id("title-row")
            .debug_selector(|| "title-row".to_owned())
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .h(theme::h_bar())
            .children(Self::title_drag_bands(caption_w, cx))
            .child(
                Self::title_drag("title-middle", cx)
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .pl(theme::s_12())
                    .child(
                        div()
                            .truncate()
                            .text_color(theme::text_muted())
                            .child(title),
                    ),
            )
            .child(
                Self::title_drag("caption-lead", cx)
                    .debug_selector(|| "caption-lead".to_owned())
                    .w(theme::s_8()),
            )
            .child(super::view::buttons::caption_buttons(window))
            .child(Self::title_drag("title-end", cx).w(theme::s_8()))
            .into_any_element()
    }

    /// Empty title bar between controls: drags the window and maximizes on double click (the
    /// system handles both through the caption hit test); right click opens the window menu.
    ///
    /// Only ever a sibling of controls: the system asks GPUI about the topmost window control
    /// area under the pointer, so a drag area around a control would take its clicks.
    #[cfg(test)]
    fn title_drag(
        id: impl Into<gpui::ElementId>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .flex_none()
            .h_full()
            .window_control_area(gpui::WindowControlArea::Drag)
            // Click on empty title bar space ends path editing (not consumed, so the window still
            // drags).
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    this.cancel_path_edit(window, cx);
                }),
            )
            .on_mouse_up(
                MouseButton::Right,
                cx.listener(|_, e: &MouseUpEvent, _, cx| {
                    cx.emit(ExplorerEvent::WindowMenu(e.position));
                    cx.stop_propagation();
                }),
            )
    }

    /// Empty title bar above and below the controls (they're shorter than the row), as drag
    /// areas. They stop `right` short of the row's end, where the window buttons sit.
    #[cfg(test)]
    fn title_drag_bands(right: Pixels, cx: &mut Context<Self>) -> [AnyElement; 2] {
        let band = (theme::h_bar() - theme::h_ctl()) / 2.;
        [
            Self::title_drag("title-band-top", cx)
                .absolute()
                .top_0()
                .left_0()
                .right(right)
                .h(band)
                .into_any_element(),
            Self::title_drag("title-band-bottom", cx)
                .absolute()
                .bottom_0()
                .left_0()
                .right(right)
                .h(band)
                .into_any_element(),
        ]
    }

    // ───────────────────────── Pane row ─────────────────────────

    /// The pane's first row: Up, the path bar, the folder's or the selection's buttons, and the
    /// view buttons.
    pub(super) fn render_pane_row(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selector = match (self.pane.split, self.pane.pair_toggles) {
            (true, true) => "right-pane-toolbar",
            (true, false) => "left-pane-toolbar",
            _ => "file-toolbar",
        };
        div()
            .debug_selector(move || selector.to_owned())
            .child(self.render_file_toolbar(self.measured.bar_width, window, cx))
            .into_any_element()
    }

    pub(crate) fn render_caption_toolbar(
        &mut self,
        width: Pixels,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selector = match (self.pane.split, self.pane.pair_toggles) {
            (true, true) => "right-pane-toolbar",
            (true, false) => "left-pane-toolbar",
            _ => "caption-toolbar",
        };
        div()
            .id(selector)
            // The address field lives outside the pane but uses the same navigation shortcuts.
            .key_context("Explorer")
            .when(self.pane.split, |d| {
                d.debug_selector(move || selector.to_owned())
            })
            .flex_1()
            .min_w_0()
            .on_any_mouse_down(cx.listener(|this, _: &MouseDownEvent, _, cx| {
                this.activate_on_press(cx);
            }))
            .map(|d| Self::root_actions(d, cx))
            .child(self.render_file_toolbar(width, window, cx))
            .into_any_element()
    }

    fn render_file_toolbar(
        &mut self,
        width: Pixels,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.path_bar.home = None;
        self.path_bar.virtual_label = "home.title";
        self.render_toolbar(width, None, None, window, cx)
    }

    pub(crate) fn render_page_toolbar(
        &mut self,
        width: Pixels,
        focus: FocusHandle,
        input: Option<AnyElement>,
        refresh: Option<AnyElement>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.path_bar.home = Some(focus);
        let settings = input.is_some();
        self.path_bar.virtual_label = if settings {
            "settings.title"
        } else {
            "home.title"
        };
        let toolbar = self.render_toolbar(width, input, refresh, window, cx);
        let overlays = (!settings)
            .then(|| self.render_path_overlays(window, cx))
            .flatten();
        div()
            .w_full()
            .child(toolbar)
            .children(overlays)
            .into_any_element()
    }

    #[expect(
        clippy::too_many_lines,
        reason = "keeps the layout and its interaction handlers together"
    )]
    fn render_toolbar(
        &mut self,
        width: Pixels,
        settings_search: Option<AnyElement>,
        refresh: Option<AnyElement>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let virtual_page = self.path_bar.on_home();
        // How the row fits (#388, #474, #528), from the pane's width alone: the path bar keeps
        // its share whatever folder it shows, and collapses levels to fit its box.
        let fold = self.row_layout(false, window);
        // A path bar squeezed narrow (as laid out on the last frame) keeps only the current
        // folder.
        let slot = self.path_bar.slot.get();
        let compact = fold.squeezed && slot > px(0.) && slot < path_compact_below();
        // The path bar is a stop of its own: built before the row's buttons are recorded.
        let path = settings_search.unwrap_or_else(|| self.render_path_slot(compact, window, cx));
        // The row's buttons are recorded as they are built (see `explorer/toolbar.rs`).
        let held = self.toolbar.focus.is_focused(window);
        self.toolbar
            .begin(held, held && window.last_input_was_keyboard());
        // Up, the folder's or the selection's actions, the view buttons.
        let edit = self.pane.layout_edit.clone();
        let navigation = if virtual_page && edit.is_none() {
            ToolbarItem::NAVIGATION.to_vec()
        } else {
            ToolbarItem::visible(
                &crate::settings::SettingsStore::global(cx).read(cx).settings,
                edit.as_ref(),
                &ToolbarItem::NAVIGATION,
            )
        };
        let path = if let Some(edit) = &edit {
            edit.path_slot(path)
        } else {
            path
        };
        let mut refresh = refresh;
        let navigation: Vec<_> = navigation
            .into_iter()
            .filter_map(|item| {
                let button = match item {
                    ToolbarItem::Back => Some(self.render_back_button(cx)),
                    ToolbarItem::Up => Some(self.render_up_button(!virtual_page, cx)),
                    ToolbarItem::Refresh => Some(
                        refresh
                            .take()
                            .unwrap_or_else(|| self.render_refresh_button(!virtual_page, cx)),
                    ),
                    _ => None,
                }?;
                Some(ToolbarEdit::wrap(edit.as_ref(), item, button))
            })
            .collect();
        let controls = ToolbarItem::visible(
            &crate::settings::SettingsStore::global(cx).read(cx).settings,
            edit.as_ref(),
            &ToolbarItem::CONTROLS,
        );
        let sort_fits = width >= theme::scaled_px(460.);
        let sort_folds = !sort_fits
            && !virtual_page
            && !self.search.mode
            && controls.contains(&ToolbarItem::Sort);
        let sync_folds = self.pane.pair_toggles && !self.locked && width < theme::scaled_px(600.);
        // In the trailing pane show a lone Sort or Sync control directly.
        let fold_controls = !self.pane.pair_toggles || (sort_folds && sync_folds);
        self.row_fold = super::RowFold {
            sort: sort_folds && fold_controls,
            sync: sync_folds && fold_controls,
        };
        let info = self.render_file_actions(ActionZone::Address, width, window, cx);
        #[cfg(feature = "plugins")]
        let plugins = crate::plugins::context_menu::has_toolbar_commands(cx).then(|| {
            super::ghost_button(
                "plugin-toolbar",
                Icon::Settings,
                !virtual_page,
                t!("plugins.title"),
                cx.listener(Self::open_plugin_toolbar),
            )
            .into_any_element()
        });
        #[cfg(not(feature = "plugins"))]
        let plugins: Option<AnyElement> = None;
        let view = self
            .render_view_controls(
                controls,
                sort_fits || (sort_folds && !fold_controls),
                window,
                cx,
            )
            .into_any_element();
        if self.toolbar.end() {
            window.request_animation_frame();
        }
        let this = cx.entity().downgrade();
        let min_path =
            if self.pane.split || (self.pane.toolbar_at_top && width < theme::scaled_px(500.)) {
                path_min_split()
            } else {
                path_min()
            };
        let address = div()
            .flex()
            .flex_1()
            .min_w(min_path)
            .h_full()
            .items_center()
            .relative()
            .child(path)
            .when(edit.is_some(), |d| {
                d.child(
                    div()
                        .id("editing-path-cover")
                        .absolute()
                        .inset_0()
                        .occlude(),
                )
            })
            .children(
                edit.as_ref()
                    .and_then(|edit| edit.action_target(ActionZone::Address)),
            );
        let address_and_actions = div()
            .relative()
            .flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .items_center()
            .gap(theme::s_4())
            .child(self.shared_slot_probe())
            .child(address)
            .child(info);
        let row_id = if edit.is_some() {
            "editing-pane-row"
        } else if virtual_page {
            "home-path-row"
        } else {
            "pane-row"
        };
        Self::toolbar_frame(row_id)
            // Only while F6 put the keyboard here, so a click leaves it where it was.
            .when(held && edit.is_none(), |d| {
                d.key_context("Toolbar")
                    .track_focus(&self.toolbar.focus)
                    .on_key_down(cx.listener(Self::toolbar_key))
                    .on_click(move |event, window, cx| {
                        Self::toolbar_press(&this, event, window, cx);
                    })
            })
            .children(navigation)
            .child(address_and_actions)
            .children(plugins)
            .when(!self.pane.split || self.pane.pair_toggles || sort_fits, |d| {
                d.child(super::view::buttons::vertical_divider())
            })
            .child(if virtual_page && edit.is_none() { crate::motion::inert(view) } else { view })
            .into_any_element()
    }

    pub(crate) fn render_virtual_path_row(
        &mut self,
        home: FocusHandle,
        label: &'static str,
        refresh: Option<AnyElement>,
        path_override: Option<AnyElement>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.path_bar.home = Some(home);
        self.path_bar.virtual_label = label;
        let path = path_override.unwrap_or_else(|| self.render_path_slot(false, window, cx));
        let overlays = self.render_path_overlays(window, cx);
        let back = self.render_back_button(cx);
        Self::toolbar_frame("home-path-row")
            .child(back)
            .children(refresh)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w(path_min_split())
                    .h_full()
                    .child(path),
            )
            .children(overlays)
            .into_any_element()
    }

    pub(crate) fn archive_toolbar(
        &mut self,
        focus: FocusHandle,
        navigation: AnyElement,
        path: AnyElement,
        extract: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.path_bar.home = Some(focus);
        self.path_bar.virtual_label = "extensions.archive_title";
        Self::toolbar_frame("archive-path-row")
            .child(self.render_back_button(cx))
            .child(navigation)
            .child(path)
            .child(extract)
            .into_any_element()
    }

    fn toolbar_frame(id: &'static str) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .debug_selector(move || id.to_owned())
            .a11y(gpui::Role::Toolbar, t!("a11y.toolbar"))
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::s_4())
            .h(theme::h_ctx())
            .pl(theme::s_8())
            .pr(theme::s_12())
    }

    fn render_refresh_button(&self, interactive: bool, cx: &mut Context<Self>) -> AnyElement {
        super::ghost_button(
            "refresh",
            Icon::Refresh,
            interactive && (self.current_path().is_some() || self.search.mode),
            t!("nav.refresh"),
            cx.listener(|this, _: &ClickEvent, window, cx| {
                this.refresh(&super::Refresh, window, cx);
            }),
        )
        .into_any_element()
    }

    fn render_up_button(&self, interactive: bool, cx: &mut Context<Self>) -> AnyElement {
        super::ghost_button(
            "go-up",
            Icon::ArrowUp,
            interactive
                && self
                    .display_path()
                    .and_then(iris_core::path::parent)
                    .is_some(),
            t!("nav.up"),
            cx.listener(|this, _: &ClickEvent, window, cx| this.go_up(&super::GoUp, window, cx)),
        )
        .into_any_element()
    }

    fn render_back_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let virtual_back = self.path_bar.on_home()
            && matches!(
                self.path_bar.virtual_label,
                "settings.title" | "extensions.archive_title"
            );
        let enabled = virtual_back
            || self
                .global_nav
                .map_or_else(|| self.can_go(true), |(back, _)| back);
        let name = self.back_target_name.clone().or_else(|| {
            self.history_next(true)
                .as_ref()
                .map(crate::workspace::history_location_name)
        });
        let label = name.map_or_else(
            || t!("nav.back"),
            |folder| t!("nav.back_to", folder = folder),
        );
        let button = super::ghost_button(
            "back",
            Icon::ArrowLeft,
            enabled,
            label,
            cx.listener(move |this, _: &ClickEvent, window, cx| {
                if !std::mem::take(&mut this.top_row.history_opened_by_hold) {
                    if this.global_nav.is_some() || virtual_back {
                        cx.emit(ExplorerEvent::ToolbarBack);
                    } else {
                        this.go_back(&GoBack, window, cx);
                    }
                }
            }),
        );
        let button = crate::spring::back_target(
            "toolbar",
            crate::spring::Target::Explorer(cx.entity().downgrade()),
            enabled,
            button,
            cx,
        );
        div()
            .id("back-history-control")
            .flex_none()
            .child(button)
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|_, e: &MouseDownEvent, _, cx| {
                    cx.emit(ExplorerEvent::NavigationHistory(e.position));
                    cx.stop_propagation();
                }),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, window, cx| {
                    this.top_row.history_opened_by_hold = false;
                    let position = e.position;
                    let timer = cx.spawn_in(window, async move |this, cx| {
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(450))
                            .await;
                        let _ = this.update_in(cx, |this, window, cx| {
                            let moved = window.mouse_position() - position;
                            let limit = cx.drag_threshold();
                            if moved.x.abs() <= limit.width && moved.y.abs() <= limit.height {
                                this.top_row.history_opened_by_hold = true;
                                cx.emit(ExplorerEvent::NavigationHistory(position));
                            }
                        });
                    });
                    this.top_row.back_hold = Some((position, timer));
                }),
            )
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                if let Some((at, _)) = &this.top_row.back_hold {
                    let moved = e.position - *at;
                    let limit = cx.drag_threshold();
                    if e.pressed_button != Some(MouseButton::Left)
                        || moved.x.abs() > limit.width
                        || moved.y.abs() > limit.height
                    {
                        this.top_row.back_hold = None;
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, _| this.top_row.back_hold = None),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, _| this.top_row.back_hold = None),
            )
            .into_any_element()
    }
}

/// Width of `text` in the UI font.
pub(super) fn text_width(
    text: &str,
    size: Pixels,
    weight: gpui::FontWeight,
    window: &Window,
) -> Pixels {
    let run = gpui::TextRun {
        len: text.len(),
        font: theme::ui_font_at(weight),
        color: gpui::Hsla::default(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(
            gpui::SharedString::from(text.to_owned()),
            size,
            &[run],
            None,
        )
        .width
}
