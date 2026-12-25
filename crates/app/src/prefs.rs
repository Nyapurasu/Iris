//! List display preferences (Sort and view settings): short or full dates, visible columns, their
//! widths and their order, the width the preview pane was dragged to, and the column view's
//! column widths.
//!
//! App-wide like theme and accent: the values are stored here, and rows read them while drawing
//! (without `cx`), so tabs don't each keep a copy. Every change goes through a setter that takes
//! `cx` and bumps [`Revision`], which the views drawing columns or the preview follow
//! (`redraw::Stores::PREFS`): they redraw in every window, also while a column is dragged in
//! another.

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};

use gpui::{App, Global, Pixels, px};
use iris_core::format::DateTimeFormat;
use parking_lot::RwLock;

use crate::settings::Settings;
use crate::theme;

static FULL_DATES: AtomicBool = AtomicBool::new(false);
static DATE_FORMAT: AtomicU8 = AtomicU8::new(0);
static SHOW_MODIFIED: AtomicBool = AtomicBool::new(true);
static SHOW_CREATED: AtomicBool = AtomicBool::new(false);
static SHOW_TYPE: AtomicBool = AtomicBool::new(true);
static SHOW_SIZE: AtomicBool = AtomicBool::new(true);
static SHOW_EXTENSION: AtomicBool = AtomicBool::new(false);
static SHOW_ATTRIBUTES: AtomicBool = AtomicBool::new(false);
static SHOW_LINK_TARGET: AtomicBool = AtomicBool::new(false);
static SHOW_BITRATE: AtomicBool = AtomicBool::new(false);
static SINGLE_CLICK: AtomicBool = AtomicBool::new(false);
static POINT_TO_SELECT: AtomicBool = AtomicBool::new(true);
/// Dragged column widths (px, 0 = default), in [`Col`] order
static WIDTHS: [AtomicU32; Col::ALL.len()] = [const { AtomicU32::new(0) }; Col::ALL.len()];
/// Dragged preview pane width (px, 0 = automatic).
static PREVIEW_W: AtomicU32 = AtomicU32::new(0);
/// Dragged share of the preview pane's height for its content (thousandths, 0 = automatic).
static PREVIEW_SPLIT: AtomicU32 = AtomicU32::new(0);
/// Column view widths (px, 0 = default), in [`ViewColumn`] order.
static VIEW_COLUMN_W: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];
/// The columns after Name, left to right.
static ORDER: RwLock<[Col; Col::MOVABLE.len()]> = RwLock::new(Col::MOVABLE);

/// Changes whenever a preference here does. The views that draw from these follow it
/// (`redraw::Stores::PREFS`); the values stay in the statics above.
#[derive(Default)]
pub(crate) struct Revision(u64);

impl Global for Revision {}

/// Tells the views drawing from these preferences that one changed.
fn note_change(cx: &mut App) {
    let next = cx
        .try_global::<Revision>()
        .map_or(1, |r| r.0.wrapping_add(1));
    cx.set_global(Revision(next));
}

/// Columns in Details view.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Col {
    /// The name column, always first. Its width covers the checkbox, the tree indent and the icon
    /// too; until the user sizes it, it follows the pane (see `explorer_layout::columns`).
    Name,
    Modified,
    Created,
    Type,
    Size,
    /// The extension alone ("jpg"), for when Type names it in words.
    Extension,
    /// R/H/S/A letters.
    Attributes,
    /// Where a symlink or junction points.
    LinkTarget,
    Bitrate,
    /// The folder a search hit is in. Only search results have it: it isn't toggled or moved,
    /// but it is sized like the others.
    Location,
}

impl Col {
    pub(crate) const ALL: [Self; 10] = [
        Self::Name,
        Self::Modified,
        Self::Created,
        Self::Type,
        Self::Size,
        Self::Extension,
        Self::Attributes,
        Self::LinkTarget,
        Self::Bitrate,
        Self::Location,
    ];

