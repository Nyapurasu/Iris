//! Favorite folders, their groups and the Recycle Bin in the sidebar.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnimationExt, AnyElement, App, Bounds, ClickEvent, Context, DragMoveEvent, Entity,
    Focusable as _, MouseButton, MouseDownEvent, Pixels, ScrollHandle, SharedString, Subscription,
    Window, anchored, canvas, deferred, div, point, prelude::*, px,
};
use rust_i18n::t;

use super::pin_drag::start_pin_drag;
use super::sections::{section_id, section_rule};
use super::{
    DraggedPin, FileDropTarget as _, MoreFavoritesMode, Sidebar, SidebarAction, display_name,
    place_icon,
};
use crate::a11y::A11yExt as _;
use crate::assets::Icon;
use crate::explorer::drop_policy::{Role, Target as DropTarget};
use crate::explorer::{Added, DropPlace, Look, TakesDrops as _};
use crate::settings::{PinSlot, SettingsStore, SidebarSection};
use crate::shell::Place;
use crate::text_input::{InputEvent, TextInput};
use crate::theme;
use crate::workspace::pindrop::{self, PinDrops as _};
use crate::workspace::tabdrag::PlaceRow;
use crate::workspace::{DraggedTab, Workspace};

const HOVER_GROUPS: u8 = 1;
const HOVER_BRIDGE: u8 = 2;
const HOVER_MENU: u8 = 4;
const HOVER_SUBMENU: u8 = 8;
const MIN_FAVORITES: usize = 6;
const FAVORITE_FOLD: Duration = Duration::from_millis(165);

pub(in crate::workspace) fn favorite_row_height() -> Pixels {
    (theme::h_row_side() - theme::s_4()).max(theme::h_ctl_xs())
}

/// Both sidebars animate manual folds. Only the compact icon rail limits the row count.
#[derive(Default)]
pub(in crate::workspace) struct FavoriteFit {
    limit: Rc<Cell<Option<usize>>>,
    rows: RefCell<FavoriteRows>,
}

#[derive(Default)]
struct FavoriteRows {
    total: usize,
    shown: usize,
    moving: Option<(Instant, Vec<f32>)>,
}

impl FavoriteRows {
    fn at(&self, now: Instant) -> Vec<f32> {
        let Some((started, from)) = self.moving.as_ref() else {
            return Vec::new();
        };
        let t = crate::motion::progress(now.saturating_duration_since(*started), FAVORITE_FOLD);
        if t >= 1. {
            return Vec::new();
        }
        let t = crate::motion::ease_out_soft(t);
        from.iter()
            .enumerate()
            .map(|(ix, from)| {
                let to = f32::from(u8::from(ix < self.shown));
                from + (to - from) * t
            })
            .collect()
    }
}

pub(in crate::workspace) struct FavoriteLayout {
    pub(in crate::workspace) shown: usize,
    amounts: Vec<f32>,
}

impl FavoriteLayout {
    pub(in crate::workspace) fn len(&self) -> usize {
        self.shown.max(self.amounts.len())
    }

    pub(in crate::workspace) fn amount(&self, ix: usize) -> f32 {
        self.amounts
            .get(ix)
            .copied()
            .unwrap_or_else(|| f32::from(u8::from(ix < self.shown)))
    }
}

/// The outgoing rows keep their room while they fold. Their contents slide upward and fade.
pub(in crate::workspace) fn folding_favorite(
    row: AnyElement,
    height: Pixels,
    gap: Pixels,
    amount: f32,
) -> AnyElement {
    if amount >= 1. {
        return row;
    }
    div()
        .debug_selector(|| "favorite-folding".into())
        .relative()
        .flex_none()
        .h(height * amount)
        .mb(-gap * (1. - amount))
        .overflow_hidden()
        .opacity(amount)
        .child(
            div()
                .relative()
                .top(-theme::s_6() * (1. - amount))
                .child(row),
        )
        .into_any_element()
}

impl FavoriteFit {
    pub(in crate::workspace) fn shown(&self, total: usize) -> usize {
        self.limit.get().unwrap_or(MIN_FAVORITES).min(total)
    }

    pub(in crate::workspace) fn layout(
        &self,
        shown: usize,
        total: usize,
        sidebar: &Sidebar,
        cx: &Context<Sidebar>,
    ) -> FavoriteLayout {
        let mut state = self.rows.borrow_mut();
        let now = cx.background_executor().now();
        if !crate::motion::enabled() || state.total != total || cx.has_active_drag() {
            *state = FavoriteRows {
                total,
                shown,
                moving: None,
            };
        } else if state.shown != shown {
            // If the window changes direction while resizing, reverse from the current height.
            let mut from = state.at(now);
            if from.is_empty() {
                from.resize(state.shown, 1.);
            }
            from.resize(from.len().max(shown), 0.);
            state.shown = shown;
            state.moving = Some((now, from));
        }
        let amounts = state.at(now);
        if amounts.is_empty() {
            state.moving = None;
        } else {
            sidebar.frame_wanted.set(true);
        }
        FavoriteLayout { shown, amounts }
    }

    pub(in crate::workspace) fn measure(
        &self,
        scroll: &ScrollHandle,
        counts: (usize, usize),
        item_count: usize,
        step: Pixels,
        cx: &Context<Sidebar>,
    ) -> Option<AnyElement> {
        let (total, shown) = counts;
        // During the transition parts of rows are still in the layout. Measure the settled sizes.
        if total <= MIN_FAVORITES || shown == 0 || self.rows.borrow().moving.is_some() {
            return None;
        }
        let last = item_count.checked_sub(1)?;
        let limit = Rc::clone(&self.limit);
        let scroll = scroll.clone();
        let sidebar = cx.entity().downgrade();
        Some(
            canvas(
                move |bounds, window, _| {
                    let Some(first) = scroll.bounds_for_item(0) else {
                        return;
                    };
                    let Some(last) = scroll.bounds_for_item(last) else {
                        return;
                    };
                    let used = last.bottom() - first.top();
                    let rendered = shown + usize::from(shown < total);
                    let reserved = used - step * rendered as f32;
                    let available = bounds.size.height;
                    let slots = ((available - reserved + px(0.5)) / step).floor() as usize;
                    let next = fit_favorites(total, slots);
                    if next != limit.get().unwrap_or(MIN_FAVORITES).min(total) {
                        limit.set(Some(next));
                        window.on_next_frame(move |_, cx| {
                            let _ = sidebar.update(cx, |_, cx| cx.notify());
                        });
                    }
                },
                |_, (), _, _| {},
            )
            .absolute()
            .inset_0()
            .into_any_element(),
        )
    }
}

