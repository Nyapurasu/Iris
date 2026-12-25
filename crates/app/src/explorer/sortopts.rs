//! Sort flyout, opened from the Sort button beside the view switcher (#179). Like the Files app's
//! sort menu: the columns the list can be sorted by, the current one checked, then Ascending and
//! Descending. Icons and Columns have no column headers, so this is how they are sorted; in
//! Details it is the same as the headers. The background menu's "Sort by" submenu offers the same
//! choices (`explorer/menu/build.rs`).
//!
//! A choice goes through [`Explorer::set_sort`], as a header click does: the list resorts and the
//! sort is remembered for the folder. The flyout stays open, so a column and a direction can be
//! picked in a row; clicking outside or Esc closes it. It is only built while open. From the
//! keyboard it works as `explorer/toolbar.rs` says (#322).

use std::borrow::Cow;

use gpui::{
    AnyElement, ClickEvent, Context, ElementId, MouseButton, MouseDownEvent, Window, anchored,
    deferred, div, point, prelude::*, px, svg,
};
use iris_core::{SortColumn, SortSpec};
use rust_i18n::t;

use super::Explorer;
use super::toolbar::{Choice, Mark, ToolbarStop as _};
use crate::a11y::A11yExt as _;
use crate::assets::Icon;
use crate::theme;
use crate::workspace::TooltipBelowExt as _;

fn panel_w() -> gpui::Pixels {
    crate::theme::scaled_px(240.)
}

/// The columns offered, in the order of the Files app's menu and then the extra ones. Link target
/// has nothing to sort by (see `Col::sort_column`).
pub(super) const SORT_COLUMNS: [SortColumn; 7] = [
    SortColumn::Name,
    SortColumn::Modified,
    SortColumn::Type,
    SortColumn::Size,
    SortColumn::Created,
    SortColumn::Extension,
    SortColumn::Attributes,
];

/// The column's name, as its Details header shows it.
pub(super) fn column_label(column: SortColumn) -> Cow<'static, str> {
    match column {
        SortColumn::Name => t!("col.name"),
        SortColumn::Modified => t!("col.modified"),
        SortColumn::Type => t!("col.type"),
        SortColumn::Size => t!("col.size"),
        SortColumn::Created => t!("col.created"),
        SortColumn::Extension => t!("col.extension"),
        SortColumn::Attributes => t!("col.attributes"),
    }
}

/// Short stable name, for test selectors.
const fn column_key(column: SortColumn) -> &'static str {
    match column {
        SortColumn::Name => "name",
        SortColumn::Modified => "modified",
        SortColumn::Type => "type",
        SortColumn::Size => "size",
        SortColumn::Created => "created",
        SortColumn::Extension => "extension",
        SortColumn::Attributes => "attributes",
    }
}

/// The flyout's choices in order: the columns, then the directions.
pub(super) fn sort_choices(children: bool) -> Vec<Choice> {
    SORT_COLUMNS
        .into_iter()
        .map(Choice::SortBy)
        .chain([
            Choice::SortOrder(true),
            Choice::SortOrder(false),
            Choice::Switch(super::toolbar::ViewSwitch::GroupRows),
        ])
        .chain(children.then_some(Choice::Subfolders))
        .collect()
}

/// Open state shared with the toolbar and keyboard navigation.
pub(crate) struct SortOptions {
    open: bool,
    pub(super) motion: crate::motion::DropdownMotion<()>,
}

impl SortOptions {
    pub(super) fn new() -> Self {
        Self {
            open: false,
            motion: crate::motion::DropdownMotion::default(),
        }
    }

    /// The flyout is open.
    pub(crate) const fn is_open(&self) -> bool {
        self.open
    }
}