    /// The columns after Name in their default order. Size comes last, where it has always been;
    /// the newer ones sit between Type and Size.
    pub(crate) const MOVABLE: [Self; 8] = [
        Self::Modified,
        Self::Created,
        Self::Type,
        Self::Extension,
        Self::Attributes,
        Self::LinkTarget,
        Self::Bitrate,
        Self::Size,
    ];

    fn slot(self) -> &'static AtomicU32 {
        &WIDTHS[self as usize]
    }

    /// Key in `settings.json` (`column_order`).
    pub(crate) const fn key(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Modified => "modified",
            Self::Created => "created",
            Self::Type => "type",
            Self::Size => "size",
            Self::Extension => "extension",
            Self::Attributes => "attributes",
            Self::LinkTarget => "link_target",
            Self::Bitrate => "bitrate",
            Self::Location => "location",
        }
    }

    pub(crate) fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.key() == key)
    }

    /// Header label.
    pub(crate) fn label(self) -> std::borrow::Cow<'static, str> {
        use rust_i18n::t;
        match self {
            Self::Name => t!("col.name"),
            Self::Modified => t!("col.modified"),
            Self::Created => t!("col.created"),
            Self::Type => t!("col.type"),
            Self::Size => t!("col.size"),
            Self::Extension => t!("col.extension"),
            Self::Attributes => t!("col.attributes"),
            Self::LinkTarget => t!("col.link_target"),
            Self::Bitrate => t!("preview.bitrate"),
            Self::Location => t!("col.location"),
        }
    }

    /// The sort order this column's header picks; `None` for Link target (its values are read in
    /// the background, so there's nothing to sort the listing by yet).
    pub(crate) const fn sort_column(self) -> Option<iris_core::SortColumn> {
        use iris_core::SortColumn as S;
        Some(match self {
            Self::Name => S::Name,
            Self::Modified => S::Modified,
            Self::Created => S::Created,
            Self::Type => S::Type,
            Self::Size => S::Size,
            Self::Extension => S::Extension,
            Self::Attributes => S::Attributes,
            Self::LinkTarget | Self::Bitrate | Self::Location => return None,
        })
    }

    /// Whether the column is switched on (Settings or the header menu). Name always is.
    pub(crate) fn shown(self) -> bool {
        match self {
            Self::Name => true,
            Self::Modified => show_modified(),
            Self::Created => show_created(),
            Self::Type => show_type(),
            Self::Size => show_size(),
            Self::Extension => SHOW_EXTENSION.load(Ordering::Relaxed),
            Self::Attributes => SHOW_ATTRIBUTES.load(Ordering::Relaxed),
            Self::LinkTarget => SHOW_LINK_TARGET.load(Ordering::Relaxed),
            Self::Bitrate => SHOW_BITRATE.load(Ordering::Relaxed),
            Self::Location => false,
        }
    }

    /// Whether `settings` switch the column on (what [`Self::shown`] reads once applied).
    pub(crate) const fn enabled_in(self, settings: &Settings) -> bool {
        match self {
            Self::Name => true,
            Self::Modified => settings.show_modified,
            Self::Created => settings.show_created,
            Self::Type => settings.show_type,
            Self::Size => settings.show_size,
            Self::Extension => settings.show_extension,
            Self::Attributes => settings.show_attributes,
            Self::LinkTarget => settings.show_link_target,
            Self::Bitrate => settings.show_bitrate,
            Self::Location => false,
        }
    }

    /// The setting behind [`Self::shown`]; `None` for Name, which can't be hidden.
    pub(crate) const fn setting(self, settings: &mut Settings) -> Option<&mut bool> {
        Some(match self {
            Self::Name | Self::Location => return None,
            Self::Modified => &mut settings.show_modified,
            Self::Created => &mut settings.show_created,
            Self::Type => &mut settings.show_type,
            Self::Size => &mut settings.show_size,
            Self::Extension => &mut settings.show_extension,
            Self::Attributes => &mut settings.show_attributes,
            Self::LinkTarget => &mut settings.show_link_target,
            Self::Bitrate => &mut settings.show_bitrate,
        })
    }

    fn default_width(self) -> Pixels {
        match self {
            Self::Name => theme::col_name_max(),
            // Allow room for a full date and time, including the optional UTC offset.
            Self::Modified | Self::Created => match date_format() {
                DateTimeFormat::Short => theme::col_modified(),
                DateTimeFormat::WindowsLong | DateTimeFormat::IsoOffset => px(216.),
                DateTimeFormat::IsoUtc => px(188.),
                _ => px(180.),
            },
            Self::Type => theme::col_type(),
            Self::Size | Self::Bitrate => theme::col_size(),
            Self::Extension => theme::col_extension(),
            Self::Attributes => theme::col_attributes(),
            Self::LinkTarget => theme::col_link_target(),
            Self::Location => theme::col_location(),
        }
    }

    /// Allowed width range
    pub(crate) fn clamp(self, width: Pixels) -> Pixels {
        let (min, max) = match self {
            Self::Name => (160., 1600.),
            Self::Location => (56., 800.),
            _ => (56., 480.),
        };
        width.clamp(px(min), px(max))
    }
}

