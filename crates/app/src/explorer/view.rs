//! Rendering for `Explorer`.
//!
//! - **Top bar** is drawn on the frame (transparent): back/forward/up, path, filter box, drag area,
//!   window buttons.
//! - **Paper** (`surface` + `elev_2`): context bar, column headers, list; toasts sit in the paper's
//!   bottom-right.
//!
//! Only `theme` tokens are allowed (enforced by `tests::ui_code_uses_theme_tokens`).

use rust_i18n::t;
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{
    AnyElement, Context, MouseButton, MouseDownEvent, MouseUpEvent, NavigationDirection, Pixels,
    Window, div, prelude::*, px,
};
use iris_core::SortColumn;

use super::drop_policy::Role;
use super::fold::RowLayout;
use super::layout;
use super::{DropPlace, TakesDrops as _};
use super::{Explorer, ExplorerEvent, FocusOtherPane, GoBack, GoForward, ViewMode};
use crate::a11y::A11yExt as _;
use crate::theme::{self, UiFont as _};

pub(super) mod buttons;
pub(super) mod cells;
mod context_bar;
pub(super) use context_bar::file_action_label as toolbar_action_label;
pub(super) mod list;
pub(super) mod toasts;

/// Above this many selected items their totals aren't computed (total size, the preview's
/// summary): only the count is shown
pub(super) const SIZE_SUM_MAX: usize = 5_000;

// ───────────────────────── Shared components ─────────────────────────

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tone {
    Normal,
    Danger,
}

/// Accent the active pane without intercepting the file list.
fn active_outline() -> impl IntoElement {
    div()
        .debug_selector(|| "active-pane-outline".to_owned())
        .absolute()
        .inset_0()
        .rounded(theme::r_paper())
        .border_1()
        .border_color(theme::signal_line())
        .child(theme::inner_glow(
            theme::signal(),
            theme::r_paper(),
            theme::scaled_px(18.),
            0.14,
        ))
}

fn search_outline() -> impl IntoElement {
    div()
        .debug_selector(|| "search-target".to_owned())
        .absolute()
        .inset_0()
        .rounded(theme::r_paper())
        .border_2()
        .border_color(theme::signal_line())
}

/// What the last render worked out about the pane's size: the window, the paper, the pane row
/// and the list, whether the preview pane fits, and the Details columns. Set before each render
/// (`before_render`, the list and the grid as they are drawn); read by layout, drawing and
/// hit testing until the next.
pub(crate) struct Measured {
    /// Window size and scale factor (PDF pages render in device pixels).
    pub(super) screen: (gpui::Size<Pixels>, f32),
    /// The paper's box: [`Self::bar_width`] without a split tab's shared preview, which the
    /// rightmost pane's top bar spans but its paper doesn't.
    pub(super) paper_width: Pixels,
    /// Full pane width including the preview pane. The top bar and context bar span it, so it
    /// decides which buttons collapse.
    pub(super) bar_width: Pixels,
    /// Whether and how wide the preview pane fits at this width.
    pub(super) fit: layout::Fit,
    /// The list's width; decides whether columns and the filter box collapse.
    pub(super) pane_width: Pixels,
    /// Details (or search results) column geometry; `None` in the grid and the column view.
    pub(super) cols: Option<layout::Columns>,
    /// Sideways scroll the header was drawn at in this render (`None`: no header), to redraw it
    /// if the list clamps its own.
    pub(super) header_x: Rc<Cell<Option<Pixels>>>,
    /// Display scale, for thumbnail decode sizes.
    pub(super) ui_scale: f32,
    /// The grid's column count, from its width.
    pub(crate) grid_cols: usize,
    /// Left edge of the grid in list coordinates.
    pub(super) grid_left: Pixels,
    /// Empty space between adjacent tiles, excluded from marquee selection.
    pub(super) grid_gap: Pixels,
}

impl Measured {
    pub(super) fn new() -> Self {
        Self {
            screen: (
                gpui::size(theme::scaled_px(1280.), theme::scaled_px(800.)),
                1.,
            ),
            paper_width: theme::scaled_px(1000.),
            bar_width: theme::scaled_px(1000.),
            fit: layout::Fit::default(),
            pane_width: theme::scaled_px(1000.),
            cols: None,
            header_x: Rc::default(),
            ui_scale: 1.,
            grid_cols: 1,
            grid_left: theme::s_16(),
            grid_gap: px(0.),
        }
    }
}