fn fit_favorites(total: usize, slots: usize) -> usize {
    if slots >= total {
        total
    } else {
        slots.saturating_sub(1).max(MIN_FAVORITES).min(total)
    }
}

fn favorite_glyph(
    path: &Path,
    icon: Icon,
    image: Option<std::sync::Arc<gpui::RenderImage>>,
) -> AnyElement {
    if let Some(glyph) = crate::prefs::favorite_icon(path) {
        crate::assets::tinted(glyph, theme::icon(), theme::signal())
    } else if let Some(rgb) = crate::prefs::favorite_color(path) {
        crate::explorer::colored_folder_icon(rgb, theme::icon())
    } else if let Some(image) = image {
        crate::media::icon_element(image, theme::icon())
    } else {
        crate::assets::tinted(icon, theme::icon(), theme::text_muted())
    }
}

fn favorite_ghost(
    path: &Path,
    label: String,
    icon: Icon,
    image: Option<std::sync::Arc<gpui::RenderImage>>,
) -> AnyElement {
    div()
        .h(favorite_row_height())
        .flex_none()
        .flex()
        .items_center()
        .gap(theme::s_4())
        .pl(theme::s_4() + theme::s_20() + theme::s_4())
        .pr(theme::s_8())
        .child(favorite_glyph(path, icon, image))
        .child(div().min_w_0().truncate().child(label))
        .into_any_element()
}

impl Sidebar {
    /// Pinned list row: draggable, flashes when just added. A folder or tab dragged over its top or
    /// bottom edge goes in above or below it (`workspace/pindrop.rs`).
    fn pin_list_row(
        &self,
        ix: usize,
        path: &Path,
        label: String,
        icon: Icon,
        row: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let workspace = self.workspace.clone();
        let dragged = DraggedPin {
            path: path.to_path_buf(),
            label: label.into(),
            icon,
        };
        // Over this row, or over the "Pinned" heading (first in the list).
        let mark = match (self.pin_target.slot(), self.pin_target.mark()) {
            (Some(_), Some(m)) if m.ix == ix => Some(pindrop::insertion_mark(false, m.before)),
            (Some(PinSlot::Row(0)), None) if ix == 0 => Some(pindrop::insertion_mark(false, true)),
            _ => None,
        };
        // The favorite being dragged, a list entry now: its row is the gap where it would land.
        let gap = self.favorite_drag.pin_dragging
            && cx.has_active_drag()
            && self.favorite_drag.dragged_pin() == Some(path);
        let row = div()
            .id(SharedString::from(format!("pin-row-{}", path.display())))
            .debug_selector(move || format!("pin-row-{ix}"))
            .relative()
            .rounded(theme::r_8())
            .when(gap, |d| {
                // Where it lands, drawn like the block that showed the list takes it.
                // A row's height with its border, so the rows under it don't move when it opens.
                d.debug_selector(|| "pin-row-gap".to_owned())
                    .h(favorite_row_height())
                    .overflow_hidden()
                    .mx(theme::s_4())
                    .border_1()
                    .border_dashed()
                    .border_color(theme::signal_line())
                    .bg(theme::signal_wash())
            })
            .child(if gap {
                div().invisible().child(row).into_any_element()
            } else {
                row
            })
            .children(mark)
            .with_file_drop(Workspace::favorite_drop_place(path, ix, self.workspace.clone()), cx)
            .on_drag_move(
                self.on_window(move |this, e: &DragMoveEvent<DraggedTab>, _, cx| {
                    this.pin_hover(ix, e, cx);
                }),
            )
            // A favorite dragged over the list (a tile taken out of the grid, or another entry)
            // takes this row's place at once, the rows making room: no insertion line.
            .on_drag_move(
                self.on_window(move |this, e: &DragMoveEvent<DraggedPin>, _, cx| {
                    this.pin_over_row(ix, e, cx);
                }),
            )
            .with_pin_drops(&self.workspace)
            .on_drag(dragged, move |dragged, grab, _, cx| {
                start_pin_drag(&workspace, dragged, grab, cx)
            })
            .on_drop(self.on_window(|this, _: &DraggedPin, _, cx| this.drop_pin_in_list(cx)));
        match crate::workspace::pin_flash(path) {
            // Just pinned here: background fades out from the accent color.
            Some(serial) => row
                .with_animation(
                    ("pin-flash", serial as usize),
                    crate::motion::transition(crate::motion::FLASH)
                        .with_easing(crate::motion::ease_out_soft),
                    |el, t| el.bg(theme::blend(theme::signal_wash(), theme::clear(), t)),
                )
                .into_any_element(),
            None => row.into_any_element(),
        }
    }