/// Column width (dragged value or default; Name's real default depends on the pane, see
/// [`user_width`]).
pub(crate) fn width(col: Col) -> Pixels {
    user_width(col).unwrap_or_else(|| col.default_width())
}

/// The width the user gave `col` (`None`: its default). Name has no fixed default, so layout
/// reads it from here.
pub(crate) fn user_width(col: Col) -> Option<Pixels> {
    match col.slot().load(Ordering::Relaxed) {
        0 => None,
        w => Some(px(w as f32)),
    }
}

/// Set a width while dragging (`None` resets); the lists in every window redraw on change. Saving
/// is up to the caller (on release).
pub(crate) fn set_width(col: Col, width: Option<Pixels>, cx: &mut App) {
    let value = width.map_or(0, |w| f32::from(col.clamp(w)).round() as u32);
    if col.slot().swap(value, Ordering::Relaxed) != value {
        note_change(cx);
    }
}

/// Current width for saving (`None` if never dragged).
pub(crate) fn stored_width(col: Col) -> Option<u16> {
    u16::try_from(col.slot().load(Ordering::Relaxed))
        .ok()
        .filter(|&w| w != 0)
}

/// Width the preview pane was dragged to (`None`: automatic, follows the window).
pub(crate) fn preview_width() -> Option<Pixels> {
    match PREVIEW_W.load(Ordering::Relaxed) {
        0 => None,
        w => Some(px(w as f32)),
    }
}

/// Set the preview pane width while dragging (`None` goes back to automatic); every window redraws
/// it on change. The caller clamps it and saves it on release.
pub(crate) fn set_preview_width(width: Option<Pixels>, cx: &mut App) {
    let value = width.map_or(0, |w| f32::from(w).round().max(1.) as u32);
    if PREVIEW_W.swap(value, Ordering::Relaxed) != value {
        note_change(cx);
    }
}

/// Smallest and largest share (thousandths) of the preview pane's height the content may take
/// when dragged: the name and details below keep room, and the content stays big enough to drag
/// back.
pub(crate) const PREVIEW_SPLIT_RANGE: (u32, u32) = (150, 800);

/// Share of the preview pane's height the preview content takes (`None`: automatic).
pub(crate) fn preview_split() -> Option<f32> {
    match PREVIEW_SPLIT.load(Ordering::Relaxed) {
        0 => None,
        v => Some(v as f32 / 1000.),
    }
}

/// Sets the share (0 to 1) while dragging, kept within [`PREVIEW_SPLIT_RANGE`] (`None` goes back
/// to automatic); every window redraws it on change. Saved on release by the caller.
pub(crate) fn set_preview_split(share: Option<f32>, cx: &mut App) {
    let value = share.map_or(0, |s| {
        ((s * 1000.).round().max(0.) as u32).clamp(PREVIEW_SPLIT_RANGE.0, PREVIEW_SPLIT_RANGE.1)
    });
    if PREVIEW_SPLIT.swap(value, Ordering::Relaxed) != value {
        note_change(cx);
    }
}