/// Path slot, info and tools widths, the path bar's share, and the layout last logged for the
/// pane row.
type FoldLogged = (f32, f32, f32, f32, RowLayout);

/// What the pane row measured of itself on the last frame, for [`Explorer::row_layout`]: the
/// widths of its info, of its view tools and of what never folds, and the layout last logged.
/// Only this module reads or changes it.
pub(super) struct RowSlots {
    /// Actual space shared by the address bar and the fixed file actions.
    shared: super::path_bar::SlotWidth,
    /// Width of the folder's or the selection's buttons. With the path bar's slot it is the room
    /// the path bar and the selection share (#388).
    info: super::path_bar::SlotWidth,
    /// Width of the view tools that fold ("⋯", Sort, the view switcher or button): part of the
    /// room the row shares out (#474).
    tools: super::path_bar::SlotWidth,
    /// Width of the folder's buttons, which never fold (paste, new folder, the comparison's
    /// chip, #474).
    rest: super::path_bar::SlotWidth,
    /// What the row's layout was last logged with (`iris::fold` at debug level, #528).
    logged: Cell<Option<FoldLogged>>,
    /// The measured row width is usable after a frame without squeezing.
    measured_row: Cell<bool>,
}

impl RowSlots {
    pub(super) fn new() -> Self {
        Self {
            shared: super::path_bar::SlotWidth::default(),
            info: super::path_bar::SlotWidth::default(),
            tools: super::path_bar::SlotWidth::default(),
            rest: super::path_bar::SlotWidth::default(),
            logged: Cell::new(None),
            measured_row: Cell::new(false),
        }
    }
}

/// List background and the preview pane: drops into the current folder (from the other pane or
/// from Explorer), as the drop policy says; not highlighted, the drag card names the folder.
fn accept_drops_into(
    d: gpui::Stateful<gpui::Div>,
    here: PathBuf,
    cx: &mut Context<Explorer>,
) -> gpui::Stateful<gpui::Div> {
    d.drop_target(
        DropPlace::folder(here, Role::ListBackground, Explorer::drop_tab(cx)).not_for_favorites(),
    )
}