impl Explorer {
    /// Opens or closes the flyout from the keyboard or a screen reader: open, it takes the focus
    /// on the column sorted by.
    fn toggle_sort_options_by_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_sort_options(cx);
        let at = SORT_COLUMNS
            .iter()
            .position(|c| *c == self.sort.column)
            .unwrap_or(0);
        self.flyout_by_key(self.sort_options.open, at, "sort-options", window, cx);
    }

    /// Opens or closes the flyout.
    pub(super) fn toggle_sort_options(&mut self, cx: &mut Context<Self>) {
        if !self.close_sort_options(cx) {
            // One flyout at a time.
            self.close_view_options(cx);
            self.view_options.motion.clear();
            self.sort_options.open = true;
            cx.notify();
        }
    }

    /// Closes the flyout; returns whether it was open (Esc).
    pub(super) fn close_sort_options(&mut self, cx: &mut Context<Self>) -> bool {
        if !std::mem::take(&mut self.sort_options.open) {
            return false;
        }
        cx.notify();
        true
    }

    /// A column picked in the flyout or the background menu: a plain click on its header (it
    /// starts in its own direction, further keys are dropped). The column already sorted by keeps
    /// its direction, which Ascending and Descending set.
    pub(super) fn pick_sort_column(&mut self, column: SortColumn, cx: &mut Context<Self>) {
        if self.sort.column == column {
            return;
        }
        let sort = self.sort.toggled(column);
        self.set_sort(sort, cx);
    }

    /// Ascending or Descending picked: the primary key turns that way; any further keys stay, as
    /// with Shift+click on the primary header.
    pub(super) fn pick_sort_direction(&mut self, ascending: bool, cx: &mut Context<Self>) {
        if self.sort.ascending == ascending {
            return;
        }
        let sort = SortSpec {
            ascending,
            ..self.sort
        };
        self.set_sort(sort, cx);
    }

    /// The Sort button with the open flyout under it. Beside the sort icon, a small arrow shows
    /// the direction, as in the column headers.
    pub(super) fn render_sort_options(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.sort_options.open;
        // Up for ascending, as the header's arrow.
        let turn = if self.sort.ascending {
            -std::f32::consts::FRAC_PI_2
        } else {
            std::f32::consts::FRAC_PI_2
        };
        let arrow = svg()
            .path(Icon::ChevronRight.path())
            .size(theme::icon_sm())
            .flex_none()
            .text_color(if open {
                theme::text()
            } else {
                theme::text_subtle()
            })
            .with_transformation(gpui::Transformation::rotate(gpui::radians(turn)));
        let button = div()
            .id("sort-options")
            .window_control_area(gpui::WindowControlArea::Client)
            .debug_selector(|| "sort-options".to_owned())
            .a11y_button(t!("view.sort"))
            .a11y_open_close(open, cx.entity().downgrade(), |this, window, cx| {
                this.toggle_sort_options_by_key(window, cx);
            })
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(theme::s_2())
            .h(theme::h_ctl_sm())
            .px(theme::s_6())
            .rounded(theme::r_8())
            .cursor_pointer()
            .when(open, |d| d.bg(theme::wash_strong()))
            .when(!open, |d| d.hover(|s| s.bg(theme::wash())))
            .child(
                svg()
                    .path(Icon::Sort.path())
                    .size(theme::icon())
                    .flex_none()
                    .text_color(if open {
                        theme::text()
                    } else {
                        theme::text_subtle()
                    }),
            )
            .child(arrow)
            // Opens on press, like a menu; the scrim closes it again.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.toggle_sort_options(cx);
                    this.flyout_return("sort-options", window, cx);
                }),
            )
            .toolbar_menu("sort-options", {
                let this = cx.entity().downgrade();
                move |window, cx| {
                    let _ = this.update(cx, |this, cx| this.toggle_sort_options_by_key(window, cx));
                }
            })
            .when(!open, |d| d.tooltip_below(t!("view.sort")));
        let mut root = div().relative().flex_none().child(button);
        if open {
            let viewport = window.viewport_size();
            let scrim = deferred(
                anchored().position(point(px(0.), px(0.))).child(
                    div()
                        .id("sort-options-scrim")
                        .w(viewport.width)
                        .h(viewport.height)
                        .occlude()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _: &MouseDownEvent, window, cx| {
                                cx.stop_propagation();
                                this.close_sort_options(cx);
                                this.flyout_return("sort-options", window, cx);
                            }),
                        ),
                ),
            )
            .with_priority(1);
            root = root.child(scrim);
        }
        if let Some(((), frame)) = self
            .sort_options
            .motion
            .frame(open.then_some(()), window, cx)
        {
            let panel = self.sort_options_panel(window, cx);
            let panel = frame.panel(panel, false);
            root = root.child(Self::view_options_flyout(panel));
        }
        root.into_any_element()
    }

    fn sort_options_panel(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let sort = self.sort;
        let choices = self.flyout_choices(cx);
        let mark =
            |choice: Choice| self.flyout_mark(choices.iter().position(|c| *c == choice), window);
        let columns: Vec<AnyElement> = SORT_COLUMNS
            .into_iter()
            .map(|column| {
                choice_row(
                    ("sort-by", column as usize).into(),
                    format!("sort-by-{}", column_key(column)),
                    column_label(column),
                    (sort.column == column, mark(Choice::SortBy(column))),
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.pick_sort_column(column, cx);
                    }),
                )
            })
            .collect();
        let directions: Vec<AnyElement> = [true, false]
            .into_iter()
            .map(|ascending| {
                let (key, label) = if ascending {
                    ("ascending", t!("settings.ascending"))
                } else {
                    ("descending", t!("settings.descending"))
                };
                choice_row(
                    ("sort-order", usize::from(ascending)).into(),
                    format!("sort-{key}"),
                    label,
                    (
                        sort.ascending == ascending,
                        mark(Choice::SortOrder(ascending)),
                    ),
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.pick_sort_direction(ascending, cx);
                    }),
                )
            })
            .collect();
        div()
            .id("sort-options-panel")
            .a11y(gpui::Role::Dialog, t!("view.sort"))
            .map(|d| self.flyout_keys(self.sort_options.open, d, window, cx))
            .occlude()
            .w(panel_w())
            .p(theme::s_8())
            .flex()
            .flex_col()
            .gap(theme::s_2())
            .map(|d| theme::flyout_surface(d, false))
            .text_size(theme::fs_14())
            .text_color(theme::text())
            .child(super::viewopts::section_label(t!("settings.sort_by")))
            .children(columns)
            .child(div().my(theme::s_4()).h(px(1.)).bg(theme::line()))
            .child(
                div().flex().children(
                    directions
                        .into_iter()
                        .map(|d| div().flex_1().min_w_0().child(d)),
                ),
            )
            .child(choice_row(
                "sort-grouping".into(),
                "sort-grouping".into(),
                t!("settings.group_rows"),
                (
                    self.display.group_rows,
                    mark(Choice::Switch(super::toolbar::ViewSwitch::GroupRows)),
                ),
                cx.listener(|this, _, _, cx| this.toggle_group_rows(cx)),
            ))
            .when(
                !self.search.mode
                    && crate::settings::SettingsStore::global(cx)
                        .read(cx)
                        .settings
                        .remember_folder_views,
                |d| {
                    d.child(choice_row(
                        "sort-children".into(),
                        "sort-children".into(),
                        t!("sort.subfolders"),
                        (self.remembers_children(cx), mark(Choice::Subfolders)),
                        cx.listener(|this, _, _, cx| this.toggle_children(cx)),
                    ))
                },
            )
    }
}