/// Current share for saving (`None` if automatic).
pub(crate) fn stored_preview_split() -> Option<u16> {
    u16::try_from(PREVIEW_SPLIT.load(Ordering::Relaxed))
        .ok()
        .filter(|&v| v != 0)
}

/// Current preview pane width for saving (`None` if automatic).
pub(crate) fn stored_preview_width() -> Option<u16> {
    u16::try_from(PREVIEW_W.load(Ordering::Relaxed))
        .ok()
        .filter(|&w| w != 0)
}

/// The column view's resizable columns (the third one, the preview, takes what they leave).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ViewColumn {
    Parent,
    Current,
}

/// Width the user gave a column view column (`None`: its default).
pub(crate) fn view_column_width(col: ViewColumn) -> Option<Pixels> {
    match VIEW_COLUMN_W[col as usize].load(Ordering::Relaxed) {
        0 => None,
        w => Some(px(w as f32)),
    }
}

/// Set a column view width while dragging or fitting (the caller clamps it); every window redraws
/// it on change. Saving is up to the caller.
pub(crate) fn set_view_column_width(col: ViewColumn, width: Option<Pixels>, cx: &mut App) {
    let value = width.map_or(0, |w| f32::from(w).round().max(1.) as u32);
    if VIEW_COLUMN_W[col as usize].swap(value, Ordering::Relaxed) != value {
        note_change(cx);
    }
}

/// Current column view widths for saving.
pub(crate) fn stored_view_column_widths() -> crate::settings::ColumnViewWidths {
    let get = |col: ViewColumn| {
        u16::try_from(VIEW_COLUMN_W[col as usize].load(Ordering::Relaxed))
            .ok()
            .filter(|&w| w != 0)
    };
    crate::settings::ColumnViewWidths {
        parent: get(ViewColumn::Parent),
        current: get(ViewColumn::Current),
        other: serde_json::Map::new(),
    }
}

/// The columns after Name, left to right (shown or not).
pub(crate) fn order() -> [Col; Col::MOVABLE.len()] {
    *ORDER.read()
}

/// Reads `column_order` from settings: known keys in their saved order, then any column the list
/// doesn't mention at its default place (right after the default neighbor that precedes it).
pub(crate) fn parse_order(keys: &[String]) -> [Col; Col::MOVABLE.len()] {
    let mut order: Vec<Col> = Vec::with_capacity(Col::MOVABLE.len());
    for col in keys.iter().filter_map(|k| Col::from_key(k)) {
        if Col::MOVABLE.contains(&col) && !order.contains(&col) {
            order.push(col);
        }
    }
    for (ix, col) in Col::MOVABLE.into_iter().enumerate() {
        if order.contains(&col) {
            continue;
        }
        let after = Col::MOVABLE[..ix]
            .iter()
            .rev()
            .find_map(|prev| order.iter().position(|c| c == prev));
        order.insert(after.map_or(0, |at| at + 1), col);
    }
    let mut out = Col::MOVABLE;
    out.copy_from_slice(&order);
    out
}

/// `order` with `moved` placed where `target` is: before it when moving left, after it when moving
/// right (what dragging a header onto another does). `target` Name means the first place.
pub(crate) fn reordered(
    order: [Col; Col::MOVABLE.len()],
    moved: Col,
    target: Col,
) -> [Col; Col::MOVABLE.len()] {
    let Some(from) = order.iter().position(|c| *c == moved) else {
        return order;
    };
    let to = if target == Col::Name {
        0
    } else {
        match order.iter().position(|c| *c == target) {
            Some(to) => to,
            None => return order,
        }
    };
    let mut list = order.to_vec();
    let col = list.remove(from);
    list.insert(to, col);
    let mut out = order;
    out.copy_from_slice(&list);
    out
}

/// Settings value for `order`.
pub(crate) fn order_keys(order: &[Col]) -> Vec<String> {
    order.iter().map(|c| c.key().to_owned()).collect()
}