impl Explorer {
    /// The bin replaces the file pane, but drops still run through this tab's file operations.
    pub(crate) fn render_recycle_overlays(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if self.quick_look.target.is_some() {
            // Quick Look already draws the confirmation and toasts.
            return Vec::new();
        }
        self.poll_too_big_ask(window, cx);
        self.poll_admin_ask(window, cx);
        self.track_progress_toasts(cx);
        self.schedule_notice_dismiss(cx);
        [
            self.render_context_menu(cx),
            self.render_toast_stack(cx),
            self.render_confirm(window, cx),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    /// Floating menus and dialogs over the file view.
    fn render_floating(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        [
            self.render_path_overlays(window, cx),
            self.render_context_menu(cx),
            self.render_confirm(window, cx),
            self.render_conflicts(window, cx),
            self.render_batch_rename(window, cx),
            self.render_bitlocker(window, cx),
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}

impl Explorer {
    /// Split view: a press in this side makes it the active one. Dividers stop their presses,
    /// so they call this themselves.
    pub(super) fn activate_on_press(&self, cx: &mut Context<Self>) {
        if self.pane.split && !self.pane.active {
            cx.emit(ExplorerEvent::Activated);
        }
    }

    /// Before each render: measure widths, collect background results, start background work as
    /// needed (preview, parent, folder sizes).
    fn before_render(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.pane.exiting_split {
            self.on_frame(window, cx);
            self.prepare_bitlocker(window, cx);
            self.follow_localized(cx);
            // Windows' type names arrive after the first sort: order by what the column shows.
            if self.sort.uses(SortColumn::Type)
                && self.resort.type_names != Some(iris_core::format::type_names_version())
            {
                self.ensure_sorted(cx);
            }
            self.track_progress_toasts(cx);
            self.sync_error_keys(window, cx);
            self.sync_failed_keys(window, cx);
        }
        self.measured.screen = (window.viewport_size(), window.scale_factor());
        let window_w = window.viewport_size().width;
        // A split tab's shared preview takes its room first; the panes share the rest.
        self.measured.paper_width =
            (window_w - theme::sidebar_width() - self.pane.reserve) * self.pane.share;
        self.measured.bar_width = self.measured.paper_width
            + if self.pane.trailing {
                self.pane.reserve
            } else {
                px(0.)
            };
        self.measured.fit = self.compute_fit(self.measured.paper_width, window_w);
        let want_preview =
            self.display.preview_pane && self.measured.fit.preview && !self.quick_look.open;
        if self.measured.fit.preview_w > px(0.) {
            self.preview_motion
                .remember_width(self.measured.fit.preview_w);
        }
        let preview_factor = self
            .preview_motion
            .factor_at(cx.background_executor().now(), want_preview);
        let preview_occupied = if self.pane.split {
            px(0.)
        } else if want_preview {
            self.measured.fit.preview_w * preview_factor
        } else if preview_factor > 0. {
            self.preview_motion.last_width() * preview_factor
        } else {
            px(0.)
        };
        self.measured.pane_width = (self.measured.paper_width - preview_occupied).max(px(0.));
        // While a column divider is dragged, Name keeps its width: fitting it to the other
        // columns live would move the dragged column's left edge, which the drag measures from.
        // It fits again on release.
        let held_name = self
            .details
            .holds_name()
            .then(|| self.measured.cols.map(|c| c.name))
            .flatten();
        self.measured.cols = self.compute_columns(held_name);
        self.measured.header_x.set(None);
        if self.pane.exiting_split {
            return;
        }
        self.poll_pending_create(cx);
        self.poll_pending_rename(window, cx);
        self.poll_bin_ask(window, cx);
        self.poll_too_big_ask(window, cx);
        self.poll_admin_ask(window, cx);
        self.poll_properties_ask(window, cx);
        self.poll_conflict_ask(window, cx);
        self.schedule_notice_dismiss(cx);
        self.sync_preview(cx);
        self.sync_video(window, cx);
        self.sync_parent_column();
        self.sync_link_targets();
        self.sync_folder_sizes(cx);
        self.sync_cloud_states(window, cx);
        self.sync_version_marks(cx);
        if cx
            .try_global::<crate::tags::Tags>()
            .is_some_and(|s| s.warning.replace(false))
        {
            self.notice.text = Some(rust_i18n::t!("tag.save_failed").into_owned());
            self.schedule_notice_dismiss(cx);
        }
    }
}

impl Explorer {
    fn resume_search(&mut self, cx: &mut Context<Self>) {
        // Only the first paint after a successful listing starts a restored query.
        if self.restored_search.is_some()
            && self.model.is_some()
            && let Some((folder, search)) = self.restored_search.take()
            && self.current_path() == Some(folder.as_path())
            && self.query.is_empty()
            && self.page().is_none()
            && !self.path_bar.editing
            && crate::settings::SettingsStore::global(cx)
                .read(cx)
                .settings
                .restore_searches
        {
            self.query = search.query;
            self.search.sort = search.sort;
            if search.scope == super::scope::Scope::Here {
                self.on_query_changed(cx);
            } else {
                self.set_scope(search.scope, cx);
            }
        }
    }
}
impl Render for Explorer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::redraw::drawing(cx.entity_id());
        self.resume_search(cx);
        crate::a11y::sync(window);
        #[cfg(test)]
        {
            self.renders += 1;
        }
        // What the lists below ask of the media cache this frame replaces what they asked before.
        if !self.pane.exiting_split {
            let (window_id, view) = (window.window_handle().window_id(), cx.entity_id());
            self.media
                .update(cx, |m, cx| m.drawing(window_id, view, cx));
        }
        if self.archive_location.is_some() {
            self.sync_parent_column();
            self.measured.ui_scale = window.scale_factor();
            self.measured.screen = (window.viewport_size(), window.scale_factor());
            self.measured.paper_width = self.measured.pane_width - layout::paper_margin();
            self.measured.cols = self.compute_columns(None);
            return div()
                .id("archive-explorer")
                .map(|d| Self::view_actions(d, cx))
                .key_context("Explorer")
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .text_color(theme::text())
                .ui_font()
                .text_size(theme::fs_14())
                .child(self.folder_list_surface(
                    div().flex().flex_col().flex_1().min_h_0().min_w_0(),
                    window,
                    cx,
                ))
                .children(self.render_context_menu(cx))
                .into_any_element();
        }
        self.before_render(window, cx);
        let searching = self.address_search_focused(cx);
        div()
            .id("explorer")
            .key_context("Explorer")
            .size_full()
            .flex()
            .flex_col()
            .text_color(theme::text())
            .ui_font()
            .text_size(theme::fs_14())
            .map(|d| Self::root_actions(d, cx))
            // Split view: clicking a side makes it active.
            .on_any_mouse_down(cx.listener(|this, _: &MouseDownEvent, _, cx| {
                this.activate_on_press(cx);
            }))
            .map(|d| Self::mouse_navigation(d, cx))
            .when(!self.pane.toolbar_at_top, |d| {
                d.child(
                    div().mr(layout::paper_margin()).child(self.render_pane_row(window, cx)),
                )
            })
            // Corner notifications queued by the paper draw above Quick Look on the same layer.
            .children(self.preview.update(cx, |p, cx| p.render_quick_look(window, cx)))
            .child(
                // The paper: the single sheet holding the list
                div()
                    .debug_selector(|| "paper".to_owned())
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .mr(self.paper_margin_right())
                    .mb(theme::paper_gap())
                    .rounded(theme::r_paper())
                    .bg(theme::paper())
                    .shadow(theme::elev_2())
                    .children(backdrop_layer())

                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_h_0()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .children(self.batch_rules_link(cx))
                                    .map(|d| self.folder_list_surface(d, window, cx))
                                    // The status row under the list (`status_chip.rs`, #528):
                                    // the preview pane beside it runs to the paper's bottom,
                                    // its divider and details with it.
                                    .children(self.render_status_row(window, cx)),
                            )
                            .children(self.render_preview_appearing(window, cx)),
                    )
                    .children((self.pane.split && self.pane.active).then(active_outline))
                    .children(searching.then(search_outline))
                    .children(self.render_toast_stack(cx)),
            )
            .children(self.render_floating(window, cx))
            .children(self.render_right_drag_listener(cx))
            .into_any_element()
    }
}