/// One choice in the flyout: a check when it is the current one, then its name; `(claim, ring)`:
/// the keyboard is on it (see `explorer/toolbar.rs`).
fn choice_row(
    id: ElementId,
    selector: String,
    label: Cow<'static, str>,
    (checked, (claim, ring)): (bool, Mark),
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let label = label.into_owned();
    div()
        .id(id)
        .debug_selector(move || selector)
        .a11y(gpui::Role::RadioButton, label.clone())
        .aria_toggled(crate::a11y::toggled(checked))
        .when(
            claim,
            gpui::StatefulInteractiveElement::aria_active_descendant,
        )
        .when(ring, |d| d.shadow(crate::theme::focus_ring()))
        .flex()
        .flex_none()
        .items_center()
        .gap(theme::s_8())
        // A menu row's height and corners: the flyout's choices are rows of a short list.
        .h(theme::h_ctl_md())
        .px(theme::s_8())
        .rounded(theme::r_8())
        .cursor_pointer()
        .hover(|s| s.bg(theme::wash()))
        .child(
            svg()
                .path(Icon::Check.path())
                .flex_none()
                .size(theme::icon())
                .text_color(if checked {
                    theme::signal()
                } else {
                    theme::clear()
                }),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .when(checked, |d| d.font_weight(theme::FW_STRONG))
                .child(label),
        )
        .on_click(on_click)
        .into_any_element()
}