/// Apply settings; the views drawing from them redraw on change.
pub(crate) fn apply(settings: &Settings, cx: &mut App) {
    let mut changed = false;
    let effective_date = settings.effective_date_format();
    changed |=
        DATE_FORMAT.swap(effective_date.to_u8(), Ordering::Relaxed) != effective_date.to_u8();
    for (slot, value) in [
        (&FULL_DATES, !effective_date.is_short()),
        (&SHOW_MODIFIED, settings.show_modified),
        (&SHOW_CREATED, settings.show_created),
        (&SHOW_TYPE, settings.show_type),
        (&SHOW_SIZE, settings.show_size),
        (&SHOW_EXTENSION, settings.show_extension),
        (&SHOW_ATTRIBUTES, settings.show_attributes),
        (&SHOW_LINK_TARGET, settings.show_link_target),
        (&SHOW_BITRATE, settings.show_bitrate),
    ] {
        changed |= slot.swap(value, Ordering::Relaxed) != value;
    }
    SINGLE_CLICK.store(settings.single_click, Ordering::Relaxed);
    POINT_TO_SELECT.store(settings.point_to_select, Ordering::Relaxed);
    crate::platform::sys::set_fast_recycle(settings.fast_recycle);
    crate::platform::sys::set_fast_copy(settings.fast_copy);
    crate::home::apply_recent_exclusions(&settings.recent_exclusions);
    for col in Col::ALL {
        let value = settings.column_widths.get(col).map_or(0, u32::from);
        changed |= col.slot().swap(value, Ordering::Relaxed) != value;
    }
    let preview = settings.preview_width.map_or(0, u32::from);
    changed |= PREVIEW_W.swap(preview, Ordering::Relaxed) != preview;
    // Clamped like a drag: a hand-edited value can't hide the name and details or the content.
    let split = settings.preview_split.map_or(0, |v| {
        u32::from(v).clamp(PREVIEW_SPLIT_RANGE.0, PREVIEW_SPLIT_RANGE.1)
    });
    changed |= PREVIEW_SPLIT.swap(split, Ordering::Relaxed) != split;
    let view_columns = &settings.column_view_widths;
    for (col, width) in [
        (ViewColumn::Parent, view_columns.parent),
        (ViewColumn::Current, view_columns.current),
    ] {
        let value = width.map_or(0, u32::from);
        changed |= VIEW_COLUMN_W[col as usize].swap(value, Ordering::Relaxed) != value;
    }
    let order = parse_order(&settings.column_order);
    if *ORDER.read() != order {
        *ORDER.write() = order;
        changed = true;
    }
    // Size units are set in core, where the formatting lives.
    changed |= iris_core::format::set_size_format(settings.effective_size_format());
    let mut next_colors: std::collections::HashMap<String, u32> = std::collections::HashMap::new();
    for group in &settings.favorite_groups {
        let Some(rgb) = group.parsed_color() else {
            continue;
        };
        for path in &group.folders {
            next_colors.insert(crate::place_names::key(path), rgb);
        }
    }
    if *FAVORITE_ICONS.read() != settings.favorite_icons {
        FAVORITE_ICONS.write().clone_from(&settings.favorite_icons);
        changed = true;
    }
    if *FAVORITE_COLORS.read() != next_colors {
        *FAVORITE_COLORS.write() = next_colors;
        changed = true;
    }
    if changed {
        // Dates and size units show in more views than the ones following these preferences
        // (Home's drives, Properties): every window repaints in full, as for a new theme
        // (`Workspace::sync_look`).
        theme::touch();
        note_change(cx);
    }
}

/// Formats a sample of a file-list timestamp using the PC's regional settings.
pub(crate) fn date_example(format: DateTimeFormat, time: std::time::SystemTime) -> String {
    use crate::shell::Shell as _;
    crate::platform::SystemShell.format_time_with(time, format)
}

static FAVORITE_ICONS: std::sync::LazyLock<
    parking_lot::RwLock<std::collections::BTreeMap<String, u8>>,