impl Explorer {
    /// The pane's commands, reachable from anywhere in the pane and from its search box (which
    /// is drawn in the title row, outside the pane).
    /// `run` as a command of the pane that does nothing while a dialog of this pane is open (a
    /// confirmation, the name conflicts, what to do with items the Recycle Bin can't hold): the
    /// dialog owns the keyboard, and its veil must not let Ctrl+L, F5, Ctrl+V and the rest reach
    /// the pane behind it. What belongs to the window (tabs, new window) isn't a command of the
    /// pane and goes on working.
    pub(super) fn unless_asking<A: gpui::Action>(
        run: fn(&mut Self, &A, &mut Window, &mut Context<Self>),
    ) -> impl Fn(&mut Self, &A, &mut Window, &mut Context<Self>) + 'static {
        move |this, action, window, cx| {
            if !this.confirm_dialog.is_open() {
                run(this, action, window, cx);
            }
        }
    }

    pub(super) fn root_actions(
        el: gpui::Stateful<gpui::Div>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        el.on_action(cx.listener(Self::unless_asking(Self::go_back)))
            .on_action(cx.listener(Self::unless_asking(Self::go_forward)))
            .on_action(cx.listener(Self::unless_asking(Self::go_up)))
            .on_action(cx.listener(Self::unless_asking(Self::refresh)))
            .on_action(cx.listener(Self::unless_asking(Self::focus_path_bar)))
            .on_action(cx.listener(Self::unless_asking(Self::focus_filter)))
            .on_action(cx.listener(Self::unless_asking(Self::focus_search)))
            .on_action(cx.listener(Self::unless_asking(Self::focus_computer_search)))
            .on_action(cx.listener(Self::unless_asking(Self::toggle_search_mode)))
            .on_action(cx.listener(Self::unless_asking(Self::copy_as_path)))
            .on_action(cx.listener(Self::unless_asking(Self::copy_path_plain_action)))
            .on_action(cx.listener(Self::unless_asking(Self::copy_path_slash_action)))
            .on_action(cx.listener(Self::unless_asking(Self::expand_all_groups_action)))
            .on_action(cx.listener(Self::unless_asking(Self::collapse_all_groups_action)))
            .on_action(cx.listener(Self::unless_asking(Self::add_to_shelf)))
            .on_action(cx.listener(Self::unless_asking(Self::toggle_hidden)))
            .on_action(cx.listener(Self::unless_asking(Self::copy_files)))
            .on_action(cx.listener(Self::unless_asking(Self::cut_files)))
            .on_action(cx.listener(Self::unless_asking(Self::paste_files)))
            .on_action(cx.listener(Self::unless_asking(Self::delete_files)))
            .on_action(cx.listener(Self::unless_asking(Self::delete_permanently)))
            .on_action(cx.listener(Self::unless_asking(Self::undo_file_op)))
            .on_action(cx.listener(Self::unless_asking(Self::redo_file_op)))
            .on_action(cx.listener(Self::unless_asking(Self::rename_file)))
            .on_action(cx.listener(Self::unless_asking(Self::rename_next)))
            .on_action(cx.listener(Self::unless_asking(Self::rename_prev)))
            .on_action(cx.listener(Self::unless_asking(Self::new_folder)))
            .map(|d| Self::view_actions(d, cx))
            .on_action(cx.listener(Self::unless_asking(Self::copy_to_peer)))
            .on_action(cx.listener(Self::unless_asking(Self::move_to_peer)))
            .on_action(cx.listener(|this, _: &FocusOtherPane, _, cx| {
                if this.pane.split {
                    cx.emit(ExplorerEvent::FocusOtherPane);
                } else {
                    cx.propagate();
                }
            }))
    }

    /// Tests: whether the preview pane fit at the last render, and its width.
    #[cfg(test)]
    pub(crate) fn fit_for_test(&self) -> (bool, f32) {
        (
            self.measured.fit.preview,
            f32::from(self.measured.fit.preview_w),
        )
    }

    /// Space right of the paper: the window margin, and in a split tab's rightmost pane the
    /// shared preview too (the pane's box runs on under it).
    fn paper_margin_right(&self) -> Pixels {
        if self.pane.trailing {
            layout::paper_margin() + self.pane.reserve
        } else {
            layout::paper_margin()
        }
    }

    /// Tests: the paper's box and the top bar's width at the last render.
    #[cfg(test)]
    pub(crate) const fn widths_for_test(&self) -> (Pixels, Pixels) {
        (self.measured.paper_width, self.measured.bar_width)
    }

    /// Tests: how wide the preview pane may be dragged at the last render.
    #[cfg(test)]
    pub(crate) fn preview_room_for_test(&self) -> f32 {
        f32::from(layout::preview_room(&self.fit_input(
            self.measured.paper_width,
            self.measured.screen.0.width,
        )))
    }

    /// Decides whether the preview pane fits in `bar` (the pane's full width) in a window `window`
    /// wide. See [`layout::fit`].
    fn compute_fit(&self, bar: Pixels, window: Pixels) -> layout::Fit {
        layout::fit(&self.fit_input(bar, window))
    }

    /// This pane's narrowest list: a split tab's shared preview narrows before a side gets
    /// narrower than this.
    pub(crate) fn bare_list_width(&self) -> Pixels {
        layout::bare_list(&self.fit_input(self.measured.paper_width, self.measured.screen.0.width))
    }

    /// What [`layout::fit`] needs to know about this pane.
    pub(super) fn fit_input(&self, bar: Pixels, window: Pixels) -> layout::FitInput {
        let mut input = layout::FitInput {
            bar,
            window,
            details: self.view_mode == ViewMode::Details && !self.search.mode,
            checkboxes: self.display.show_checkboxes,
            columns_view: self.columns_active(),
            search: self.search.mode,
            // A split tab's preview pane is drawn once for the tab, not by each side.
            wants_preview: self.display.preview_pane && !self.pane.split,
            preview_user: crate::prefs::preview_width(),
            parent_w: Self::parent_column_width(),
            current_w: crate::prefs::view_column_width(crate::prefs::ViewColumn::Current),
            location_w: crate::prefs::width(crate::prefs::Col::Location),
            col_w: crate::prefs::Col::ALL.map(|col| {
                // Search results always show modified and size.
                let on = match col {
                    crate::prefs::Col::Modified | crate::prefs::Col::Size => {
                        col.shown() || self.search.mode
                    }
                    crate::prefs::Col::Created => col.shown() && !self.search.mode,
                    _ => col.shown(),
                };
                on.then(|| crate::prefs::width(col))
            }),
        };
        // The parent column's width is shared by all panes: never more than this one leaves it.
        input.parent_w = input.parent_w.min(layout::parent_room(&input));
        input
    }

    /// Preview pane slides/expands in from the right when turned on, and smoothly collapses and
    /// fades out when turned off (keeping the inner preview fixed-width so content doesn't reflow).
    fn render_preview_appearing(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.pane.split {
            return None;
        }
        let want_open = self.preview_shown() && !self.quick_look.open;
        if self.measured.fit.preview_w > px(0.) {
            self.preview_motion
                .remember_width(self.measured.fit.preview_w);
        }
        let (factor, animating) = self
            .preview_motion
            .sample(want_open, cx.background_executor().now());
        if animating {
            window.request_animation_frame();
        }
        if factor <= 0. {
            return None;
        }
        let target_w = if want_open {
            self.measured.fit.preview_w
        } else {
            self.preview_motion.last_width()
        };
        if target_w <= px(0.) {
            return None;
        }
        let pane = if want_open {
            self.render_preview_pane()?
        } else {
            self.side_preview(|| {
                super::preview::preview_frame(target_w)
                    .border_l_1()
                    .border_color(theme::line())
            })
        };
        let description = crate::a11y::active()
            .then(|| self.preview_a11y_description(cx))
            .flatten();
        let inner = div()
            .id("preview-pane")
            .debug_selector(|| "preview-pane".to_owned())
            // A click here leaves the search box (and the path being edited), as one on the
            // list does; the preview itself takes no focus.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    this.cancel_path_edit(window, cx);
                }),
            )
            .a11y(gpui::Role::Region, t!("settings.preview"))
            .when_some(
                description,
                gpui::StatefulInteractiveElement::aria_description,
            )
            .relative()
            .flex()
            .flex_none()
            .w(target_w)
            .h_full()
            .flex_col()
            .child(div().flex_1().min_h_0().w_full().child(pane))
            .children(self.preview_size_footer(cx))
            .child(self.preview_resize_handle(false, cx))
            // Drops land in this pane's folder here too, not only over the list: dragging
            // to the other side of a split shouldn't depend on missing its preview pane.
            .when_some(self.current_path().map(Path::to_path_buf), |d, here| {
                accept_drops_into(d, here, cx)
            });
        if !animating && factor >= 1. {
            return Some(inner.into_any_element());
        }
        let wrapped = div()
            .w(target_w * factor)
            .h_full()
            .flex_none()
            .overflow_hidden()
            .opacity(factor)
            .child(inner);
        Some(if want_open {
            wrapped.into_any_element()
        } else {
            crate::motion::inert(wrapped).into_any_element()
        })
    }

    /// Split tab: the tab's one preview, drawn by the workspace at the tab's right end, showing
    /// this pane's item (the active side). `None` when this pane isn't the one it follows.
    pub(crate) fn render_shared_preview(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let shared = self.pane.preview_host?;
        let want_open = self.display.preview_pane;
        self.preview_motion.remember_width(shared.width);
        let (factor, animating) = self
            .preview_motion
            .sample(want_open, cx.background_executor().now());
        if animating {
            window.request_animation_frame();
        }
        if factor <= 0. {
            return None;
        }
        // The workspace draws this before the pane renders: catch up with the cursor now, so
        // switching sides never shows the other side's item for a frame.
        if want_open {
            self.sync_preview(cx);
        }
        // This pane's preview draws itself here (`PreviewProps::width` is the shared one's then):
        // one preview per pane, so switching sides shows the other side's own.
        let frame = || super::preview::preview_frame(shared.width);
        let contents = if self.quick_look.open {
            // Quick Look shows the item; the paper stays so neither side moves meanwhile.
            None
        } else {
            Some(self.side_preview(frame))
        };
        let description = crate::a11y::active()
            .then(|| self.preview_a11y_description(cx))
            .flatten();
        let inner = div()
            .id("shared-preview")
            .debug_selector(|| "shared-preview".to_owned())
            // A click here leaves the search box, as one in the single-pane preview does.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    this.cancel_path_edit(window, cx);
                }),
            )
            .a11y(gpui::Role::Region, t!("settings.preview"))
            .when_some(
                description,
                gpui::StatefulInteractiveElement::aria_description,
            )
            // It covers the end of the right pane's box: no hover or clicks reach the pane.
            .occlude()
            .relative()
            .w(shared.width)
            .h_full()
            .flex_none()
            .flex()
            .rounded(theme::r_paper())
            .bg(theme::paper())
            .shadow(theme::elev_2())
            .flex_col()
            .child(div().flex_1().min_h_0().w_full().children(contents))
            .children(self.preview_size_footer(cx))
            .child(self.preview_resize_handle(true, cx))
            // Drops land in the folder of the side it shows.
            .when_some(self.current_path().map(Path::to_path_buf), |d, here| {
                accept_drops_into(d, here, cx)
            });
        if !animating && factor >= 1. {
            return Some(inner.into_any_element());
        }
        let wrapped = div()
            .size_full()
            .overflow_hidden()
            .opacity(factor)
            .child(inner);
        Some(if want_open {
            wrapped.into_any_element()
        } else {
            crate::motion::inert(wrapped).into_any_element()
        })
    }

    /// Column headers and the virtualized listing shared by disk and archive folders.
    fn folder_list_surface(
        &mut self,
        container: gpui::Div,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let header = self.failed.is_none()
            && (self.search.mode || self.view_mode == ViewMode::Details)
            && !(self.search.global && self.search.results.is_none());
        let grid_checkbox = self.failed.is_none()
            && !self.search.mode
            && self.view_mode == ViewMode::Icons
            && self.display.show_checkboxes;
        container
            .when(header, |d| d.child(self.render_header(cx)))
            .when(grid_checkbox, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .h(theme::h_header())
                        .pl(theme::list_inset() + theme::s_12())
                        .text_size(theme::fs_12())
                        .text_color(theme::text_muted())
                        .child(self.header_checkbox(true, cx)),
                )
            })
            .child(self.render_list_appearing(window, cx))
    }

    /// A layout change brightens from a dim start without hiding the list or intercepting clicks.
    fn render_list_appearing(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let list = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(self.render_list(window, cx));
        // Styled in place from the cue's clock: the list is never wrapped, so a click made while
        // it brightens still lands.
        self.view_cue.brighten(list, window).into_any_element()
    }
}