    /// The places of the window's active pane, which the favorites are named and drawn from.
    pub(in crate::workspace) fn places<'a>(&self, cx: &'a App) -> &'a [Place] {
        self.props
            .view
            .as_ref()
            .map_or(&[][..], |view| &*view.read(cx).places)
    }

    /// Quick access folders for the collapsed sidebar.
    pub(in crate::workspace) fn favorites(&self, cx: &App) -> Vec<(PathBuf, String, Icon)> {
        // Read only: the settings exist by the time the sidebar draws (memory-only in tests).
        let store = SettingsStore::try_global(cx);
        let default = crate::settings::Settings::default();
        let settings = store.as_ref().map_or(&default, |s| &s.read(cx).settings);
        tiles_of(settings, self.places(cx))
    }

    /// Favorites use the standard folder row as a link to open the folder.
    #[expect(
        clippy::too_many_lines,
        reason = "keeps the layout and its interaction handlers together"
    )]
    pub(super) fn render_pins(
        &self,
        current: Option<&Path>,
        cx: &mut Context<Self>,
    ) -> (Vec<AnyElement>, Option<usize>) {
        let settings = &SettingsStore::global(cx).read(cx).settings;
        let recycle_pinned = settings.recycle_pinned;
        let home_hidden = self.section_hidden_live(SidebarSection::Home, cx);
        let collapsed = settings.is_collapsed(SidebarSection::Favorites);
        let list_hidden = self.section_hidden_live(SidebarSection::Favorites, cx);
        let has_groups = !settings.favorite_groups.is_empty();
        let places = self.places(cx);
        let favorites = if list_hidden {
            Vec::new()
        } else {
            settings.favorite_rows(places)
        };
        let heading = !list_hidden
            && (self.props.edit_sections.is_some()
                || !favorites.is_empty()
                || has_groups
                || recycle_pinned);
        let folded = heading && collapsed;
        let count = favorites.len();
        // Let the places list scroll instead of moving pins into a menu when
        // a folder expands below them.
        let shown = if folded { 0 } else { count };
        let layout = self.favorite_fit.layout(shown, count, self, cx);
        self.fav_here
            .set(current.is_some_and(|here| favorites.iter().take(shown).any(|path| path == here)));
        let favorites: Vec<_> = favorites
            .into_iter()
            .take(layout.len())
            .map(|path| favorite_entry(settings, places, path))
            .collect();
        let row_offset = usize::from(heading) * (1 + usize::from(!home_hidden));
        let mut pinned_rows = Vec::new();
        let mut pinned_keys = Vec::new();
        for (ix, (path, label, icon)) in favorites.into_iter().enumerate() {
            let amount = layout.amount(ix);
            if ix >= shown {
                let image = self.cached_window_place_icon(&path, icon, theme::icon(), cx);
                pinned_rows.push(folding_favorite(
                    favorite_ghost(&path, label, icon, image),
                    favorite_row_height(),
                    theme::s_2(),
                    amount,
                ));
                pinned_keys.push(PlaceRow::Pinned(path, 0));
            } else {
                let row_at = pinned_rows.len();
                self.render_tree(
                    &path,
                    label.clone(),
                    None,
                    Some(icon),
                    0,
                    None,
                    current,
                    true,
                    row_offset,
                    &mut pinned_rows,
                    cx,
                );
                let row = pinned_rows.remove(row_at);
                let row = self.pin_list_row(ix, &path, label, icon, row, cx);
                pinned_rows.insert(
                    row_at,
                    folding_favorite(row, favorite_row_height(), theme::s_2(), amount),
                );
                pinned_keys.extend(
                    (0..pinned_rows.len() - row_at).map(|n| PlaceRow::Pinned(path.clone(), n)),
                );
            }
        }
        let mut out = Vec::new();
        // The Recycle Bin is pinned by default and always sits last; it cannot be dragged. A
        // favorite or folder dragged over it goes in last in the list, just above it.
        if recycle_pinned && !list_hidden && !folded {
            let end = count;
            // Its own mark, or none: a pinned row's bottom edge marks that row instead.
            let marked = self.pin_target.slot() == Some(PinSlot::Row(end))
                && self.pin_target.mark().is_none_or(|m| m.ix == end);
            pinned_rows.push(
                div()
                    .id("recycle-drop")
                    .debug_selector(|| "recycle-drop".to_owned())
                    .relative()
                    .child(self.render_recycle_row(cx))
                    .when(marked, |d| d.child(pindrop::insertion_mark(false, true)))
                    // Files let go on it are recycled (Shift: deleted); folders at its edges join
                    // the favorites above it.
                    .with_file_drop(Workspace::recycle_drop_place(end, self.workspace.clone()), cx)
                    .on_drag_move(
                        self.on_window(move |this, e: &DragMoveEvent<DraggedPin>, _, cx| {
                            this.pin_over_list(end, e, cx);
                        }),
                    )
                    .on_drag_move(
                        self.on_window(move |this, e: &DragMoveEvent<DraggedTab>, _, cx| {
                            this.pin_hover_at(PinSlot::Row(end), e, cx);
                        }),
                    )
                    .with_pin_drops(&self.workspace)
                    .on_drop(self.on_window(|this, _: &DraggedPin, _, cx| this.drop_pin_in_list(cx)))
                    .into_any_element(),
            );
            pinned_keys.push(PlaceRow::Recycle);
        }
        if heading {
            // Under the Home row a rule sets Favorites apart from it, as above the other sections;
            // with Home hidden nothing is above the heading, so no rule.
            if !home_hidden {
                out.push(section_rule(section_id(SidebarSection::Favorites).0));
            }
            out.push(
                self.section_header(
                    SidebarSection::Favorites, collapsed,
                     if has_groups && !folded {
                         vec![self.render_favorites_groups(false, false, cx)]
                     } else {
                         Vec::new()
                     },
                    cx,
                )
                    // A folder or tab goes first in the list; with the list collapsed, or no
                    // folder pinned and no Recycle Bin row to show the spot above, the heading
                    // itself shows it (one mark, where it lands).
                    .when(
                        (collapsed || (count == 0 && !recycle_pinned))
                            && self.pin_target.slot() == Some(PinSlot::Row(0)),
                        |d| d.child(pindrop::insertion_mark(false, false)),
                    )
                    .on_drag_move(self.on_window(|this, e: &DragMoveEvent<DraggedTab>, _, cx| {
                        this.pin_hover_at(PinSlot::Row(0), e, cx);
                    }))
                    .drop_target(Workspace::favorites_gap_place(
                        PinSlot::Row(0),
                        "fav-heading", self.workspace.clone()))
                    .on_drag_move(self.on_window(|this, e: &DragMoveEvent<DraggedPin>, _, cx| {
                        this.pin_over_list(0, e, cx);
                    }))
                    .with_pin_drops(&self.workspace)
                    // Dropping on the heading puts it first in the list.
                    .on_drop(self.on_window(|this, _: &DraggedPin, _, cx| this.drop_pin_in_list(cx)))
                    .into_any_element(),
            );
        }
        let start = out.len();
        // A parent for each pinned row, so a folder pinned and also shown under This PC doesn't
        // repeat an element id (the screen reader tree needs them unique). Each row stays its own
        // item of the scrolling list, so one cut off at its bottom is dimmed alone.
        out.extend(
            pinned_rows
                .into_iter()
                .zip(pinned_keys)
                .enumerate()
                .map(|(ix, (row, key))| {
                    self.favorite_drag.rows.item(
                        key,
                        div()
                            .id(("pinned", ix))
                            .flex()
                            .flex_col()
                            .child(row)
                            .into_any_element(),
                    )
                }),
        );
        (out, (!folded).then_some(start))
    }

    /// Physical size a favorite's custom icon, drawn `size` wide, is asked for at: by the
    /// window's scale, not the active view's, which a Home or Settings page leaves at 1 and so
    /// had the icons asked for too small and stretched (#761).
    #[cfg(test)]
    pub(crate) fn favorite_icon_px(&self, size: Pixels) -> u32 {
        crate::media::icon_source_px(f32::from(size), self.window_scale.get())
    }

    /// Windows icons for the favorite tiles and their collapsed counterparts. Use the icon for
    /// the folder or drive itself when available, and the Windows type icon otherwise.
    pub(in crate::workspace) fn favorite_icons(
        &self,
        favorites: &[(PathBuf, String, Icon)],
        size: Pixels,
        cx: &mut Context<Self>,
    ) -> Vec<Option<Arc<gpui::RenderImage>>> {
        let Some(view) = self.props.view.clone() else {
            return vec![None; favorites.len()];
        };
        let media = view.read(cx).media.clone();
        let keys: Vec<_> = favorites
            .iter()
            .map(|(path, _, icon)| {
                crate::media::MediaKey::windows_place(
                    path,
                    *icon,
                    f32::from(size),
                    self.window_scale.get(),
                )
            })
            .collect();
        let owner = self.workspace.entity_id();
        media.update(cx, |media, cx| media.window_icons(owner, &keys, cx))
    }

    pub(in crate::workspace) fn window_place_icon(
        &self,
        path: &Path,
        icon: Icon,
        size: Pixels,
        cx: &mut Context<Self>,
    ) -> Option<Arc<gpui::RenderImage>> {
        if icon == Icon::Lock {
            return None;
        }
        let media = self.props.view.as_ref()?.read(cx).media.clone();
        let key = crate::media::MediaKey::windows_place(
            path,
            icon,
            f32::from(size),
            self.window_scale.get(),
        );
        let owner = self.workspace.entity_id();
        media.update(cx, |media, cx| {
            media.window_icons(owner, &[key], cx).pop().flatten()
        })
    }

    fn window_stock_icon(
        &self,
        key: crate::media::MediaKey,
        cx: &mut Context<Self>,
    ) -> Option<Arc<gpui::RenderImage>> {
        let media = self.props.view.as_ref()?.read(cx).media.clone();
        let owner = self.workspace.entity_id();
        media.update(cx, |media, cx| {
            media
                .window_icons(owner, &[(key, None)], cx)
                .pop()
                .flatten()
        })
    }

    pub(in crate::workspace) fn window_home_icon(
        &self,
        size: Pixels,
        cx: &mut Context<Self>,
    ) -> Option<Arc<gpui::RenderImage>> {
        self.window_stock_icon(
            crate::media::MediaKey::windows_home(f32::from(size), self.window_scale.get()),
            cx,
        )
    }

    pub(in crate::workspace) fn window_this_pc_icon(
        &self,
        size: Pixels,
        cx: &mut Context<Self>,
    ) -> Option<Arc<gpui::RenderImage>> {
        self.window_stock_icon(
            crate::media::MediaKey::windows_this_pc(f32::from(size), self.window_scale.get()),
            cx,
        )
    }

    pub(in crate::workspace) fn window_recycle_bin_icon(
        &self,
        size: Pixels,
        cx: &mut Context<Self>,
    ) -> Option<Arc<gpui::RenderImage>> {
        let full = self
            .props
            .view
            .as_ref()
            .is_some_and(|view| view.read(cx).media.read(cx).bin_full);
        let key = crate::media::MediaKey::windows_recycle_bin(
            f32::from(size),
            self.window_scale.get(),
            full,
        );
        self.window_stock_icon(key, cx)
    }

    pub(in crate::workspace) fn cached_window_place_icon(
        &self,
        path: &Path,
        icon: Icon,
        size: Pixels,
        cx: &App,
    ) -> Option<Arc<gpui::RenderImage>> {
        if icon == Icon::Lock {
            return None;
        }
        let media = self.props.view.as_ref()?.read(cx).media.clone();
        let key = crate::media::MediaKey::windows_place(
            path,
            icon,
            f32::from(size),
            self.window_scale.get(),
        );
        media.read(cx).window_icon(&key)
    }

    /// Pinned-list row for the Recycle Bin. Click opens it here (Ctrl: new tab; middle click: a new tab behind).
    pub(in crate::workspace) fn recycle_menu() -> Vec<super::SidebarRow> {
        vec![
            (
                t!("sidebar.open_in_new_tab").to_string().into(),
                SidebarAction::OpenRecycleInNewTab,
            ),
            (
                t!("sidebar.remove_favorite").to_string().into(),
                SidebarAction::SetRecyclePinned(false),
            ),
        ]
    }
    fn render_recycle_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let open = self.props.recycle_open;
        let menu = Self::recycle_menu();
        let row_menu = menu.clone();
        let row = div()
            .id("open-recycle")
            .debug_selector(|| "open-recycle".to_owned())
            .a11y(gpui::Role::TreeItem, t!("recycle.title"))
            .aria_selected(open)
            .h(theme::h_row_side())
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::s_4())
            .pl(theme::s_4())
            .pr(theme::s_8())
            .rounded(theme::r_8())
            .cursor_pointer()
            // Shown in the active tab: marked like the current folder in the tree above.
            .relative()
            .when(open, |d| d.bg(theme::selection()))
            .when(!open, |d| d.hover(|s| s.bg(theme::sidebar_hover())))
            // Same width as a tree chevron, so the icon lines up with the folders above.
            .child(div().size(theme::s_20()).flex_none())
            .child(
                self.window_recycle_bin_icon(theme::icon(), cx)
                    .or_else(|| crate::media::stock_recycle_bin_icon(theme::icon()))
                    .map_or_else(
                        || crate::media::icon_placeholder(theme::icon()),
                        |image| {
                            #[cfg(test)]
                            self.rendered_recycle_win_icon.set(true);
                            crate::media::icon_element(image, theme::icon())
                        },
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .pl(theme::s_4())
                    .child(t!("recycle.title").into_owned()),
            )
            .on_click(self.on_window(move |this, e: &ClickEvent, window, cx| {
                let kind = super::super::pages::PageKind::Recycle;
                if !this.ctrl_clicked_page(kind, e.modifiers(), window, cx) {
                    this.open_recycle(false, window, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Middle,
                self.on_window(|this, e: &MouseDownEvent, window, cx| {
                    this.open_page_in_background(super::super::pages::PageKind::Recycle, e.modifiers.control, window, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                self.on_window(move |this, e: &MouseDownEvent, _, cx| {
                    this.open_sidebar_menu(e.position, menu.clone(), cx);
                }),
            );
        self.nav_row(
            row,
            gpui::SharedString::from("recycle"),
            open,
            move || super::super::sidebar_keys::NavRow {
                depth: 1,
                expanded: None,
                open: std::rc::Rc::new(|this, window, cx| this.open_recycle(false, window, cx)),
                expand: None,
                menu: Some(std::rc::Rc::new(move |_, _| row_menu.clone())),
            },
            self.workspace.clone(),
        )
        .into_any_element()
    }

    /// The box to draw for `path` while it is the favorite being renamed.
    pub(crate) fn favorite_rename_box(&self, path: &Path) -> Option<Entity<TextInput>> {
        self.favorite_rename
            .as_ref()
            .filter(|r| r.path == path)
            .map(|r| r.input.clone())
    }

    fn schedule_more_favorites_close(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !self.more_favorites.is_open()
            || self.more_favorites.is_pinned()
            || self.more_favorites.hover_mask != 0
        {
            return;
        }
        self.more_favorites.close_task = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(280))
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.more_favorites.close_task = None;
                if this.more_favorites.is_open()
                    && !this.more_favorites.is_pinned()
                    && this.more_favorites.hover_mask == 0
                    && !this.more_favorites.pointer_inside(window.mouse_position())
                {
                    this.close_more_favorites(false, true, cx);
                }
            });
        }));
    }

    fn set_more_hover(&mut self, bit: u8, hovered: bool, window: &Window, cx: &mut Context<Self>) {
        if hovered {
            self.more_favorites.hover_mask |= bit;
            self.more_favorites.close_task = None;
            if bit == HOVER_GROUPS {
                self.more_favorites.closing = None;
                if !self.more_favorites.is_open() {
                    self.more_favorites.mode = MoreFavoritesMode::HoverOpen;
                    self.more_favorites.serial += 1;
                    cx.notify();
                }
            }
        } else {
            self.more_favorites.hover_mask &= !bit;
            self.schedule_more_favorites_close(window, cx);
        }
    }

    pub(super) fn close_more_favorites(
        &mut self,
        close_locations: bool,
        animate: bool,
        cx: &mut Context<Self>,
    ) {
        self.more_favorites.close_task = None;
        let was_open = self.more_favorites.is_open();
        self.more_favorites.mode = MoreFavoritesMode::Closed;
        self.more_favorites.hover_mask = 0;
        self.more_favorites.group = None;
        self.more_favorites.menu_bounds.set(Bounds::default());
        self.more_favorites.submenu_bounds.set(Bounds::default());
        if close_locations || (self.more_locations.open && self.more_locations.hover_mask == 0) {
            self.close_more_locations(animate, cx);
        }
        if was_open && animate {
            let anchor = self.more_favorites.anchor.get();
            crate::motion::Leaving::start(
                self,
                anchor,
                |this| &mut this.more_favorites.closing,
                cx,
            );
        } else {
            self.more_favorites.closing = None;
            cx.notify();
        }
    }

    /// Opens the favorite groups from the section heading.
    pub(in crate::workspace) fn render_favorites_groups(
        &self,
        overflow: bool,
        rail: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active = self.more_favorites.is_open();
        let anchor = Rc::clone(&self.more_favorites.anchor);
        let label = if overflow {
            t!("sidebar.favorites_more")
        } else {
            t!("sidebar.favorite_groups")
        }
        .into_owned();
        div()
            .id("favorites-groups")
            .debug_selector(|| "favorites-groups".to_owned())
            .a11y_button(label.clone())
            .aria_expanded(active)
            .relative()
            .size(theme::h_ctl_xs().min(theme::h_row_side()))
            .when(rail, |d| {
                d.w(theme::h_ctl()).h(favorite_row_height()).flex_none()
            })
            .flex()
            .items_center()
            .justify_center()
            .rounded(theme::r_8())
            .cursor_pointer()
            .text_size(theme::fs_12())
            .text_color(if active {
                theme::text()
            } else {
                theme::text_muted()
            })
            .when(active, |d| d.bg(theme::wash_strong()))
            .when(!active, |d| {
                d.hover(|s| s.bg(theme::wash_strong()).text_color(theme::text()))
            })
            .child(crate::assets::tinted(
                Icon::More,
                theme::icon_sm(),
                if active {
                    theme::signal()
                } else {
                    theme::text_muted()
                },
            ))
            .tooltip(crate::workspace::tooltip(label))
            .child(
                canvas(
                    move |bounds, _, _| {
                        anchor.set(bounds);
                    },
                    |_, (), _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .on_hover(cx.listener(move |this, &hovered, window, cx| {
                if hovered {
                    this.more_favorites.rail = rail;
                    if rail {
                        this.peek.bump();
                    }
                }
                this.set_more_hover(HOVER_GROUPS, hovered, window, cx);
            }))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.more_favorites.rail = rail;
                this.more_favorites.close_task = None;
                if this.more_favorites.is_pinned() {
                    this.close_more_favorites(false, true, cx);
                } else {
                    if !this.more_favorites.is_open() {
                        this.more_favorites.serial += 1;
                    }
                    this.more_favorites.closing = None;
                    this.more_favorites.mode = MoreFavoritesMode::Pinned;
                    cx.notify();
                }
            }))
            .into_any_element()
    }

    #[expect(
        clippy::too_many_lines,
        reason = "describes the operation and its completion in one place"
    )]
    fn build_more_menu_panel(
        &self,
        settings: &crate::settings::Settings,
        places: &[Place],
        active_group: Option<&crate::settings::FavoriteGroup>,
        max_list_h: Pixels,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        let groups = &settings.favorite_groups;
        let fit = &self.rail_favorite_fit;
        let favorites = settings.favorite_rows(places);
        let shown = if self.more_favorites.rail {
            fit.shown(favorites.len())
        } else {
            favorites.len()
        };
        // As rows gain space in the sidebar, let them give up the same fraction of their space
        // in an open menu. Leaving rows use the same face without interactive targets.
        let amounts = {
            let state = fit.rows.borrow();
            if self.more_favorites.rail
                && self.more_favorites.is_open()
                && state.shown == shown
                && state.total == favorites.len()
            {
                state.at(cx.background_executor().now())
            } else {
                Vec::new()
            }
        };
        let first = amounts
            .iter()
            .position(|&amount| amount < 1.)
            .unwrap_or(shown)
            .min(shown);
        let mut rows: Vec<AnyElement> = favorites
            .into_iter()
            .enumerate()
            .skip(first)
            .filter_map(|(ix, path)| {
                let amount = 1. - amounts.get(ix).copied().unwrap_or(0.);
                if amount <= 0. {
                    return None;
                }
                let (path, label, icon) = favorite_entry(settings, places, path);
                let row = if ix >= shown {
                    self.render_more_folder_row(("fav-more-item", ix), path, label, icon, cx)
                } else {
                    let image = self.cached_window_place_icon(&path, icon, theme::icon(), cx);
                    more_folder_face(&path, label, icon, image).into_any_element()
                };
                Some(folding_favorite(row, theme::h_row_side(), px(0.), amount))
            })
            .collect();
        if !rows.is_empty() && !groups.is_empty() {
            rows.push(
                div()
                    .h(px(1.))
                    .my(theme::s_4())
                    .mx(theme::s_8())
                    .bg(theme::line())
                    .into_any_element(),
            );
        }
        for (ix, group) in groups.iter().enumerate() {
            let active = active_group.is_some_and(|g| g.name == group.name);
            rows.push(Self::render_more_group_row(
                ix,
                group.name.clone(),
                group.parsed_color(),
                active,
                cx,
            ));
        }
        if rows.is_empty() {
            return None;
        }
        let menu_bounds = Rc::clone(&self.more_favorites.menu_bounds);
        let card = div()
            .id("favorites-more-menu")
            .debug_selector(|| "favorites-more-menu".to_owned())
            .relative()
            .w(theme::scaled_px(240.))
            .py(theme::s_4())
            .map(|d| theme::frosted_surface(d, theme::r_12(), theme::elev_menu(), true))
            .occlude()
            .on_hover(cx.listener(|this, &hovered, window, cx| {
                this.set_more_hover(HOVER_MENU, hovered, window, cx);
            }))
            .child(
                canvas(
                    move |bounds, _, _| {
                        menu_bounds.set(bounds);
                    },
                    |_, (), _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .child(
                div()
                    .relative()
                    .child(
                        div()
                            .id("favorites-more-scroll")
                            .max_h(max_list_h)
                            .overflow_y_scroll()
                            .track_scroll(&self.more_favorites.menu_scroll)
                            .flex()
                            .flex_col()
                            .children(rows),
                    )
                    .child(crate::scrollbar::scrollbar(
                        self.more_favorites.menu_scroll.clone(),
                        Rc::clone(&self.more_favorites.menu_bar),
                    )),
            );
        Some(card)
    }

    /// Overflow favorites and groups, anchored to the button in the heading or rail.
    #[expect(
        clippy::too_many_lines,
        reason = "keeps the layout and its interaction handlers together"
    )]
    pub(super) fn render_favorites_more_menu(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let leaving = if self.more_favorites.is_open() {
            None
        } else {
            let ghost = self.more_favorites.closing.as_ref()?;
            Some((ghost.value, ghost.id("favorites-more-leave")))
        };
        let anchor = leaving
            .as_ref()
            .map_or_else(|| self.more_favorites.anchor.get(), |(b, _)| *b);
        let viewport = window.viewport_size();
        let max_list_h = (viewport.height - theme::s_32() - theme::s_16())
            .min(theme::scaled_px(480.))
            .max(theme::scaled_px(140.));
        let settings = SettingsStore::global(cx).read(cx).settings.clone();
        let places = self.places(cx).to_vec();
        let active_group = self
            .more_favorites
            .is_open()
            .then(|| {
                self.more_favorites
                    .group
                    .as_deref()
                    .and_then(|name| settings.favorite_groups.iter().find(|g| g.name == name))
            })
            .flatten();
        let Some(main_card) =
            self.build_more_menu_panel(&settings, &places, active_group, max_list_h, cx)
        else {
            if self.more_favorites.is_open() {
                let sidebar = cx.entity().downgrade();
                cx.defer(move |cx| {
                    let _ =
                        sidebar.update(cx, |this, cx| this.close_more_favorites(false, false, cx));
                });
            }
            return None;
        };
        // Zero-gap hover bridge: starts right at `anchor.right()` with `pl(s_6())` inside the hit box.
        let pos = point(anchor.right(), anchor.top());
        let shell = if let Some((_, leave_id)) = leaving {
            div()
                .pl(theme::s_6())
                .child(crate::motion::leave(
                    main_card,
                    leave_id,
                    -crate::motion::NUDGE,
                    0.,
                ))
                .into_any_element()
        } else {
            let main_card = crate::motion::appear(
                main_card,
                ("favorites-more-appear", self.more_favorites.serial),
                -crate::motion::NUDGE,
                0.,
            );
            if active_group.is_none() {
                self.more_favorites.submenu_bounds.set(Bounds::default());
            }
            let flip_left = anchor.right() + theme::scaled_px(240. + 224. + 24.) > viewport.width;
            let slide_dx = if flip_left {
                crate::motion::NUDGE
            } else {
                -crate::motion::NUDGE
            };
            let submenu = active_group.map(|group| {
                let sub = self.render_more_group_submenu(group, &settings, &places, max_list_h, cx);
                crate::motion::appear(
                    div().child(sub),
                    SharedString::from(format!("favorites-more-sub-{}", group.name)),
                    slide_dx,
                    0.,
                )
            });
            div()
                .id("favorites-more-shell")
                .pl(theme::s_6())
                .flex()
                .when(flip_left, gpui::Styled::flex_row_reverse)
                .items_start()
                .gap(theme::s_4())
                .on_hover(cx.listener(|this, &hovered, window, cx| {
                    this.set_more_hover(HOVER_BRIDGE, hovered, window, cx);
                }))
                .on_mouse_down_out(cx.listener(|this, e: &MouseDownEvent, _, cx| {
                    if !this.more_favorites.anchor.get().contains(&e.position) {
                        this.close_more_favorites(false, true, cx);
                    }
                }))
                .child(main_card)
                .children(submenu)
                .into_any_element()
        };
        Some(
            deferred(
                anchored()
                    .position(pos)
                    .snap_to_window_with_margin(theme::s_8())
                    .child(shell),
            )
            .with_priority(3)
            .into_any_element(),
        )
    }

    fn render_more_group_row(
        ix: usize,
        name: String,
        color: Option<u32>,
        active: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hover_name = name.clone();
        let click_name = name.clone();
        let group_icon = if let Some(rgb) = color {
            crate::explorer::colored_folder_icon(rgb, theme::icon())
        } else {
            crate::assets::tinted(
                Icon::Folder,
                theme::icon(),
                if active {
                    theme::signal()
                } else {
                    theme::text_muted()
                },
            )
        };
        div()
            .id(("fav-more-group", ix))
            .debug_selector(move || format!("favorites-more-group-{ix}"))
            .h(theme::h_row_side())
            .mx(theme::s_4())
            .px(theme::s_8())
            .flex()
            .items_center()
            .gap(theme::s_8())
            .rounded(theme::r_8())
            .cursor_pointer()
            .text_size(theme::fs_13())
            .text_color(theme::text())
            .when(active, |d| d.bg(theme::wash_strong()))
            .when(!active, |d| d.hover(|s| s.bg(theme::sidebar_hover())))
            .child(group_icon)
            .child(div().flex_1().min_w_0().truncate().child(name))
            .child(crate::assets::tinted(
                Icon::ChevronRight,
                theme::icon_sm(),
                theme::text_subtle(),
            ))
            .on_hover(cx.listener(move |this, &hovered, _, cx| {
                if hovered && this.more_favorites.group.as_deref() != Some(hover_name.as_str()) {
                    this.more_favorites.group = Some(hover_name.clone());
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.more_favorites.group = Some(click_name.clone());
                cx.notify();
            }))
            .into_any_element()
    }

    fn render_more_group_submenu(
        &self,
        group: &crate::settings::FavoriteGroup,
        settings: &crate::settings::Settings,
        places: &[Place],
        max_list_h: Pixels,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut items: Vec<AnyElement> = group
            .folders
            .iter()
            .enumerate()
            .map(|(ix, path)| {
                let (path, label, icon) = favorite_entry(settings, places, path.clone());
                self.render_more_folder_row(("fav-more-sub", ix), path, label, icon, cx)
            })
            .collect();
        if items.is_empty() {
            items.push(
                div()
                    .px(theme::s_12())
                    .py(theme::s_8())
                    .text_size(theme::fs_12())
                    .text_color(theme::text_subtle())
                    .child(t!("sidebar.favorites_more_empty").into_owned())
                    .into_any_element(),
            );
        }
        let submenu_bounds = Rc::clone(&self.more_favorites.submenu_bounds);
        div()
            .id("favorites-more-submenu")
            .debug_selector(|| "favorites-more-submenu".to_owned())
            .relative()
            .w(theme::scaled_px(224.))
            .py(theme::s_4())
            .map(|d| theme::frosted_surface(d, theme::r_12(), theme::elev_menu(), true))
            .occlude()
            .on_hover(cx.listener(|this, &hovered, window, cx| {
                this.set_more_hover(HOVER_SUBMENU, hovered, window, cx);
            }))
            .child(
                canvas(
                    move |bounds, _, _| {
                        submenu_bounds.set(bounds);
                    },
                    |_, (), _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .child(
                div()
                    .relative()
                    .child(
                        div()
                            .id("favorites-more-sub-scroll")
                            .max_h(max_list_h)
                            .overflow_y_scroll()
                            .track_scroll(&self.more_favorites.submenu_scroll)
                            .flex()
                            .flex_col()
                            .children(items),
                    )
                    .child(crate::scrollbar::scrollbar(
                        self.more_favorites.submenu_scroll.clone(),
                        Rc::clone(&self.more_favorites.submenu_bar),
                    )),
            )
            .into_any_element()
    }

    fn render_more_folder_row(
        &self,
        id: (&'static str, usize),
        path: PathBuf,
        label: String,
        icon: Icon,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let image = self.window_place_icon(&path, icon, theme::icon(), cx);
        let face = more_folder_face(&path, label, icon, image);
        let open = path.clone();
        let tab_path = path.clone();
        let menu_path = path;
        let ws_open = self.workspace.clone();
        let ws_mid = self.workspace.clone();
        let ws_menu = self.workspace.clone();
        face.id(id)
            .debug_selector(move || format!("{}-{}", id.0, id.1))
            .cursor_pointer()
            .hover(|s| s.bg(theme::sidebar_hover()))
            .on_hover(cx.listener(move |this, &hovered, _, cx| {
                if hovered && id.0 == "fav-more-item" && this.more_favorites.group.is_some() {
                    this.more_favorites.group = None;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                this.close_more_favorites(true, false, cx);
                let _ = ws_open.update(cx, |ws, cx| {
                    ws.open_clicked(open.clone(), e.modifiers(), window, cx);
                });
            }))
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                    this.close_more_favorites(true, false, cx);
                    let _ = ws_mid.update(cx, |ws, cx| {
                        ws.open_middle_clicked(tab_path.clone(), e.modifiers, window, cx);
                    });
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    this.close_more_favorites(false, false, cx);
                    let _ = ws_menu.update(cx, |ws, cx| {
                        let menu = ws.favorite_menu(&menu_path, cx);
                        ws.open_sidebar_menu(e.position, menu, cx);
                    });
                }),
            )
            .into_any_element()
    }
}

fn more_folder_face(
    path: &Path,
    label: String,
    icon: Icon,
    image: Option<Arc<gpui::RenderImage>>,
) -> gpui::Div {
    div()
        .h(theme::h_row_side())
        .mx(theme::s_4())
        .px(theme::s_8())
        .flex()
        .items_center()
        .gap(theme::s_8())
        .rounded(theme::r_8())
        .text_size(theme::fs_13())
        .text_color(theme::text())
        .child(favorite_glyph(path, icon, image))
        .child(div().flex_1().min_w_0().truncate().child(label))
}

/// What a favorite on the tiles is called without a name of its own: the place's name (a mapped
/// drive's custom one included), or the folder's.
fn favorite_default(names: &crate::place_names::Names, places: &[Place], path: &Path) -> String {
    places.iter().find(|p| p.path == path).map_or_else(
        || display_name(path),
        |p| crate::place_names::place_label(names, p),
    )
}

/// A favorite being renamed in place, and the box it is typed in.
pub(in crate::workspace) struct FavoriteRename {
    pub(in crate::workspace) path: PathBuf,
    /// Its name without one of its own; typing it (or nothing) brings it back.
    default: String,
    pub(in crate::workspace) input: Entity<TextInput>,
    _subscriptions: [Subscription; 2],
}

/// The favorites with their names and icons, in order: the sidebar's tiles and Home's cards
/// (#173) show the same list.
pub(in crate::workspace) fn favorite_tiles(
    places: &[Place],
    cx: &mut App,
) -> Vec<(PathBuf, String, Icon)> {
    let store = SettingsStore::global(cx);
    tiles_of(&store.read(cx).settings, places)
}

pub(in crate::workspace) type FavoriteGroupItems = (String, Vec<(PathBuf, String, Icon)>);

/// The user's named favorite groups with each folder resolved to its display name and icon.
pub(in crate::workspace) fn favorite_groups_resolved(
    places: &[Place],
    cx: &App,
) -> Vec<FavoriteGroupItems> {
    let Some(store) = SettingsStore::try_global(cx) else {
        return Vec::new();
    };
    let settings = &store.read(cx).settings;
    settings
        .favorite_groups
        .iter()
        .map(|group| {
            let items = group
                .folders
                .iter()
                .map(|path| favorite_entry(settings, places, path.clone()))
                .collect();
            (group.name.clone(), items)
        })
        .collect()
}

pub(in crate::workspace) fn favorite_entry(
    settings: &crate::settings::Settings,
    places: &[Place],
    path: PathBuf,
) -> (PathBuf, String, Icon) {
    // A name the user gave the favorite (#259) comes first.
    let label = settings
        .favorite_names
        .get(&crate::place_names::key(&path))
        .cloned()
        .unwrap_or_else(|| favorite_default(&settings.place_names, places, &path));
    let icon = match places.iter().find(|p| p.path == path) {
        Some(p) => place_icon(p.kind),
        // Neither a known folder nor a listed drive: drive roots (e.g. an unplugged USB
        // stick) get the drive icon, the rest a folder.
        None if path.parent().is_none() => Icon::Drive,
        None => Icon::Folder,
    };
    (path, label, icon)
}

/// [`favorite_tiles`] from the settings, for a caller that holds the places borrowed.
fn tiles_of(
    settings: &crate::settings::Settings,
    places: &[Place],
) -> Vec<(PathBuf, String, Icon)> {
    settings
        .tiles(places)
        .into_iter()
        .map(|path| favorite_entry(settings, places, path))
        .collect()
}

impl Workspace {
    /// Drops into a favorite folder, or inserts dragged folders at the row edges.
    pub(super) fn favorite_drop_place(
        path: &Path,
        ix: usize,
        ws: gpui::WeakEntity<Self>,
    ) -> DropPlace {
        DropPlace::folder(path, Role::Favorite, Self::tab_target(&ws))
            .vertical_edges()
            .item(pindrop::LIST, ix)
            .key(format!("fav-row-{ix}:{}", path.display()))
            .on_add(move |added, _, cx| {
                if let Added::Favorites { folders, at } = added {
                    let slot = pindrop::slot_at(ix, at);
                    let _ = ws.update(cx, |ws, cx| ws.pin_paths(&folders, slot, cx));
                }
            })
    }

    /// A place where dragged folders join the favorites at `slot` and nothing else is dropped
    /// (the Favorites heading, the "Add to favorites" slot, the tiles' gaps).
    pub(super) fn favorites_gap_place(
        slot: PinSlot,
        key: &str,
        ws: gpui::WeakEntity<Self>,
    ) -> DropPlace {
        let PinSlot::Row(ix) = slot else {
            unreachable!("favorite gap is in the sidebar list")
        };
        DropPlace::new(DropTarget::FavoritesGap, Self::tab_target(&ws))
            .key(key.to_owned())
            .item(pindrop::LIST, ix)
            .look(Look::Not)
            .on_add(move |added, _, cx| {
                if let Added::Favorites { folders, .. } = added {
                    let _ = ws.update(cx, |ws, cx| ws.pin_paths(&folders, slot, cx));
                }
            })
    }

    /// The Recycle Bin row as a place that takes file drags: recycled; at its edges, dragged
    /// folders join the favorites above it (`end`, the last slot of the list).
    pub(super) fn recycle_drop_place(end: usize, ws: gpui::WeakEntity<Self>) -> DropPlace {
        DropPlace::new(DropTarget::RecycleBin, Self::tab_target(&ws))
            .vertical_edges()
            .item(pindrop::LIST, end)
            .key("recycle-row")
            .on_add(move |added, _, cx| {
                if let Added::Favorites { folders, .. } = added {
                    let _ = ws.update(cx, |ws, cx| ws.pin_paths(&folders, PinSlot::Row(end), cx));
                }
            })
    }

    // --- Renaming favorites (#259) ---

    /// Starts renaming a favorite in its tile or row. The name is Iris's own and shows only for
    /// the favorite; the folder keeps its name everywhere else.
    pub(in crate::workspace) fn start_favorite_rename(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let places = Arc::clone(&self.active_view().read(cx).places);
        let settings = &SettingsStore::global(cx).read(cx).settings;
        // The edit box needs either the full sidebar or the favorite's Home card.
        if settings.sidebar_is_collapsed()
            && !self.sidebar.read(cx).peek.is_open()
            && !self.home_open()
        {
            return;
        }
        let on_tiles = settings.tiles(&places).iter().any(|p| p == path);
        let default = if on_tiles {
            favorite_default(&settings.place_names, &places, path)
        } else if settings.pinned.iter().any(|p| p == path) {
            display_name(path)
        } else {
            return;
        };
        let text = settings
            .favorite_name(path)
            .map_or_else(|| default.clone(), str::to_owned);
        let input = cx.new(|cx| {
            let mut input = TextInput::new("", cx);
            input.set_text(text, cx);
            input.select_all_text(cx);
            input
        });
        let focus = input.read(cx).focus_handle(cx);
        let subscriptions =
            [
                cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
                    match event {
                        InputEvent::Confirm => this.commit_favorite_rename(window, cx),
                        InputEvent::Cancel => this.cancel_favorite_rename(window, cx),
                        InputEvent::Changed => {}
                    }
                }),
                // Clicking elsewhere keeps what was typed, like renaming a file.
                cx.on_blur(&focus, window, |this, window, cx| {
                    this.commit_favorite_rename(window, cx);
                }),
            ];
        self.sidebar.update(cx, |s, _| {
            s.favorite_rename = Some(FavoriteRename {
                path: path.to_path_buf(),
                default,
                input,
                _subscriptions: subscriptions,
            });
        });
        window.focus(&focus, cx);
        cx.notify();
    }

    fn commit_favorite_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(rename) = self.sidebar.update(cx, |s, _| s.favorite_rename.take()) else {
            return;
        };
        let typed = rename.input.read(cx).committed_text();
        SettingsStore::global(cx).update(cx, |s, cx| {
            s.update(
                |st| st.rename_favorite(&rename.path, &typed, &rename.default),
                cx,
            );
        });
        self.focus_active(window, cx);
        cx.notify();
    }

    fn cancel_favorite_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .sidebar
            .update(cx, |s, _| s.favorite_rename.take().is_some())
        {
            self.focus_active(window, cx);
            cx.notify();
        }
    }
}