> = std::sync::LazyLock::new(Default::default);
pub(crate) const FAVORITE_GLYPHS: [crate::assets::Icon; 6] = {
    use crate::assets::Icon;
    [
        Icon::StarFilled,
        Icon::Camera,
        Icon::KfMusic,
        Icon::Terminal,
        Icon::FtCode,
        Icon::Link,
    ]
};
pub(crate) fn favorite_icon(path: &std::path::Path) -> Option<crate::assets::Icon> {
    let icons = FAVORITE_ICONS.read();
    if icons.is_empty() {
        return None;
    }
    FAVORITE_GLYPHS
        .get(usize::from(*icons.get(&crate::place_names::key(path))?))
        .copied()
}

/// Normalized path -> Iris-only custom favorite folder color (`0xRRGGBB`).
static FAVORITE_COLORS: std::sync::LazyLock<
    parking_lot::RwLock<std::collections::HashMap<String, u32>>,
> = std::sync::LazyLock::new(Default::default);

/// Active date/time display format.
pub(crate) fn date_format() -> DateTimeFormat {
    DateTimeFormat::from_u8(DATE_FORMAT.load(Ordering::Relaxed))
}

/// Custom Iris-only folder color for `path`, if configured by the user (`0xRRGGBB`).
pub(crate) fn favorite_color(path: &std::path::Path) -> Option<u32> {
    let map = FAVORITE_COLORS.read();
    if map.is_empty() {
        return None;
    }
    map.get(&crate::place_names::key(path)).copied()
}

pub(crate) fn show_modified() -> bool {
    SHOW_MODIFIED.load(Ordering::Relaxed)
}

pub(crate) fn show_created() -> bool {
    SHOW_CREATED.load(Ordering::Relaxed)
}

pub(crate) fn show_type() -> bool {
    SHOW_TYPE.load(Ordering::Relaxed)
}

pub(crate) fn show_size() -> bool {
    SHOW_SIZE.load(Ordering::Relaxed)
}

/// Open on single click (on release; select with Ctrl/Shift click, marquee or keyboard).
pub(crate) fn single_click() -> bool {
    SINGLE_CLICK.load(Ordering::Relaxed)
}

/// Single-click mode selects the item the pointer rests on (#46).
pub(crate) fn point_to_select() -> bool {
    single_click() && POINT_TO_SELECT.load(Ordering::Relaxed)
}

/// Modified column width: dragged value or default (full date-times are longer).
pub(crate) fn modified_width() -> Pixels {
    width(Col::Modified)
}

pub(crate) fn size_width() -> Pixels {
    width(Col::Size)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(cols: &[&str]) -> Vec<String> {
        cols.iter().map(|&k| k.to_owned()).collect()
    }

    /// Saved orders load as saved; unknown keys, Name and repeats are dropped, and columns the file
    /// doesn't know yet appear at their default place.
    #[test]
    fn column_order_loads_leniently() {
        assert_eq!(parse_order(&[]), Col::MOVABLE);
        let order = parse_order(&keys(&[
            "size", "type", "name", "hologram", "type", "modified",
        ]));
        assert_eq!(
            order,
            [
                Col::Size,
                Col::Type,
                Col::Extension,
                Col::Attributes,
                Col::LinkTarget,
                Col::Bitrate,
                Col::Modified,
                Col::Created,
            ]
        );
        let all = order_keys(&order);
        assert_eq!(parse_order(&all), order, "round trip");
    }

    /// Dragging right lands after the target, dragging left before it, onto Name goes first.
    #[test]
    fn reordering_moves_one_column() {
        let start = Col::MOVABLE;
        let right = reordered(start, Col::Modified, Col::Type);
        assert_eq!(&right[..3], &[Col::Created, Col::Type, Col::Modified]);
        let left = reordered(start, Col::Size, Col::Created);
        assert_eq!(&left[..3], &[Col::Modified, Col::Size, Col::Created]);
        let first = reordered(start, Col::LinkTarget, Col::Name);
        assert_eq!(first[0], Col::LinkTarget);
        assert_eq!(reordered(start, Col::Type, Col::Type), start);
    }
}