/// Background image covering the list paper, drawn underneath (gpui reads and decodes it in the
/// background). None if unset.
fn backdrop_layer() -> Option<impl IntoElement> {
    let (path, opacity) = theme::backdrop()?;
    Some(
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .rounded(theme::r_paper())
            .overflow_hidden()
            .opacity(opacity)
            .child(
                gpui::img(path)
                    .size_full()
                    .object_fit(gpui::ObjectFit::Cover),
            ),
    )
}

impl Explorer {
    /// Mouse back/forward over this pane go back in this pane; the window handles them everywhere
    /// else (sidebar, tab list, pages), so they stop here to move only once (#8). They act on release, like File Explorer
    /// and browsers (#497); a release that went to another window never reaches here.
    fn mouse_navigation(
        d: gpui::Stateful<gpui::Div>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        d.on_mouse_up(
            MouseButton::Navigate(NavigationDirection::Back),
            cx.listener(|this, _: &MouseUpEvent, w, cx| {
                cx.stop_propagation();
                this.go_back(&GoBack, w, cx);
            }),
        )
        .on_mouse_up(
            MouseButton::Navigate(NavigationDirection::Forward),
            cx.listener(|this, _: &MouseUpEvent, w, cx| {
                cx.stop_propagation();
                this.go_forward(&GoForward, w, cx);
            }),
        )
    }
}
