//! User settings: pins, favorite tiles, recent folders, tab layout, density, and the Settings page toggles.
//!
//! Stored in `%APPDATA%\Iris\settings.json`, never the registry. Reads and writes happen on background
//! threads. Startup renders with defaults and updates once the file is read. Writes are debounced to
//! coalesce bursts, and go to a temp file that is then renamed so a crash cannot leave a broken file.
//!
//! One app-wide copy (`Global`) shared by all windows.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gpui::{App, AppContext, Context, Entity, Global, Subscription, Task};
use iris_core::sort::{SortColumn, SortSpec};
use serde::{Deserialize, Serialize};

use crate::explorer::ViewMode;

/// Debounce for coalescing consecutive changes into one write.
const SAVE_DELAY: Duration = Duration::from_millis(500);
/// How long startup waits for the settings file (read in the background, usually 1-2 ms). If it arrives
/// in time the first window opens with the saved size, tabs and language; otherwise defaults are used
/// and the file is applied when it arrives (e.g. %APPDATA% on a slow network).
const STARTUP_WAIT: Duration = Duration::from_millis(60);
/// Most windows a restored session opens: each takes a moment to open, and many at once would
/// keep a second `iris.exe` waiting.
pub(crate) const RESTORED_WINDOWS_MAX: usize = 20;
/// Number of recent folders to remember.
pub(crate) const RECENT_MAX: usize = 50;
/// Max favorite tiles; further pins go to the list below.
pub(crate) const FAVORITES_MAX: usize = 12;

/// Where a pin ended up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PinPlace {
    Tiles,
    /// Tiles were full, so it went to the list below.
    List,
    /// Already pinned; nothing changed.
    Already,
}

/// Drop target for a dragged pin: an index in the tiles or the list (past the end means last).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PinSlot {
    Tile(usize),
    List(usize),
    Row(usize),
}

/// A sidebar section. Favorites, This PC and Network collapse to their heading; Home (its row)
/// never collapses, nor do the tabs. Home, Favorites, the Shelf, This PC and Network can be hidden
/// (#323); the tiles belong to Favorites. The Shelf hides but doesn't collapse here: its own row
/// opens and closes its items.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SidebarSection {
    Home,
    Favorites,
    ThisPc,
    Network,
    /// Added in 0.11; 0.10 skips the name (`known_sections`) and shows the Shelf.
    Shelf,
}

/// Reads the collapsed sections, skipping names this version doesn't know (a section added later):
/// one unknown name must not fail the whole file, which would fall back to the defaults.
fn known_sections<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<SidebarSection>, D::Error> {
    let raw = Vec::<serde_json::Value>::deserialize(deserializer)?;
    let mut out: Vec<SidebarSection> = Vec::new();
    for section in raw
        .into_iter()
        .filter_map(|v| serde_json::from_value(v).ok())
    {
        if !out.contains(&section) {
            out.push(section);
        }
    }
    Ok(out)
}

/// Reads a setting a later version may add values to (an enum): a value this version doesn't
/// know falls back to the type's default, which is the field's default in [`Settings::default`],
/// with a warning naming `field`. Without this one such value failed the whole file, the defaults
/// were used, and the next change saved them over the user's settings (a later version's file
/// after going back through the update channel, or its backup imported).
fn lenient_field<'de, D, T>(deserializer: D, field: &str) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned + Default,
{
    let raw = serde_json::Value::deserialize(deserializer)?;
    Ok(T::deserialize(&raw).unwrap_or_else(|err| {
        log::warn!(
            "settings: {field} is {raw}, which this version doesn't know; using the default ({err})"
        );
        T::default()
    }))
}

/// [`lenient_field`] for each enum-typed field (`deserialize_with = "lenient::<field>"`), so its
/// warning names the field: serde doesn't tell a `deserialize_with` function which field it reads.
mod lenient {
    macro_rules! fields {
        ($($field:ident),* $(,)?) => {$(
            pub(super) fn $field<'de, D, T>(deserializer: D) -> Result<T, D::Error>
            where
                D: serde::Deserializer<'de>,
                T: serde::de::DeserializeOwned + Default,
            {
                super::lenient_field(deserializer, stringify!($field))
            }
        )*};
    }

    fields!(
        tab_layout,
        new_tab,
        last_tab,
        density,
        search_default,
        theme,
        dark_shade,
        accent,
        tint,
        material,
        start_location,
        sort_by,
        folders,
        default_view,
        nav_scope,
        language,
        update_channel_choice,
        page,
        drag_default,
    );
}

/// 0.10 fails to parse a settings file whose `material` it doesn't know and then uses every
/// default. So the file never holds `acrylic` there: it is written as `"material": "mica"` plus
/// `"backdrop": "acrylic"`, which 0.10 ignores.
const BACKDROP_KEY: &str = "backdrop";
const BACKDROP_ACRYLIC: &str = "acrylic";

/// Keys that are not fields but are read or written by code of their own, so they are never kept
/// in [`Settings::other`] and written back: `backdrop` is written by [`downgrade_material`] only
/// for Acrylic, and a kept one would bring Acrylic back after it was turned off (or be written
/// twice); the old switches the migrations read are dropped on the next save, as before; the
/// export marker belongs in backups only.
const HANDLED_KEYS: [&str; 8] = [
    BACKDROP_KEY,
    OLD_TAB_SWITCH,
    OLD_THIS_PC_COLLAPSED,
    // Read by `legacy_tools::migrate` (Windows only).
    "use_teracopy",
    "space_quicklook",
    EXPORT_MARK,
    LEGACY_EXPORT_MARK,
    "show_file_actions",
];

/// The keys kept unread ([`Settings::other`]), without the [`HANDLED_KEYS`]: migrations read those
/// from the raw file, or this version writes them itself, so keeping them would write them twice
/// or bring an old switch back. Dropped while parsing, so every way of reading settings (the file,
/// a backup, a plain `serde_json` read) leaves them out.
fn unhandled_keys<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<serde_json::Map<String, serde_json::Value>, D::Error> {
    let mut keys = serde_json::Map::deserialize(deserializer)?;
    keys.retain(|key, _| !HANDLED_KEYS.contains(&key.as_str()));
    Ok(keys)
}

/// Rewrites a serialized settings object so 0.10 can read it (see [`BACKDROP_KEY`]).
fn downgrade_material(value: &mut serde_json::Value) {
    let Some(object) = value.as_object_mut() else {
        return;
    };
    if object.get("material").and_then(serde_json::Value::as_str) == Some("acrylic") {
        object.insert("material".into(), "mica".into());
        object.insert(BACKDROP_KEY.into(), BACKDROP_ACRYLIC.into());
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TabLayout {
    /// Tabs in the sidebar (Arc).
    Vertical,
    /// Tabs on top (browsers, Windows 11 Explorer).
    #[default]
    Horizontal,
}

/// What Ctrl+T and the New tab buttons do (#90).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum NewTabAction {
    Folder,
    /// The "Go to folder" box.
    #[default]
    GoToFolder,
    /// A new tab with Home.
    Home,
    /// A new tab on the current folder, as in File Explorer.
    CurrentFolder,
}

/// What closing the last tab does (#253, #255).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LastTabAction {
    /// The window closes, as in File Explorer and browsers (#98).
    #[default]
    CloseWindow,
    /// The tab stays and shows Home.
    Home,
}

/// Dark, light, or follow the system.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

/// Accent color for selection, focus and buttons. Persisted names include `iris_purple`,
/// `windows` for the system accent and `#rrggbb` for a custom color.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub(crate) enum Accent {
    #[default]
    IrisPurple,
    Windows,
    /// 0xRRGGBB
    Color(u32),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SwipeSensitivity {
    Low,
    #[default]
    Medium,
    High,
}

impl SwipeSensitivity {
    pub(crate) const fn distance(self) -> f32 {
        match self {
            Self::Low => 128.,
            Self::Medium => 96.,
            Self::High => 68.,
        }
    }
}

impl Accent {
    /// Parses `#rrggbb`, `rrggbb` or `#rgb`, case-insensitive.
    pub(crate) fn parse_hex(text: &str) -> Option<u32> {
        let digits = text.trim().trim_start_matches('#');
        if !digits.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let value = u32::from_str_radix(digits, 16).ok()?;
        match digits.len() {
            6 => Some(value),
            3 => {
                let (r, g, b) = ((value >> 8) & 0xf, (value >> 4) & 0xf, value & 0xf);
                Some(((r * 17) << 16) | ((g * 17) << 8) | (b * 17))
            }
            _ => None,
        }
    }

    pub(crate) fn hex(color: u32) -> String {
        format!("#{:06X}", color & 0x00ff_ffff)
    }
}

impl From<String> for Accent {
    fn from(text: String) -> Self {
        match text.trim().to_ascii_lowercase().as_str() {
            "windows" => Self::Windows,

            "iris_purple" | "iris" | "iris_blue" | "arke" | "orange" => Self::IrisPurple,
            other => match Self::parse_hex(other) {
                None | Some(0x00c2_410c | 0x0000_67c0) => Self::IrisPurple,
                Some(color) => Self::Color(color),
            },
        }
    }
}

impl From<Accent> for String {
    fn from(accent: Accent) -> Self {
        match accent {
            Accent::IrisPurple => "iris_purple".into(),
            Accent::Windows => "windows".into(),
            Accent::Color(color) => Accent::hex(color).to_ascii_lowercase(),
        }
    }
}

/// Tint applied to the frame (sidebar, top bar). Stored as a string: `"none"` (neutral gray),
/// `"accent"` (follow accent), `"paper"` (the file list's color, #576) or `"#rrggbb"`. A version
/// that doesn't know a value reads it as `"none"`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub(crate) enum Tint {
    #[default]
    None,
    Accent,
    /// The paper's color, as the file list: its white in the light theme, its dark in the dark
    /// one (#576).
    Paper,
    Color(u32),
}

impl From<String> for Tint {
    fn from(text: String) -> Self {
        match text.trim().to_ascii_lowercase().as_str() {
            "accent" => Self::Accent,
            "paper" => Self::Paper,
            other => Accent::parse_hex(other).map_or(Self::None, Self::Color),
        }
    }
}

impl From<Tint> for String {
    fn from(tint: Tint) -> Self {
        match tint {
            Tint::None => "none".into(),
            Tint::Accent => "accent".into(),
            Tint::Paper => "paper".into(),
            Tint::Color(color) => Accent::hex(color).to_ascii_lowercase(),
        }
    }
}

/// Background of the dark theme: near-black (since 0.5), the gray of Iris 0.4 and earlier, or pure
/// black for OLED screens (#2402).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum DarkShade {
    #[default]
    Black,
    Gray,
    Pure,
}

/// Window background material. Mica, Mica Alt and Acrylic need Windows 11; everything else is
/// solid.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Material {
    #[default]
    Mica,
    MicaAlt,
    /// The desktop and the windows behind, blurred (`DWMSBT_TRANSIENTWINDOW`).
    Acrylic,
    Solid,
}

/// Where a new window opens when no path is given.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum StartLocation {
    Folder,
    /// User profile folder.
    Home,
    /// The last folder visited.
    LastFolder,
    /// Every window open when Iris last quit, with all its tabs and splits, like a browser. If a
    /// window is already open, new windows open Home.
    LastSession,
    /// Home page (recent files, drives, network locations).
    #[default]
    HomePage,
}

/// Only committed search criteria are saved, never the rows or index contents.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct SessionSearch {
    pub(crate) query: String,
    pub(crate) scope: crate::explorer::scope::Scope,
    pub(crate) sort: Option<iris_core::SearchSort>,
}

/// Only the inactive locations are persisted here. The live one is in SessionTab.panes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct SideGroup {
    pub(crate) before: Vec<PathBuf>,
    pub(crate) after: Vec<PathBuf>,
}
impl SideGroup {
    pub(crate) fn empty(&self) -> bool {
        self.before.is_empty() && self.after.is_empty()
    }
}

/// A saved tab: the folder of each of its one or two panes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct SessionTab {
    /// Explicitly opened workspace. Its live pane paths are stored on this outer tab.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) workspace: Option<std::sync::Arc<crate::saved_workspaces::SavedWorkspace>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) groups: Vec<SideGroup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) searches: Vec<Option<SessionSearch>>,
    pub(crate) panes: Vec<PathBuf>,
    #[serde(default)]
    pub(crate) active_pane: usize,
    #[serde(default = "half")]
    pub(crate) ratio: f32,
    /// Pinned tabs stay at the top of the list and are spared by "Close other tabs".
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) pinned: bool,
    /// Dual pane: browsing in one side repeats in the other.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) synced: bool,
    /// Home was shown over this tab's folder, so it comes back on Home (#98).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) home: bool,
    /// Settings or the Recycle Bin was this tab's page, so the tab comes back as that page (#598).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::page"
    )]
    pub(crate) page: Option<SessionPage>,
    /// Keys this version doesn't know, such as a later version's: kept and written back as they
    /// were, as [`Settings::other`] is.
    #[serde(flatten)]
    pub(crate) other: serde_json::Map<String, serde_json::Value>,
}

impl SessionTab {
    pub(crate) fn same_pin(&self, other: &Self) -> bool {
        match (&self.workspace, &other.workspace) {
            (Some(a), Some(b)) => a.name == b.name,
            (None, None) if self.page.is_some() || other.page.is_some() => self.page == other.page,
            (None, None) => {
                self.home == other.home
                    && self.panes == other.panes
                    && self.groups == other.groups
                    && self.searches == other.searches
            }
            _ => false,
        }
    }
}

/// A page other than Home that a saved tab was showing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SessionPage {
    /// Read from older sessions, where Settings was a separate tab.
    Settings,
    Recycle,
}

const fn half() -> f32 {
    0.5
}

/// The tabs of one window.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Session {
    pub(crate) tabs: Vec<SessionTab>,
    pub(crate) active: usize,
    /// The saved workspace the window showed (#269), so its name comes back with the tabs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) workspace: Option<SessionWorkspace>,
    /// Keys this version doesn't know, such as a later version's: kept and written back as they
    /// were, as [`Settings::other`] is. In a [`SessionWindow`] these are the window's own unknown
    /// keys too, since the session is flattened into it.
    #[serde(flatten)]
    pub(crate) other: serde_json::Map<String, serde_json::Value>,
}

/// The saved workspace a window showed: its name and which of the session's tabs came from it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct SessionWorkspace {
    pub(crate) name: String,
    /// Indices into [`Session::tabs`].
    pub(crate) tabs: Vec<usize>,
    /// Keys this version doesn't know, such as a later version's: kept and written back as they
    /// were, as [`Settings::other`] is.
    #[serde(flatten)]
    pub(crate) other: serde_json::Map<String, serde_json::Value>,
}

/// One window of the last session: its tabs and where it was.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct SessionWindow {
    /// Holds the window's unknown keys too ([`Session::other`]): a flattened map takes every key
    /// the fields don't, so a second one here would get the session's keys over again.
    #[serde(flatten)]
    pub(crate) session: Session,
    pub(crate) place: Option<WindowPlace>,
    /// Its place in the taskbar, which is the order the windows opened in; the list itself goes by
    /// last use. Older files have none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) taskbar: Option<u32>,
}

impl SessionWindow {
    /// The folder its first tab opens on; `None` for a window with nothing to restore.
    pub(crate) fn first_folder(&self) -> Option<&PathBuf> {
        let tabs = &self.session.tabs;
        tabs.iter()
            .filter(|tab| tab.page != Some(SessionPage::Settings))
            .find_map(|tab| tab.panes.first())
            .or_else(|| tabs.iter().find_map(|tab| tab.panes.first()))
    }

    /// The indices of `windows` (the session's, the one used last first) in the order they had
    /// in the taskbar (#1730). Those saved by older versions keep the order of the list.
    pub(crate) fn taskbar_order(windows: &[Self]) -> Vec<usize> {
        let mut order: Vec<usize> = (0..windows.len()).collect();
        order.sort_by_key(|&ix| windows[ix].taskbar.unwrap_or(u32::MAX));
        order
    }

    /// The index of the first of `windows` in the taskbar; 0 when there are none.
    pub(crate) fn first_in_taskbar(windows: &[Self]) -> usize {
        Self::taskbar_order(windows).first().copied().unwrap_or(0)
    }

    /// Takes the unknown keys of the saved windows these were restored from. A window is matched
    /// to the first saved one not yet taken that shares a tab with it (the same folders), and then
    /// keeps its session's keys ([`Session::keep_unknown_keys_of`]) and its place's.
    pub(crate) fn keep_unknown_keys_of(windows: &mut [Self], saved: &[Self]) {
        let mut taken = vec![false; saved.len()];
        for window in windows {
            let shares_a_tab = |old: &Self| {
                window
                    .session
                    .tabs
                    .iter()
                    .any(|tab| old.session.tabs.iter().any(|t| t.panes == tab.panes))
            };
            let Some(ix) = (0..saved.len()).find(|&ix| !taken[ix] && shares_a_tab(&saved[ix]))
            else {
                continue;
            };
            taken[ix] = true;
            window.session.keep_unknown_keys_of(&saved[ix].session);
            if let Some(place) = &mut window.place {
                place.keep_unknown_keys_of(saved[ix].place.as_ref());
            }
        }
    }
}

impl Session {
    /// Takes the unknown keys `saved` had, when this session was built from the tabs on screen to
    /// replace it: its own, each tab's from the first saved tab not yet taken on the same folders,
    /// and the workspace's when it has the same name.
    pub(crate) fn keep_unknown_keys_of(&mut self, saved: &Self) {
        keep_unknown_keys(&saved.other, &mut self.other);
        let mut taken = vec![false; saved.tabs.len()];
        for tab in &mut self.tabs {
            let Some(ix) =
                (0..saved.tabs.len()).find(|&ix| !taken[ix] && saved.tabs[ix].panes == tab.panes)
            else {
                continue;
            };
            taken[ix] = true;
            tab.keep_unknown_keys_of(Some(&saved.tabs[ix]));
        }
        if let Some(workspace) = &mut self.workspace {
            workspace.keep_unknown_keys_of(
                saved
                    .workspace
                    .as_ref()
                    .filter(|w| w.name == workspace.name),
            );
        }
    }
}

/// A saved object that keeps the keys this version doesn't know in its `other` map.
pub(crate) trait KeepsUnknownKeys {
    fn unknown_keys(&self) -> &serde_json::Map<String, serde_json::Value>;
    fn unknown_keys_mut(&mut self) -> &mut serde_json::Map<String, serde_json::Value>;

    /// Takes the unknown keys `saved` had that this one lacks: an object rebuilt from what is on
    /// screen keeps them when it replaces the saved one.
    fn keep_unknown_keys_of(&mut self, saved: Option<&Self>) {
        if let Some(saved) = saved {
            keep_unknown_keys(saved.unknown_keys(), self.unknown_keys_mut());
        }
    }
}

macro_rules! keeps_unknown_keys {
    ($($kind:ty),* $(,)?) => {$(
        impl KeepsUnknownKeys for $kind {
            fn unknown_keys(&self) -> &serde_json::Map<String, serde_json::Value> {
                &self.other
            }
            fn unknown_keys_mut(&mut self) -> &mut serde_json::Map<String, serde_json::Value> {
                &mut self.other
            }
        }
    )*};
}

keeps_unknown_keys!(
    SessionTab,
    SessionWorkspace,
    WindowPlace,
    PropertiesPlace,
    RemotePlace,
    ColumnViewWidths,
    TableTime,
);

/// Adds the entries of `from` whose key `into` doesn't have.
fn keep_unknown_keys(
    from: &serde_json::Map<String, serde_json::Value>,
    into: &mut serde_json::Map<String, serde_json::Value>,
) {
    for (key, value) in from {
        if !into.contains_key(key) {
            into.insert(key.clone(), value.clone());
        }
    }
}

/// Where the Properties window was last, in logical pixels. The height is only kept when the user
/// sized the window; otherwise it fits its content.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct PropertiesPlace {
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) width: f32,
    #[serde(default)]
    pub(crate) height: Option<f32>,
    /// Scale of the monitor the size was saved on; absent in older files (then used as is).
    #[serde(default)]
    pub(crate) scale: Option<f32>,
    /// Keys this version doesn't know, such as a later version's: kept and written back as they
    /// were, as [`Settings::other`] is.
    #[serde(flatten)]
    pub(crate) other: serde_json::Map<String, serde_json::Value>,
}

/// Last window position and size in logical pixels. When maximized this is the restored size.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct WindowPlace {
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) width: f32,
    pub(crate) height: f32,
    #[serde(default)]
    pub(crate) maximized: bool,
    /// Keys this version doesn't know, such as a later version's: kept and written back as they
    /// were, as [`Settings::other`] is.
    #[serde(flatten)]
    pub(crate) other: serde_json::Map<String, serde_json::Value>,
}

/// How automatic sizing obtains local folder sizes. The existing on/off preference
/// remains independent, including for installations upgraded from earlier versions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SizePolicy {
    #[default]
    #[serde(alias = "all")]
    IndexOnly,
    Smart,
}

/// What back and forward move through.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum NavScope {
    /// Every step in the order it happened, switching tabs when needed (`core::timeline`).
    #[default]
    AcrossTabs,
    /// Only the current tab's folders, as in File Explorer.
    WithinTab,
}

/// Default sort column.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SortBy {
    #[default]
    Name,
    Modified,
    Type,
    Size,
    Created,
    Extension,
    Attributes,
}

impl SortBy {
    /// The list column this sorts by.
    pub(crate) const fn column(self) -> SortColumn {
        match self {
            Self::Name => SortColumn::Name,
            Self::Modified => SortColumn::Modified,
            Self::Type => SortColumn::Type,
            Self::Size => SortColumn::Size,
            Self::Created => SortColumn::Created,
            Self::Extension => SortColumn::Extension,
            Self::Attributes => SortColumn::Attributes,
        }
    }

    /// The stored name for a list column (`SortColumn` lives in core and has no serde).
    pub(crate) const fn from_column(column: SortColumn) -> Self {
        match column {
            SortColumn::Name => Self::Name,
            SortColumn::Modified => Self::Modified,
            SortColumn::Type => Self::Type,
            SortColumn::Size => Self::Size,
            SortColumn::Created => Self::Created,
            SortColumn::Extension => Self::Extension,
            SortColumn::Attributes => Self::Attributes,
        }
    }
}

/// A saved SFTP or WebDAV location.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct RemotePlace {
    /// Canonical URL (`sftp://user@host:port/path`, `https://host/path`).
    pub(crate) url: PathBuf,
    /// SFTP private key file; `None` signs in with a password or an SSH agent.
    pub(crate) key_file: Option<PathBuf>,
    /// Keys this version doesn't know, such as a later version's: kept and written back as they
    /// were, as [`Settings::other`] is.
    #[serde(flatten)]
    pub(crate) other: serde_json::Map<String, serde_json::Value>,
}

/// User-resized column widths in pixels (`None` is the default). For Name this is a cap; it still shrinks in narrow windows.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct ColumnWidths {
    pub(crate) name: Option<u16>,
    pub(crate) modified: Option<u16>,
    pub(crate) created: Option<u16>,
    #[serde(rename = "type")]
    pub(crate) kind: Option<u16>,
    pub(crate) size: Option<u16>,
    pub(crate) extension: Option<u16>,
    pub(crate) attributes: Option<u16>,
    pub(crate) link_target: Option<u16>,
    pub(crate) bitrate: Option<u16>,
    pub(crate) location: Option<u16>,
    /// Keys this version doesn't know, such as a later version's: kept and written back as they
    /// were, as [`Settings::other`] is.
    #[serde(flatten)]
    pub(crate) other: serde_json::Map<String, serde_json::Value>,
}

impl ColumnWidths {
    pub(crate) const fn get(&self, col: crate::prefs::Col) -> Option<u16> {
        use crate::prefs::Col;
        match col {
            Col::Name => self.name,
            Col::Modified => self.modified,
            Col::Created => self.created,
            Col::Type => self.kind,
            Col::Size => self.size,
            Col::Extension => self.extension,
            Col::Attributes => self.attributes,
            Col::LinkTarget => self.link_target,
            Col::Bitrate => self.bitrate,
            Col::Location => self.location,
        }
    }

    pub(crate) const fn set(&mut self, col: crate::prefs::Col, width: Option<u16>) {
        use crate::prefs::Col;
        let slot = match col {
            Col::Name => &mut self.name,
            Col::Modified => &mut self.modified,
            Col::Created => &mut self.created,
            Col::Type => &mut self.kind,
            Col::Size => &mut self.size,
            Col::Extension => &mut self.extension,
            Col::Attributes => &mut self.attributes,
            Col::LinkTarget => &mut self.link_target,
            Col::Bitrate => &mut self.bitrate,
            Col::Location => &mut self.location,
        };
        *slot = width;
    }
}

/// Column view widths the user dragged or fitted, in pixels (`None`: the default). One set for
/// every folder, so the columns don't jump while browsing.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct ColumnViewWidths {
    /// The parent folder's column.
    pub(crate) parent: Option<u16>,
    /// The current folder's column; the preview takes the rest. `None`: it fills what the
    /// preview leaves.
    pub(crate) current: Option<u16>,
    /// Keys this version doesn't know, such as a later version's: kept and written back as they
    /// were, as [`Settings::other`] is.
    #[serde(flatten)]
    pub(crate) other: serde_json::Map<String, serde_json::Value>,
}

/// Where folders sort.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum FolderOrder {
    /// Before files, as in File Explorer: first when ascending, last when descending.
    #[default]
    First,
    /// Always first: on top in both directions (#499).
    AlwaysFirst,
    /// Mixed with files.
    Mixed,
}

/// UI language.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Language {
    #[default]
    System,
    ZhTw,
    ZhCn,
    En,
    Ja,
    De,
    Es,
    Fr,
    PtBr,
    Ru,
    Ko,
}

impl Language {
    /// Locale for this option. `ARKE_LANG` always wins (tests, debugging).
    pub(crate) fn locale(self) -> String {
        if std::env::var_os("ARKE_LANG").is_some() {
            return crate::platform::sys::ui_locale();
        }
        match self {
            Self::System => crate::platform::sys::ui_locale(),
            Self::ZhTw => "zh-TW".into(),
            Self::ZhCn => "zh-CN".into(),
            Self::En => "en".into(),
            Self::Ja => "ja".into(),
            Self::De => "de".into(),
            Self::Es => "es".into(),
            Self::Fr => "fr".into(),
            Self::PtBr => "pt-BR".into(),
            Self::Ru => "ru".into(),
            Self::Ko => "ko".into(),
        }
    }
}

// The density setting is the theme's: it sets row heights and the room around the paper.
pub(crate) use iris_ui::theme::Density;

/// How long reading a drive's whole file table through the index service took (Properties).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct TableTime {
    pub(crate) ms: u64,
    /// Read to the end. Otherwise it was stopped: a walk that had run `ms` (the read starting
    /// part way through) was done first, so the table isn't worth starting before `ms`. That is
    /// under twice the table's time: the read started no later than the table takes, and hadn't
    /// ended.
    pub(crate) done: bool,
    /// Keys this version doesn't know, such as a later version's: kept and written back as they
    /// were, as [`Settings::other`] is.
    #[serde(flatten)]
    pub(crate) other: serde_json::Map<String, serde_json::Value>,
}

impl TableTime {
    /// Keeps what is known best: a read to the end replaces anything, a stopped read only raises
    /// a lower bound.
    pub(crate) fn learn(
        times: &mut std::collections::BTreeMap<String, Self>,
        volume: String,
        new: Self,
    ) {
        let known = times.get(&volume);
        if new.done || known.is_none_or(|k| !k.done && new.ms > k.ms) {
            let mut new = new;
            new.keep_unknown_keys_of(known);
            times.insert(volume, new);
        }
    }
}

pub(crate) use crate::launcher::preferences::{LauncherExclusion, LauncherResults};

pub(crate) const DEFAULT_LAUNCHER_HOTKEY: u8 = 1;
pub(crate) fn chosen_folder(value: &str) -> Option<PathBuf> {
    let path = std::path::Path::new(value.trim().trim_matches('"'));
    path.is_absolute().then(|| path.to_owned())
}
impl Settings {
    /// Iris renamed items: the favorites that are one of them, or inside one, go on to the new
    /// path, in their place and with the names they were given. Where the new path is a favorite
    /// already (of an item long gone), one stays.
    pub(crate) fn follow_renames(&mut self, renames: &crate::workspace::Renames) {
        use crate::place_names::key;
        let mut names = Vec::new();

        let tiles = self.favorites.iter_mut().flatten();
        for path in tiles.chain(&mut self.pinned) {
            let Some(new) = renames.rebased(path) else {
                continue;
            };
            if let Some(name) = self.favorite_names.remove(&key(path)) {
                names.push((key(&new), name));
            }
            *path = new;
        }

        for group in &mut self.favorite_groups {
            for path in &mut group.folders {
                if let Some(new) = renames.rebased(path) {
                    *path = new;
                }
            }
        }
        for path in self.home_pinned_files.iter_mut().chain(&mut self.recent) {
            if let Some(new) = renames.rebased(path) {
                *path = new;
            }
        }
        // Put back once all are read: one may take the name another gave up.
        self.favorite_names.extend(names);
        let mut seen = std::collections::HashSet::new();
        if let Some(tiles) = &mut self.favorites {
            tiles.retain(|path| seen.insert(key(path)));
        }
        self.pinned.retain(|path| seen.insert(key(path)));
        seen.clear();
        self.recent.retain(|path| seen.insert(key(path)));
    }

    pub(crate) fn transliteration(&self) -> iris_core::Transliteration {
        iris_core::Transliteration::new(
            self.pinyin_matching.then_some(self.search_spelling),
            self.japanese_matching,
            self.korean_matching,
        )
    }
    pub(crate) fn sidebar_is_collapsed(&self) -> bool {
        match self.tab_layout {
            TabLayout::Horizontal => self.sidebar_collapsed,
            TabLayout::Vertical => self
                .vertical_sidebar_collapsed
                .unwrap_or(self.sidebar_collapsed),
        }
    }

    pub(crate) fn set_sidebar_collapsed(&mut self, collapsed: bool) {
        match self.tab_layout {
            TabLayout::Horizontal => {
                self.vertical_sidebar_collapsed
                    .get_or_insert(self.sidebar_collapsed);
                self.sidebar_collapsed = collapsed;
            }
            TabLayout::Vertical => self.vertical_sidebar_collapsed = Some(collapsed),
        }
    }

    pub(crate) fn launcher_key(&self) -> &str {
        match self.launcher_hotkey {
            3 if crate::launcher::supported_key(&self.launcher_custom_key) => {
                &self.launcher_custom_key
            }
            _ => "alt-space",
        }
    }
}

/// Built-in and custom actions triggered by a mouse gesture or touchpad two-finger swipe.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum GestureAction {
    /// Unbound (does nothing).
    #[default]
    None,
    /// Navigate back in history.
    GoBack,
    /// Navigate forward in history.
    GoForward,
    /// Go to parent folder.
    GoUp,
    /// Refresh current folder.
    Refresh,
    /// Scroll to the top of the current list.
    ScrollTop,
    /// Scroll to the bottom of the current list.
    ScrollBottom,
    /// Open a new tab.
    NewTab,
    /// Close the current tab.
    CloseTab,
    /// Reopen the last closed tab.
    ReopenTab,
    /// Switch to the previous tab.
    PrevTab,
    /// Switch to the next tab.
    NextTab,
    /// Toggle the side preview pane.
    TogglePreview,
    /// Toggle split view.
    ToggleSplit,
    /// Create a new folder.
    NewFolder,
    /// Navigate to Home.
    GoHome,
    /// Jump directly to a user-specified folder path.
    OpenFolder { path: String },
}

/// Tag identifying a [`GestureAction`] variant for settings dropdowns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GestureActionKind {
    None,
    GoBack,
    GoForward,
    GoUp,
    Refresh,
    ScrollTop,
    ScrollBottom,
    NewTab,
    CloseTab,
    ReopenTab,
    PrevTab,
    NextTab,
    TogglePreview,
    ToggleSplit,
    NewFolder,
    GoHome,
    OpenFolder,
}

impl GestureActionKind {
    pub(crate) const ALL: [Self; 17] = [
        Self::None,
        Self::GoBack,
        Self::GoForward,
        Self::GoUp,
        Self::Refresh,
        Self::ScrollTop,
        Self::ScrollBottom,
        Self::NewTab,
        Self::CloseTab,
        Self::ReopenTab,
        Self::PrevTab,
        Self::NextTab,
        Self::TogglePreview,
        Self::ToggleSplit,
        Self::NewFolder,
        Self::GoHome,
        Self::OpenFolder,
    ];

    pub(crate) fn label(self) -> std::borrow::Cow<'static, str> {
        use rust_i18n::t;
        match self {
            Self::None => t!("gestures.action_none"),
            Self::GoBack => t!("gestures.action_back"),
            Self::GoForward => t!("gestures.action_forward"),
            Self::GoUp => t!("gestures.action_up"),
            Self::Refresh => t!("gestures.action_refresh"),
            Self::ScrollTop => t!("gestures.action_scroll_top"),
            Self::ScrollBottom => t!("gestures.action_scroll_bottom"),
            Self::NewTab => t!("gestures.action_new_tab"),
            Self::CloseTab => t!("gestures.action_close_tab"),
            Self::ReopenTab => t!("gestures.action_reopen_tab"),
            Self::PrevTab => t!("gestures.action_prev_tab"),
            Self::NextTab => t!("gestures.action_next_tab"),
            Self::TogglePreview => t!("gestures.action_preview"),
            Self::ToggleSplit => t!("gestures.action_split"),
            Self::NewFolder => t!("gestures.action_new_folder"),
            Self::GoHome => t!("gestures.action_home"),
            Self::OpenFolder => t!("gestures.action_open_folder"),
        }
    }

    pub(crate) fn into_action(self, existing_path: Option<&str>) -> GestureAction {
        match self {
            Self::None => GestureAction::None,
            Self::GoBack => GestureAction::GoBack,
            Self::GoForward => GestureAction::GoForward,
            Self::GoUp => GestureAction::GoUp,
            Self::Refresh => GestureAction::Refresh,
            Self::ScrollTop => GestureAction::ScrollTop,
            Self::ScrollBottom => GestureAction::ScrollBottom,
            Self::NewTab => GestureAction::NewTab,
            Self::CloseTab => GestureAction::CloseTab,
            Self::ReopenTab => GestureAction::ReopenTab,
            Self::PrevTab => GestureAction::PrevTab,
            Self::NextTab => GestureAction::NextTab,
            Self::TogglePreview => GestureAction::TogglePreview,
            Self::ToggleSplit => GestureAction::ToggleSplit,
            Self::NewFolder => GestureAction::NewFolder,
            Self::GoHome => GestureAction::GoHome,
            Self::OpenFolder => GestureAction::OpenFolder {
                path: existing_path.unwrap_or_default().to_owned(),
            },
        }
    }
}

impl GestureAction {
    pub(crate) const fn kind(&self) -> GestureActionKind {
        match self {
            Self::None => GestureActionKind::None,
            Self::GoBack => GestureActionKind::GoBack,
            Self::GoForward => GestureActionKind::GoForward,
            Self::GoUp => GestureActionKind::GoUp,
            Self::Refresh => GestureActionKind::Refresh,
            Self::ScrollTop => GestureActionKind::ScrollTop,
            Self::ScrollBottom => GestureActionKind::ScrollBottom,
            Self::NewTab => GestureActionKind::NewTab,
            Self::CloseTab => GestureActionKind::CloseTab,
            Self::ReopenTab => GestureActionKind::ReopenTab,
            Self::PrevTab => GestureActionKind::PrevTab,
            Self::NextTab => GestureActionKind::NextTab,
            Self::TogglePreview => GestureActionKind::TogglePreview,
            Self::ToggleSplit => GestureActionKind::ToggleSplit,
            Self::NewFolder => GestureActionKind::NewFolder,
            Self::GoHome => GestureActionKind::GoHome,
            Self::OpenFolder { .. } => GestureActionKind::OpenFolder,
        }
    }

    pub(crate) fn folder_path(&self) -> Option<&str> {
        match self {
            Self::OpenFolder { path } => Some(path.as_str()),
            _ => None,
        }
    }

    /// Display text shown on the floating gesture badge.
    pub(crate) fn badge_label(&self) -> String {
        match self {
            Self::OpenFolder { path } => {
                let trimmed = path.trim();
                if trimmed.is_empty() {
                    self.kind().label().into_owned()
                } else {
                    let leaf = Path::new(trimmed)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .filter(|s| !s.is_empty())
                        .unwrap_or(trimmed);
                    rust_i18n::t!("gestures.action_open_folder_target", target = leaf).into_owned()
                }
            }
            _ => self.kind().label().into_owned(),
        }
    }

    /// Icon representing this gesture action on overlays and settings rows.
    pub(crate) const fn icon(&self) -> crate::assets::Icon {
        use crate::assets::Icon;
        match self {
            Self::None | Self::CloseTab => Icon::Close,
            Self::GoBack | Self::PrevTab => Icon::ArrowLeft,
            Self::GoForward | Self::NextTab => Icon::ArrowRight,
            Self::GoUp | Self::ScrollTop => Icon::ArrowUp,
            Self::Refresh => Icon::Refresh,
            Self::ScrollBottom => Icon::Sort,
            Self::NewTab | Self::ReopenTab => Icon::TabNew,
            Self::TogglePreview => Icon::Preview,
            Self::ToggleSplit => Icon::Split,
            Self::NewFolder => Icon::FolderPlus,
            Self::GoHome => Icon::KfHome,
            Self::OpenFolder { .. } => Icon::Folder,
        }
    }
}

/// One right-button mouse gesture binding (e.g. `"R"` -> `GoBack`, `"DR"` -> `CloseTab`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct MouseGestureBinding {
    /// Cardinal direction sequence (`L`, `R`, `U`, `D`), normalized uppercase.
    pub(crate) stroke: String,
    /// Action triggered when the right mouse button is released.
    pub(crate) action: GestureAction,
}

/// Normalizes a gesture stroke string to uppercase `L`/`R`/`U`/`D` (up to 4 turns, no adjacent repeats).
pub(crate) fn normalize_gesture_stroke(raw: &str) -> String {
    let mut out = String::new();
    for c in raw.chars() {
        let dir = match c {
            'l' | 'L' | '←' => 'L',
            'r' | 'R' | '→' => 'R',
            'u' | 'U' | '↑' => 'U',
            'd' | 'D' | '↓' => 'D',
            _ => continue,
        };
        if !out.ends_with(dir) && out.len() < 4 {
            out.push(dir);
        }
    }
    out
}

/// Renders a stroke like `"DR"` as `"↓ →"` for display on overlays and Settings rows.
pub(crate) fn format_gesture_stroke(stroke: &str) -> String {
    stroke
        .chars()
        .filter_map(|c| match c.to_ascii_uppercase() {
            'L' => Some("←"),
            'R' => Some("→"),
            'U' => Some("↑"),
            'D' => Some("↓"),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Common preset strokes offered when adding a new mouse gesture.
pub(crate) const GESTURE_STROKE_PRESETS: &[&str] = &[
    "R", "L", "U", "D", "DR", "DL", "UR", "UL", "UD", "DU", "LR", "RL", "RU", "RD", "LU", "LD",
];

/// Default mouse right-button gesture bindings (Right = Back, Left = Forward, plus common actions).
pub(crate) fn default_mouse_gesture_bindings() -> Vec<MouseGestureBinding> {
    vec![
        MouseGestureBinding {
            stroke: "R".into(),
            action: GestureAction::GoBack,
        },
        MouseGestureBinding {
            stroke: "L".into(),
            action: GestureAction::GoForward,
        },
        MouseGestureBinding {
            stroke: "U".into(),
            action: GestureAction::GoUp,
        },
        MouseGestureBinding {
            stroke: "D".into(),
            action: GestureAction::NewTab,
        },
        MouseGestureBinding {
            stroke: "DR".into(),
            action: GestureAction::CloseTab,
        },
        MouseGestureBinding {
            stroke: "DL".into(),
            action: GestureAction::ReopenTab,
        },
        MouseGestureBinding {
            stroke: "UD".into(),
            action: GestureAction::Refresh,
        },
        MouseGestureBinding {
            stroke: "UR".into(),
            action: GestureAction::TogglePreview,
        },
    ]
}

fn default_true() -> bool {
    true
}

fn default_swipe_right_action() -> GestureAction {
    GestureAction::GoBack
}

fn default_swipe_left_action() -> GestureAction {
    GestureAction::GoForward
}

/// A named group of favorites: the folders of the sidebar's "more" menu.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FavoriteGroup {
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) folders: Vec<PathBuf>,
    /// Iris-only custom folder color (`"#rrggbb"`) applied to all folders in this group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) color: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HomeSection {
    Folders,
    Recent,
    Files,
}

impl HomeSection {
    pub(crate) fn shown(self, settings: &Settings) -> bool {
        match self {
            Self::Folders => settings
                .home_show_folders
                .unwrap_or_else(|| !settings.is_hidden(SidebarSection::Favorites)),
            Self::Recent => settings.home_show_recent,
            Self::Files => settings.home_show_files,
        }
    }

    pub(crate) fn set(self, settings: &mut Settings, shown: bool) {
        match self {
            Self::Folders => settings.home_show_folders = Some(shown),
            Self::Recent => settings.home_show_recent = shown,
            Self::Files => settings.home_show_files = shown,
        }
    }
}

impl FavoriteGroup {
    /// Parsed `0xRRGGBB` color for this user-created group, if set.
    pub(crate) fn parsed_color(&self) -> Option<u32> {
        self.color.as_deref().and_then(Accent::parse_hex)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one bool per on/off setting in settings.json"
)]
pub(crate) struct Settings {
    pub(crate) menu_groups: std::collections::BTreeMap<String, String>,
    pub(crate) menu_icons: Vec<String>,
    pub(crate) own_commands: Vec<crate::own_commands::Command>,

    /// Schema version of the file (see [`SETTINGS_VERSION`]); 0 when the file has none, while
    /// new settings are of this version.
    #[serde(default)]
    pub(crate) version: u32,
    /// Pinned folders that do not fit on the tiles: the list under the tiles, in user order.
    pub(crate) pinned: Vec<PathBuf>,
    /// Pinned folders on the tiles (at most [`FAVORITES_MAX`]). `None` means the defaults
    /// (Desktop, Downloads, Documents, Pictures, Music, Videos).
    pub(crate) favorites: Option<Vec<PathBuf>>,
    /// Folders pinned to Quick Access in File Explorer as of the last sync into the favorites
    /// (#45). `None` until the first sync. Kept so a folder removed from the favorites here is not
    /// added back while it stays pinned in Windows.
    pub(crate) quick_access_seen: Option<Vec<PathBuf>>,
    /// Recycle Bin row at the end of the pinned list.
    pub(crate) recycle_pinned: bool,
    /// Recent folders, newest first (for Ctrl+T).
    pub(crate) recent: Vec<PathBuf>,
    /// Files explicitly pinned to Home, most recently pinned first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) home_pinned_files: Vec<PathBuf>,
    pub(crate) recent_exclusions: Vec<crate::home::RecentExclusion>,
    /// Preferred width of Home's recent files pane, at 100% interface scale.
    pub(crate) home_recent_width: u32,
    /// Follow the sidebar until Home's folder favorites are customized separately.
    pub(crate) home_show_folders: Option<bool>,
    pub(crate) home_show_recent: bool,
    pub(crate) home_show_files: bool,
    pub(crate) home_collapsed: u8,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub(crate) batch_rename_templates:
        std::collections::BTreeMap<String, crate::explorer::BatchOptions>,
    #[serde(deserialize_with = "lenient::tab_layout")]
    pub(crate) tab_layout: TabLayout,
    /// Opening a folder in a new tab switches to a tab already showing it instead.
    pub(crate) one_tab_per_folder: bool,
    /// None until the user chooses how to open a locked drive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) bitlocker_in_iris: Option<bool>,
    /// What Ctrl+T does (#90).
    #[serde(deserialize_with = "lenient::new_tab")]
    pub(crate) new_tab: NewTabAction,
    pub(crate) new_tab_folder: String,
    pub(crate) start_folder: String,
    pub(crate) archives_as_folders: bool,
    /// What closing the last tab does (#253, #255).
    #[serde(deserialize_with = "lenient::last_tab")]
    pub(crate) last_tab: LastTabAction,
    #[serde(deserialize_with = "lenient::density")]
    pub(crate) density: Density,
    /// Preview pane on the right.
    pub(crate) preview_pane: bool,
    /// External preview program: Space hands the item to this command line instead of opening
    /// Iris's Quick Look (`external.rs`). Empty: off. Before 0.10 `space_quicklook` (see
    /// `legacy_tools::migrate`).
    pub(crate) external_preview: String,
    pub(crate) external_preview_switch: String,
    /// Where the search box searches when Ctrl+F opens it (#513).
    #[serde(deserialize_with = "lenient::search_default")]
    pub(crate) search_default: crate::explorer::scope::Scope,
    /// Allow Iris to load and maintain file indexes and search beyond the current tree.
    pub(crate) global_search: bool,
    #[cfg(feature = "plugins")]
    #[serde(skip_serializing_if = "crate::plugins::Preferences::is_default")]
    pub(crate) plugins: crate::plugins::Preferences,
    #[cfg(not(feature = "plugins"))]
    #[serde(skip_serializing_if = "serde_json::Value::is_null")]
    pub(crate) plugins: serde_json::Value,
    /// Global search skips build and package cache folders (`node_modules`, Rust `target`, ...).
    pub(crate) search_skip_build_dirs: bool,
    pub(crate) search_spelling: iris_core::SearchSpelling,
    #[serde(alias = "search_pinyin", alias = "pinyin_search")]
    pub(crate) pinyin_matching: bool,
    #[serde(alias = "search_romaji")]
    pub(crate) japanese_matching: bool,
    #[serde(alias = "search_hangul")]
    pub(crate) korean_matching: bool,
    /// Remember opened files and visited folders to rank "This PC" results
    /// (`search_history.rs`). Local only.
    pub(crate) search_history: bool,
    /// Network locations added to global search by the user. One index each; the last index is used when offline.
    pub(crate) search_network: Vec<PathBuf>,
    /// Also add network drives and recently opened shares to global search automatically.
    pub(crate) search_network_auto: bool,
    /// Auto-added network locations the user removed.
    pub(crate) search_network_excluded: Vec<PathBuf>,
    /// Local drives global search does not index (`D:\`).
    pub(crate) search_skipped_drives: Vec<PathBuf>,
    /// Folders manually excluded from the filename index.
    pub(crate) search_excluded: Vec<PathBuf>,
    #[serde(default)]
    pub(crate) volume_index: VolumeIndex,
    #[serde(deserialize_with = "read_index_updates")]
    pub(crate) search_index_updates: IndexUpdates,
    /// Recently opened network shares (`\\server\share`), newest first (sidebar Network section).
    pub(crate) net_places: Vec<PathBuf>,
    /// Saved SFTP and WebDAV locations (sidebar Network section). Never holds a password: those
    /// stay in Windows Credential Manager.
    pub(crate) remote_places: Vec<RemotePlace>,
    /// Origins (`http://user@host:port`) the user allowed to sign in over plain http, where the
    /// password crosses the network unencrypted. Per location and per user, never per network.
    pub(crate) insecure_http: Vec<String>,
    /// Names the user gave mapped drives, network places and saved remote locations, shown
    /// instead of the default ones (`place_names.rs`). Windows' own labels are never changed.
    pub(crate) place_names: crate::place_names::Names,
    /// Names the user gave favorites (#259), shown on their tile or row in the sidebar only.
    pub(crate) favorite_names: crate::place_names::Names,
    pub(crate) favorite_icons: std::collections::BTreeMap<String, u8>,
    #[serde(deserialize_with = "lenient::theme")]
    pub(crate) theme: ThemeMode,
    /// Old profiles may omit this field or store null. Both enable Iris animations.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) animations: Option<bool>,
    /// Background of the dark theme.
    #[serde(deserialize_with = "lenient::dark_shade")]
    pub(crate) dark_shade: DarkShade,
    /// The sidebar is collapsed to a column of icons (Ctrl+B).
    pub(crate) sidebar_collapsed: bool,
    pub(crate) vertical_sidebar_collapsed: Option<bool>,
    /// The collapsed sidebar opens over the content while the pointer rests on it (#122).
    pub(crate) sidebar_peek: bool,
    /// This PC's tree opens down to the current folder and scrolls to it (#241); off, the tree
    /// only opens where the user opens it (#299). Off for new installs, as in File Explorer
    /// (#416); a settings file that stores a value keeps it.
    pub(crate) sidebar_follow: bool,
    /// Sidebar sections collapsed to their heading. Before 0.8 only This PC could collapse
    /// (`this_pc_collapsed`, see [`Settings::migrate_this_pc_collapsed`]).
    #[serde(deserialize_with = "known_sections")]
    pub(crate) collapsed_sections: Vec<SidebarSection>,
    /// Sidebar sections hidden from their heading's menu, shown again from the menu of the
    /// sidebar's empty space (#323).
    #[serde(deserialize_with = "known_sections")]
    pub(crate) hidden_sections: Vec<SidebarSection>,
    pub(crate) sidebar_section_order: Vec<SidebarSection>,
    pub(crate) toolbar_order: Vec<crate::workspace::edit_layout::ToolbarItem>,
    pub(crate) toolbar_hidden: Vec<crate::workspace::edit_layout::ToolbarItem>,
    /// File actions moved from the status bar to the address bar in the layout editor.
    pub(crate) toolbar_address_actions: Vec<crate::workspace::edit_layout::ToolbarItem>,
    #[serde(deserialize_with = "lenient::accent")]
    pub(crate) accent: Accent,
    #[serde(deserialize_with = "lenient::tint")]
    pub(crate) tint: Tint,
    pub(crate) tint_strength: u8,
    /// Stored as `mica` plus `backdrop: "acrylic"` for Acrylic, see [`downgrade_material`].
    #[serde(deserialize_with = "lenient::material")]
    pub(crate) material: Material,
    /// UI font name; empty means default.
    pub(crate) font: String,
    pub(crate) system_text: bool,
    pub(crate) font_weight: u16,
    pub(crate) drive_order: Vec<PathBuf>,
    pub(crate) hidden_drives: Vec<PathBuf>,
    /// Image drawn under the file list.
    pub(crate) background_image: Option<PathBuf>,
    /// Background image opacity in percent.
    pub(crate) background_opacity: u8,
    /// Interface scale in percent (80..=150), on top of the Windows DPI scale.
    pub(crate) ui_scale: u32,
    /// Dragged sidebar width at 100% scale; 0 is the default width.
    pub(crate) sidebar_width: f32,
    /// Height of the sidebar's places (favorites, This PC, Network) above the tabs, dragged on the
    /// line between them, at 100% scale; 0 shares the room by itself (the tabs give way first).
    pub(crate) sidebar_split: f32,
    /// Show hidden items (Ctrl+H, applies to all tabs).
    pub(crate) show_hidden: bool,
    #[serde(deserialize_with = "lenient::start_location")]
    pub(crate) start_location: StartLocation,
    pub(crate) restore_searches: bool,
    /// Show file extensions. When off the list shows only the stem; rename still edits the full name.
    pub(crate) show_extensions: bool,
    /// Thumbnails for images in grid view; type icons when off.
    pub(crate) show_thumbnails: bool,
    /// Thumbnails on network locations too. Reads images from the server, off by default.
    pub(crate) network_thumbnails: bool,
    /// Default sort for new tabs; changes also apply to tabs that have not picked their own sort.
    #[serde(deserialize_with = "lenient::sort_by")]
    pub(crate) sort_by: SortBy,
    pub(crate) sort_descending: bool,
    #[serde(deserialize_with = "lenient::folders")]
    pub(crate) folders: FolderOrder,
    /// View mode for new tabs.
    #[serde(deserialize_with = "lenient::default_view")]
    pub(crate) default_view: ViewMode,
    pub(crate) default_icon_size: crate::explorer::IconSize,
    /// Remember the view and sort for each folder (`folder_views.rs`), like Windows File Explorer.
    /// Off: every tab keeps its own view and sort, following the defaults until changed.
    pub(crate) remember_folder_views: bool,
    /// When a subfolder has no remembered view, reuse its nearest remembered parent folder's view.
    #[serde(default)]
    pub(crate) inherit_folder_view: bool,
    /// Keep running in the background after the last window closes, for faster reopening.
    pub(crate) keep_running: bool,
    pub(crate) launcher_hotkey: u8,
    pub(crate) launcher_enabled: bool,
    pub(crate) launcher_custom_key: String,
    pub(crate) launcher_results: LauncherResults,
    pub(crate) launcher_display: Option<String>,
    pub(crate) launcher_excluded: Vec<LauncherExclusion>,
    /// Launcher results the user pinned to the top for one search text: the lower-cased query
    /// maps to the pinned targets' keys (`launcher::Target::pin_key`), first pinned first.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub(crate) launcher_query_pins: std::collections::BTreeMap<String, Vec<String>>,
    /// Named groups of favorites, the folders of the sidebar's "more" menu: a favorite put in a
    /// group leaves the tiles and the list.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) favorite_groups: Vec<FavoriteGroup>,
    /// Show folders opened from anywhere in Iris instead of File Explorer (`platform/src/windows/takeover.rs`).
    /// Only while Iris runs in the background; needs `keep_running`.
    pub(crate) open_folders_in_iris: bool,
    /// With `open_folders_in_iris`, Win+E and File Explorer started from the taskbar or Start
    /// (the same verb) open Iris too. Off: File Explorer started on purpose stays File Explorer.
    pub(crate) win_e_opens_iris: bool,
    /// One window: folders from other programs (#11), Win+E and Iris started again open as a tab
    /// in the window used last instead of a window of their own. "Open in new window" still opens
    /// one. Before 0.7 `open_external_in_tab` (see [`Settings::migrate_single_window`]).
    pub(crate) single_window: bool,
    /// What back and forward move through.
    #[serde(deserialize_with = "lenient::nav_scope")]
    pub(crate) nav_scope: NavScope,
    /// A two-finger swipe left or right on a precision touchpad goes back or forward (#70).
    pub(crate) swipe_nav: bool,
    pub(crate) swipe_reversed: bool,
    pub(crate) swipe_sensitivity: SwipeSensitivity,
    /// Action triggered by a two-finger swipe right (before `swipe_reversed`).
    #[serde(default = "default_swipe_right_action")]
    pub(crate) swipe_right_action: GestureAction,
    /// Action triggered by a two-finger swipe left (before `swipe_reversed`).
    #[serde(default = "default_swipe_left_action")]
    pub(crate) swipe_left_action: GestureAction,
    pub(crate) pinch_zoom: bool,
    /// Right-click drag gestures inside folder views.
    #[serde(default = "default_true")]
    pub(crate) mouse_gestures: bool,
    /// Also allow starting mouse gestures over file/folder items (takes precedence over right-drag).
    #[serde(default)]
    pub(crate) mouse_gestures_on_items: bool,
    /// User-configurable right-button gesture stroke -> action mappings.
    #[serde(default = "default_mouse_gesture_bindings")]
    pub(crate) mouse_gesture_bindings: Vec<MouseGestureBinding>,
    /// Same-drive Recycle Bin moves done directly instead of through the Windows
    /// engine (`platform/src/windows/fast_recycle.rs`).
    pub(crate) fast_recycle: bool,
    /// Copies of new items on local SSDs done by Iris, several files at once, instead of the
    /// Windows engine (`platform/src/windows/fast_copy.rs`).
    pub(crate) fast_copy: bool,
    /// Directly create ordinary files and folders when supported.
    pub(crate) fast_create: bool,
    #[serde(deserialize_with = "lenient::language")]
    pub(crate) language: Language,
    /// What a drag of files with no key held does: File Explorer's rule (a move on the same
    /// drive, a copy to another) or always a copy, as in Total Commander and Double Commander
    /// (`explorer/drop_policy.rs`). No row in Settings yet; the setup guide's preset sets it.
    #[serde(deserialize_with = "lenient::drag_default")]
    pub(crate) drag_default: crate::explorer::drop_policy::DragDefault,
    /// Ask before moving to the Recycle Bin. Permanent deletes are always confirmed by Windows.
    pub(crate) confirm_recycle: bool,
    /// Ask when a rename changes the extension.
    pub(crate) warn_extension_change: bool,
    /// Copies, moves and deletes on the same physical drive run one after another.
    pub(crate) queue_same_drive: bool,
    /// Read copies back and compare them with their sources.
    pub(crate) verify_copies: bool,
    /// External copy program: copies and moves go to this command line instead of Iris's engine
    /// (`external.rs`). Empty: off. Before 0.10 `use_teracopy` (see
    /// `legacy_tools::migrate`).
    pub(crate) external_copy: String,
    /// Double click on empty list space goes up one level.
    pub(crate) double_click_up: bool,
    /// Compute folder sizes in the background (local disks only).
    pub(crate) folder_sizes: bool,
    pub(crate) folder_size_policy: SizePolicy,
    /// Let Windows host the registered Office preview handler for local documents.
    /// `None`: enabled automatically when an Office preview handler is installed on this PC.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) office_preview: Option<bool>,
    /// Treat dot-prefixed items (`.git`, `.vscode`) as hidden.
    pub(crate) hide_dotfiles: bool,
    /// Show protected system files (hidden + system). Hidden by default even when hidden items are shown.
    pub(crate) show_protected: bool,
    /// Open with a single click instead of double.
    pub(crate) single_click: bool,
    /// With [`single_click`](Self::single_click): resting the pointer on an item selects it, as
    /// Windows' "Single-click to open an item (point to select)" (#46). Off: it only highlights,
    /// as File Explorer on Windows 11 does.
    pub(crate) point_to_select: bool,
    /// Selection checkbox override. Without one, use the Windows File Explorer preference.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) show_checkboxes: Option<bool>,
    /// The item count and the selection's summary in a thin status row under the list (#528).
    /// On by default; files from before it load with it on.
    pub(crate) status_chip: bool,
    /// Group rows in details view by the sort column.
    pub(crate) group_rows: bool,
    /// Details view: folders get an expand arrow and list their contents indented below them.
    pub(crate) details_tree: bool,
    /// Full date and time for modified dates instead of the short form ("Today 07:49").
    pub(crate) full_dates: bool,
    /// Date and time format (`None` migrates from `full_dates`: `true` -> `IsoLocal`, `false` -> `Auto`).
    #[serde(default)]
    pub(crate) date_format: Option<iris_core::format::DateTimeFormat>,
    /// Visible columns in details view.
    pub(crate) show_modified: bool,
    /// Created column in details view, hidden by default.
    pub(crate) show_created: bool,
    /// Resized column widths, shared app-wide.
    pub(crate) column_widths: ColumnWidths,
    /// Width the preview pane was dragged to, app-wide (`None`: follows the window).
    pub(crate) preview_width: Option<u16>,
    /// Share of the preview pane's height the dragged preview content takes above its details, in
    /// thousandths (`None`: automatic, from the content's shape).
    pub(crate) preview_split: Option<u16>,
    /// Column view: the parent and current folder columns' widths.
    pub(crate) column_view_widths: ColumnViewWidths,
    pub(crate) show_type: bool,
    pub(crate) show_size: bool,
    /// Extension, Attributes (R/H/S/A) and Link target columns, hidden by default.
    pub(crate) show_extension: bool,
    pub(crate) show_attributes: bool,
    pub(crate) show_link_target: bool,
    pub(crate) show_bitrate: bool,
    pub(crate) status_marks: bool,
    /// Details columns after Name, left to right, as dragged in the header (`prefs::Col` keys).
    /// Unknown keys are ignored and missing columns keep their default place, so files from
    /// other versions still load.
    pub(crate) column_order: Vec<String>,
    /// Sizes in base 1000 instead of 1024 (the Windows default).
    pub(crate) decimal_sizes: bool,
    /// Explicit size display mode (`Binary`, `Decimal`, or `AlwaysKb`). `None` falls back to `decimal_sizes`.
    #[serde(default)]
    pub(crate) size_format: Option<iris_core::format::SizeFormat>,
    /// Notification area icon while running in the background.
    pub(crate) tray_icon: bool,
    /// Iris context menu entries turned off (keys from `workspace/menuprefs.rs`).
    pub(crate) menu_hidden: Vec<String>,
    pub(crate) expand_more_options: bool,
    pub(crate) more_options_rows: std::collections::BTreeMap<String, u32>,
    /// Iris context menu entries in the order dragged to in Settings › Context menu (keys from
    /// `menu_order::DEFAULT`), empty for the built-in order. Unknown keys are ignored and missing
    /// entries keep their built-in place, so files from other versions still load (#263).
    pub(crate) menu_order: Vec<String>,
    /// Windows commands pinned to the main menu from "More options" (`explorer_menu::pin_key` keys, in pin order).
    pub(crate) menu_pinned: Vec<String>,
    pub(crate) menu_pin_verbs: std::collections::BTreeMap<String, String>,
    /// Where each pinned command comes from, learned from the menus seen
    /// (`shell::MenuHandler::owner`): an extension's class id, `verb:<verb>` for a
    /// registry command, `command:{CLSID}` for a packaged app's, `-` for none of those (left to
    /// the whole Windows menu). Empty: learned by an older version, learned again. Lets a pinned
    /// command show before the whole Windows menu is read (#129, #278).
    pub(crate) menu_pin_owners: std::collections::BTreeMap<String, String>,
    /// Packaged apps' pinned commands (`command:{CLSID}` owners): the item kinds they are for,
    /// from the app's manifest and the menus they were seen in (`item_kind` in
    /// `platform/src/windows/menu_parts.rs`).
    pub(crate) menu_pin_types: std::collections::BTreeMap<String, Vec<String>>,
    /// Extensions' pinned commands, by pin key: the item kinds (`item_kind` in
    /// `platform/src/windows/menu_parts.rs`) the extension showed them for when last read. An
    /// extension decides for itself whether it adds an item, so its row is drawn ahead only where
    /// it showed last time (#278).
    pub(crate) menu_pin_seen: std::collections::BTreeMap<String, Vec<String>>,
    /// "More options" has shown, once, the line saying its pins keep a command in the main menu.
    pub(crate) pin_hint_seen: bool,
    pub(crate) inline_pin_hint_seen: bool,
    /// How long reading each drive's whole file table through the index service took (`C:\`
    /// keys), as last measured by Properties: a folder walk that has taken longer than that is
    /// overtaken by a read of the table (`properties.rs`).
    pub(crate) mft_list: std::collections::BTreeMap<String, TableTime>,
    /// Shortcuts changed in Settings: command id (`commands.rs`) to its keys, empty when the
    /// command has none. Only changes are stored; a command that is absent keeps its defaults.
    pub(crate) shortcuts: std::collections::BTreeMap<String, Vec<String>>,
    /// Commands run from the command palette, newest first.
    pub(crate) recent_commands: Vec<String>,
    /// Auto update channel (`None` follows this build's channel).
    #[serde(deserialize_with = "lenient::update_channel_choice")]
    pub(crate) update_channel_choice: Option<crate::build_info::Channel>,
    pub(crate) update_auto: bool,
    /// The update whose notice bar was closed (`Some("0.4.0")`): it doesn't come back for that
    /// version, only for a newer one.
    pub(crate) update_dismissed: Option<String>,
    /// Download route for updates (`update_route.rs`): empty for GitHub directly, an https prefix
    /// or an HTTP proxy `host:port`. Only update checks and downloads use it.
    pub(crate) update_route: String,
    /// Windows' RedirectionGuard is on for every program on this PC (a policy): the copy Iris
    /// started again through the desktop shell still had it, so later starts don't try that
    /// (`platform/src/windows/redirection_guard.rs`). Cleared by a start without it. Per machine:
    /// not exported.
    pub(crate) redirection_guard_by_policy: bool,
    /// The AppUserModelID Iris last gave the user's pinned shortcuts to it (#589,
    /// `platform/src/windows/app_id.rs`); done again only for another ID. Per machine: not
    /// exported.
    pub(crate) taskbar_pins_id: Option<String>,
    /// What's new (`whats_new.rs`): open it after an update, and the version it last saw (`None`
    /// before Iris 0.4 recorded it).
    pub(crate) whats_new_auto: bool,
    pub(crate) whats_new_seen: Option<String>,
    /// "Open with": the apps (exe paths) the user added.
    pub(crate) open_with_extra: Vec<PathBuf>,
    /// Start in the background at Windows sign-in, via a shortcut in the Startup folder (no registry).
    pub(crate) autostart: bool,
    /// A shortcut in the Start menu (`%APPDATA%\Microsoft\Windows\Start Menu\Programs\Arke.lnk`),
    /// rewritten at every start so it follows a moved exe. No registry.
    pub(crate) start_menu: bool,
    /// The first-run card offering the Start menu shortcut was answered or dismissed.
    pub(crate) start_menu_offered: bool,
    /// The setup guide (`workspace/welcome.rs`) was finished or skipped, so a first run doesn't
    /// show it again; it still opens from Settings › About and the command palette.
    pub(crate) onboarding_done: bool,
    /// What's new has shown, once, the entry offering the setup guide to someone who updated.
    pub(crate) onboarding_offered: bool,
    /// Which file-format shortcuts search and the launcher offer.
    pub(crate) search_industry: crate::search_formats::Industry,
    /// The user-defined shortcuts, encoded as a file-format search group.
    pub(crate) search_custom_formats: String,
    /// The tabs of the window used last (the first of `session_windows`), which versions before
    /// 0.7 read as the whole last session.
    pub(crate) session: Session,
    /// Every window open when Iris last quit, the one used last first, for "New windows open to:
    /// Last tabs" (`session.rs`).
    pub(crate) session_windows: Vec<SessionWindow>,
    /// Last window position and size.
    pub(crate) window: Option<WindowPlace>,
    /// Last position and size of the Properties window.
    pub(crate) properties_window: Option<PropertiesPlace>,
    /// Keys this version doesn't know, such as a later version's settings: kept and written back
    /// as they were, so those settings survive going back to this version and forward again.
    /// Never holds [`HANDLED_KEYS`] (see [`unhandled_keys`]).
    #[serde(flatten, deserialize_with = "unhandled_keys")]
    pub(crate) other: serde_json::Map<String, serde_json::Value>,
}

impl Default for Settings {
    #[expect(clippy::too_many_lines, reason = "one line per setting")]
    fn default() -> Self {
        Self {
            version: SETTINGS_VERSION,
            pinned: Vec::new(),
            favorites: None,
            quick_access_seen: None,
            recycle_pinned: true,
            recent: Vec::new(),
            home_pinned_files: Vec::new(),
            recent_exclusions: Vec::new(),
            home_recent_width: crate::home::RECENT_WIDTH_DEFAULT,
            home_show_folders: None,
            home_show_recent: true,
            home_show_files: true,
            home_collapsed: 0,
            batch_rename_templates: std::collections::BTreeMap::default(),
            tab_layout: TabLayout::default(),
            one_tab_per_folder: true,
            bitlocker_in_iris: None,
            new_tab: NewTabAction::default(),
            new_tab_folder: String::new(),
            start_folder: String::new(),
            archives_as_folders: true,
            last_tab: LastTabAction::default(),
            density: Density::default(),
            preview_pane: false,
            external_preview: String::new(),
            external_preview_switch: String::new(),
            search_default: crate::explorer::scope::Scope::default(),
            global_search: true,
            #[cfg(feature = "plugins")]
            plugins: crate::plugins::Preferences::default(),
            #[cfg(not(feature = "plugins"))]
            plugins: serde_json::Value::Null,
            search_network: Vec::new(),
            search_network_auto: true,
            search_network_excluded: Vec::new(),
            search_skipped_drives: Vec::new(),
            search_excluded: Vec::new(),
            volume_index: VolumeIndex::default(),
            search_index_updates: IndexUpdates::default(),
            search_skip_build_dirs: false,
            search_spelling: iris_core::SearchSpelling::Pinyin,
            pinyin_matching: false,
            japanese_matching: false,
            korean_matching: false,
            search_history: true,
            net_places: Vec::new(),
            remote_places: Vec::new(),
            insecure_http: Vec::new(),
            place_names: crate::place_names::Names::new(),
            favorite_names: crate::place_names::Names::new(),
            favorite_icons: std::collections::BTreeMap::new(),
            theme: ThemeMode::default(),
            animations: None,
            accent: Accent::default(),
            tint: Tint::default(),
            tint_strength: 100,
            material: Material::default(),
            dark_shade: DarkShade::default(),
            sidebar_collapsed: false,
            vertical_sidebar_collapsed: None,
            sidebar_peek: true,
            sidebar_follow: false,
            collapsed_sections: Vec::new(),
            hidden_sections: Vec::new(),
            sidebar_section_order: Vec::new(),
            toolbar_order: Vec::new(),
            toolbar_hidden: Vec::new(),
            toolbar_address_actions: Vec::new(),
            font: String::new(),
            system_text: false,
            font_weight: 400,
            drive_order: Vec::new(),
            hidden_drives: Vec::new(),
            background_image: None,
            background_opacity: 20,
            ui_scale: 100,
            sidebar_width: 0.,
            sidebar_split: 0.,
            show_hidden: false,
            start_location: StartLocation::default(),
            restore_searches: false,
            show_extensions: true,
            show_thumbnails: true,
            network_thumbnails: false,
            sort_by: SortBy::default(),
            sort_descending: false,
            folders: FolderOrder::default(),
            default_view: ViewMode::default(),
            default_icon_size: crate::explorer::IconSize::default(),
            remember_folder_views: true,
            inherit_folder_view: false,
            keep_running: true,
            launcher_hotkey: DEFAULT_LAUNCHER_HOTKEY,
            launcher_enabled: true,
            launcher_custom_key: String::new(),
            launcher_results: LauncherResults::default(),
            launcher_display: None,
            launcher_excluded: Vec::new(),
            launcher_query_pins: std::collections::BTreeMap::new(),
            favorite_groups: Vec::new(),
            open_folders_in_iris: false,
            win_e_opens_iris: false,
            single_window: true,
            nav_scope: NavScope::AcrossTabs,
            swipe_nav: true,
            swipe_reversed: false,
            swipe_sensitivity: SwipeSensitivity::default(),
            swipe_right_action: default_swipe_right_action(),
            swipe_left_action: default_swipe_left_action(),
            pinch_zoom: true,
            mouse_gestures: true,
            mouse_gestures_on_items: false,
            mouse_gesture_bindings: default_mouse_gesture_bindings(),
            fast_recycle: true,
            fast_copy: true,
            fast_create: true,
            language: Language::default(),
            drag_default: crate::explorer::drop_policy::DragDefault::Explorer,
            confirm_recycle: false,
            warn_extension_change: true,
            queue_same_drive: true,
            verify_copies: false,
            external_copy: String::new(),
            double_click_up: false,
            folder_sizes: true,
            folder_size_policy: SizePolicy::default(),
            office_preview: None,
            hide_dotfiles: false,
            show_protected: false,
            single_click: false,
            point_to_select: true,
            full_dates: false,
            date_format: None,
            show_modified: true,
            show_created: false,
            column_widths: ColumnWidths::default(),
            preview_width: None,
            preview_split: None,
            column_view_widths: ColumnViewWidths::default(),
            show_type: true,
            show_size: true,
            show_extension: false,
            show_attributes: false,
            show_link_target: false,
            show_bitrate: false,
            status_marks: false,
            column_order: Vec::new(),
            decimal_sizes: false,
            size_format: None,
            tray_icon: true,
            menu_hidden: Vec::new(),
            expand_more_options: false,
            more_options_rows: std::collections::BTreeMap::default(),
            menu_groups: std::collections::BTreeMap::default(),
            menu_icons: vec![],
            own_commands: vec![],
            menu_order: Vec::new(),
            menu_pinned: Vec::new(),
            menu_pin_verbs: std::collections::BTreeMap::new(),
            menu_pin_owners: std::collections::BTreeMap::new(),
            menu_pin_types: std::collections::BTreeMap::new(),
            menu_pin_seen: std::collections::BTreeMap::new(),
            pin_hint_seen: false,
            inline_pin_hint_seen: false,
            mft_list: std::collections::BTreeMap::new(),
            shortcuts: std::collections::BTreeMap::new(),
            recent_commands: Vec::new(),
            update_channel_choice: None,
            update_auto: true,
            update_dismissed: None,
            update_route: String::new(),
            redirection_guard_by_policy: false,
            taskbar_pins_id: None,
            whats_new_auto: true,
            whats_new_seen: None,
            open_with_extra: Vec::new(),
            show_checkboxes: None,
            status_chip: true,
            group_rows: false,
            details_tree: false,
            autostart: false,
            start_menu: false,
            start_menu_offered: false,
            onboarding_done: false,
            onboarding_offered: false,
            search_industry: crate::search_formats::Industry::default(),
            search_custom_formats: String::new(),
            session: Session::default(),
            session_windows: Vec::new(),
            window: None,
            properties_window: None,
            other: serde_json::Map::new(),
        }
    }
}

/// Max entries in the sidebar Network section.
const NET_PLACES_MAX: usize = 6;

impl Settings {
    /// Whether to show selection checkboxes in file views.
    pub(crate) fn item_checkboxes(&self) -> bool {
        self.show_checkboxes
            .unwrap_or_else(crate::platform::sys::system_item_checkboxes)
    }

    /// Whether to use the installed Office preview handler for local documents.
    pub(crate) fn use_office_preview(&self) -> bool {
        self.office_preview
            .unwrap_or_else(crate::explorer::preview::office_preview_installed)
    }

    /// Active date/time format (`None` migrates from legacy `full_dates`: `true` -> `IsoLocal`,
    /// `false` -> `Auto` following Windows regional settings).
    pub(crate) fn effective_date_format(&self) -> iris_core::format::DateTimeFormat {
        self.date_format.unwrap_or(if self.full_dates {
            iris_core::format::DateTimeFormat::IsoLocal
        } else {
            iris_core::format::DateTimeFormat::Auto
        })
    }

    /// Active file size display mode (`None` falls back to legacy `decimal_sizes`).
    pub(crate) fn effective_size_format(&self) -> iris_core::format::SizeFormat {
        self.size_format.unwrap_or(if self.decimal_sizes {
            iris_core::format::SizeFormat::Decimal
        } else {
            iris_core::format::SizeFormat::Binary
        })
    }

    /// Default sort from settings.
    pub(crate) fn default_sort(&self) -> SortSpec {
        SortSpec::by(
            self.sort_by.column(),
            !self.sort_descending,
            self.folders == FolderOrder::Mixed,
        )
        .with_always_first(self.folders == FolderOrder::AlwaysFirst)
    }

    pub(crate) fn remember(&mut self, path: &Path) {
        if self.recent.first().map(PathBuf::as_path) == Some(path) {
            return;
        }
        self.recent.retain(|p| p != path);
        self.recent.insert(0, path.to_path_buf());
        self.recent.truncate(RECENT_MAX);
    }

    /// Records the share root of a network location that was opened. Only real SMB servers: WSL
    /// distros and localhost already have their own place under This PC.
    pub(crate) fn remember_share(&mut self, path: &Path) {
        if iris_core::net::server_of(path).is_none() {
            return;
        }
        let Some(share) = iris_core::net::share_root(path) else {
            return;
        };
        if self.net_places.first() == Some(&share) {
            return;
        }
        self.net_places
            .retain(|p| !iris_core::path::same(p, &share));
        self.net_places.insert(0, share);
        self.net_places.truncate(NET_PLACES_MAX);
    }

    pub(crate) fn forget_share(&mut self, share: &Path) {
        self.net_places.retain(|p| p != share);
        self.place_names.remove(&crate::place_names::key(share));
    }

    /// Adds or updates a saved remote location (same URL replaces), newest first.
    pub(crate) fn save_remote_place(&mut self, mut place: RemotePlace) {
        let saved = self.remote_places.iter().position(|p| p.url == place.url);
        let saved = saved.map(|ix| self.remote_places.remove(ix));
        place.keep_unknown_keys_of(saved.as_ref());
        self.remote_places.retain(|p| p.url != place.url);
        self.remote_places.insert(0, place);
    }

    pub(crate) fn forget_remote_place(&mut self, url: &Path) {
        self.remote_places.retain(|p| p.url != url);
        self.place_names.remove(&crate::place_names::key(url));
    }

    /// Allows or takes back plain-http sign-in for a server (`origin`, see `RemoteUrl::origin`).
    pub(crate) fn set_insecure_http(&mut self, origin: &str, allowed: bool) {
        self.insecure_http.retain(|o| o != origin);
        if allowed {
            self.insecure_http.push(origin.to_owned());
        }
    }

    /// Folders on the tiles: the custom list, or the known folders (excluding the profile folder itself).
    pub(crate) fn tiles(&self, places: &[crate::shell::Place]) -> Vec<PathBuf> {
        use crate::shell::{KnownFolder, PlaceKind};
        match &self.favorites {
            Some(list) => list.clone(),
            None => places
                .iter()
                .filter(|p| matches!(p.kind, PlaceKind::Folder(kf) if kf != KnownFolder::Profile))
                .map(|p| p.path.clone())
                .take(FAVORITES_MAX)
                .collect(),
        }
    }

    /// Sidebar order, including the favorites also shown on Home and the sidebar-only entries.
    pub(crate) fn favorite_rows(&self, places: &[crate::shell::Place]) -> Vec<PathBuf> {
        let mut paths = self.tiles(places);
        let mut seen: std::collections::HashSet<_> = paths
            .iter()
            .map(|path| iris_core::path::key(path))
            .collect();
        paths.extend(
            self.pinned
                .iter()
                .filter(|path| seen.insert(iris_core::path::key(path)))
                .cloned(),
        );
        paths
    }

    fn place_favorite_row(
        &mut self,
        path: &Path,
        at: usize,
        insert: bool,
        places: &[crate::shell::Place],
    ) -> usize {
        let mut paths = self.favorite_rows(places);
        let mut home_count = self.tiles(places).len();
        let from = paths
            .iter()
            .position(|item| iris_core::path::same(item, path));
        let at = match from {
            Some(from) => {
                paths.remove(from);
                if insert && from < at { at - 1 } else { at }
            }
            None if insert => {
                if at <= home_count && home_count < FAVORITES_MAX {
                    home_count += 1;
                }
                at
            }
            None => return at,
        };
        let at = at.min(paths.len());
        paths.insert(at, path.to_path_buf());
        self.pinned = paths.split_off(home_count.min(paths.len()));
        self.favorites = Some(paths);
        at
    }

    /// Whether the folder is pinned, on the tiles, in the list or in a group.
    pub(crate) fn drive_rank(&self, path: &Path) -> usize {
        self.drive_order
            .iter()
            .position(|p| p == path)
            .unwrap_or(usize::MAX)
    }
    pub(crate) fn sidebar_places<'a>(
        &self,
        places: &'a [crate::shell::Place],
    ) -> std::borrow::Cow<'a, [crate::shell::Place]> {
        if self.drive_order.is_empty() && self.hidden_drives.is_empty() {
            return std::borrow::Cow::Borrowed(places);
        }
        let drive =
            |p: &crate::shell::Place| matches!(p.kind, crate::shell::PlaceKind::Drive { .. });
        let mut visible: Vec<_> = places
            .iter()
            .filter(|p| !drive(p) || !self.hidden_drives.contains(&p.path))
            .cloned()
            .collect();
        let mut drives: Vec<_> = visible.iter().filter(|p| drive(p)).cloned().collect();
        drives.sort_by_key(|p| self.drive_rank(&p.path));
        for (slot, p) in visible.iter_mut().filter(|p| drive(p)).zip(drives) {
            *slot = p;
        }
        std::borrow::Cow::Owned(visible)
    }

    pub(crate) fn program_favorite(&self, path: &Path, places: &[crate::shell::Place]) -> bool {
        path.is_absolute()
            && path
                .file_name()
                .is_some_and(|name| crate::explorer::runs_dropped_files(&name.to_string_lossy()))
            && self.is_pinned(path, places)
    }

    pub(crate) fn is_pinned(&self, path: &Path, places: &[crate::shell::Place]) -> bool {
        self.pinned.iter().any(|p| p == path)
            || self.tiles(places).iter().any(|p| p == path)
            || self.favorite_group_of(path).is_some()
    }

    /// The group a favorite is in, if any.
    pub(crate) fn favorite_group_of(&self, path: &Path) -> Option<&str> {
        self.favorite_groups
            .iter()
            .find(|g| g.folders.iter().any(|p| iris_core::path::same(p, path)))
            .map(|g| g.name.as_str())
    }

    /// Adds an empty group named `name` (trimmed) unless it is empty or exists. Returns the name
    /// to select, an existing group's spelling included.
    pub(crate) fn create_favorite_group(&mut self, name: &str) -> Option<String> {
        let name: String = name
            .chars()
            .filter(|c| !c.is_control())
            .collect::<String>()
            .trim()
            .chars()
            .take(crate::place_names::NAME_MAX)
            .collect();
        if name.is_empty() {
            return None;
        }
        if let Some(existing) = self
            .favorite_groups
            .iter()
            .find(|g| g.name.eq_ignore_ascii_case(&name))
        {
            return Some(existing.name.clone());
        }
        self.favorite_groups.push(FavoriteGroup {
            name: name.clone(),
            folders: Vec::new(),
            color: None,
        });
        Some(name)
    }

    /// Deletes a named favorite group (if it exists).
    pub(crate) fn remove_favorite_group(&mut self, name: &str) {
        let name = name.trim();
        self.favorite_groups
            .retain(|g| !g.name.eq_ignore_ascii_case(name));
    }

    /// The favorite's name and place in one go (the bookmark popover's Done): `name` is its
    /// name in the sidebar (empty brings the default back); `group` the group it belongs to, or
    /// `None` for the favorites themselves (tiles, or the list when they are full).
    pub(crate) fn set_favorite_bookmark(
        &mut self,
        path: &Path,
        name: &str,
        group: Option<&str>,
        places: &[crate::shell::Place],
    ) {
        let default = places.iter().find(|p| p.path == path).map_or_else(
            || {
                path.file_name().map_or_else(
                    || path.display().to_string(),
                    |n| n.to_string_lossy().into_owned(),
                )
            },
            |p| crate::place_names::place_label(&self.place_names, p),
        );
        self.rename_favorite(path, name, &default);
        for g in &mut self.favorite_groups {
            g.folders.retain(|p| !iris_core::path::same(p, path));
        }
        let group = group.map(str::trim).filter(|g| !g.is_empty());
        if let Some(group) = group {
            let tiles = self.tiles(places);
            if tiles.iter().any(|p| p == path) {
                self.favorites = Some(tiles.into_iter().filter(|p| p != path).collect());
            }
            self.pinned.retain(|p| p != path);
            let name = self.create_favorite_group(group);
            if let Some(found) = name.and_then(|name| {
                self.favorite_groups
                    .iter_mut()
                    .find(|g| g.name.eq_ignore_ascii_case(&name))
            }) {
                found.folders.push(path.to_path_buf());
            }
        } else if !self.pinned.iter().any(|p| p == path)
            && !self.tiles(places).iter().any(|p| p == path)
        {
            self.pin(path, places);
        }
    }

    /// Where `target` stands among the results pinned to the top for the search text `query`.
    pub(crate) fn launcher_query_pin_rank(&self, query: &str, target: &str) -> Option<usize> {
        self.launcher_query_pins
            .get(&query.trim().to_lowercase())?
            .iter()
            .position(|key| key == target)
    }

    /// Pins `target` to the top of the results for `query`, or takes it off again. Returns
    /// whether it is pinned now (nothing is pinned for an empty search text).
    pub(crate) fn toggle_launcher_query_pin(&mut self, query: &str, target: &str) -> bool {
        let query = query.trim().to_lowercase();
        if query.is_empty() {
            return false;
        }
        let pins = self.launcher_query_pins.entry(query.clone()).or_default();
        if let Some(at) = pins.iter().position(|key| key == target) {
            pins.remove(at);
            if pins.is_empty() {
                self.launcher_query_pins.remove(&query);
            }
            return false;
        }
        pins.insert(0, target.to_owned());
        true
    }

    /// Pins to the tiles if there is room, otherwise to the list. Already pinned folders stay put. Returns where it went.
    pub(crate) fn pin(&mut self, path: &Path, places: &[crate::shell::Place]) -> PinPlace {
        if self.is_pinned(path, places) {
            return PinPlace::Already;
        }
        let mut tiles = self.tiles(places);
        if tiles.len() < FAVORITES_MAX {
            tiles.push(path.to_path_buf());
            self.favorites = Some(tiles);
            PinPlace::Tiles
        } else {
            self.pinned.push(path.to_path_buf());
            PinPlace::List
        }
    }

    /// Drags a pinned folder to `slot`: reorders within an area, moves across areas.
    /// Dropping a list entry on full tiles swaps it with that tile (the displaced tile takes its list slot).
    pub(crate) fn place_pin(&mut self, path: &Path, slot: PinSlot, places: &[crate::shell::Place]) {
        if let PinSlot::Row(at) = slot {
            self.place_favorite_row(path, at, false, places);
            return;
        }
        let mut tiles = self.tiles(places);
        let mut list = self.pinned.clone();
        let in_tiles = tiles.iter().position(|p| p == path);
        let in_list = list.iter().position(|p| p == path);
        match (slot, in_tiles, in_list) {
            (PinSlot::Tile(to), Some(from), _) => {
                let moved = tiles.remove(from);
                tiles.insert(to.min(tiles.len()), moved);
            }
            (PinSlot::Tile(to), None, Some(from)) => {
                let moved = list.remove(from);
                if tiles.len() >= FAVORITES_MAX {
                    let to = to.min(tiles.len() - 1);
                    let bumped = std::mem::replace(&mut tiles[to], moved);
                    list.insert(from, bumped);
                } else {
                    tiles.insert(to.min(tiles.len()), moved);
                }
            }
            (PinSlot::List(to), _, Some(from)) => {
                let moved = list.remove(from);
                list.insert(to.min(list.len()), moved);
            }
            (PinSlot::List(to), Some(from), None) => {
                let moved = tiles.remove(from);
                list.insert(to.min(list.len()), moved);
            }
            // Unpinned folders cannot be added by dragging.
            _ => return,
        }
        self.favorites = Some(tiles);
        self.pinned = list;
    }

    /// Puts a folder in at `slot`, an insertion point (a tile or list index, past the end means
    /// last), whether or not it was pinned: one already on the tiles or in the list moves there.
    /// On full tiles the last other tile makes room, going to the top of the list. Returns where
    /// the folder ended up.
    pub(crate) fn insert_pin(
        &mut self,
        path: &Path,
        slot: PinSlot,
        places: &[crate::shell::Place],
    ) -> PinSlot {
        if let PinSlot::Row(at) = slot {
            return PinSlot::Row(self.place_favorite_row(path, at, true, places));
        }
        let mut tiles = self.tiles(places);
        let mut list = self.pinned.clone();
        // Takes the folder out of `items`; `at` counted with it still there.
        let take = |items: &mut Vec<PathBuf>, at: usize| -> usize {
            match items.iter().position(|p| p == path) {
                Some(from) => {
                    items.remove(from);
                    if from < at { at - 1 } else { at }
                }
                None => at,
            }
        };
        let landed = match slot {
            PinSlot::Tile(at) => {
                let at = take(&mut tiles, at).min(tiles.len());
                list.retain(|p| p != path);
                tiles.insert(at, path.to_path_buf());
                if tiles.len() > FAVORITES_MAX
                    && let Some(last) = tiles.iter().rposition(|p| p != path)
                {
                    list.insert(0, tiles.remove(last));
                }
                PinSlot::Tile(tiles.iter().position(|p| p == path).unwrap_or(at))
            }
            PinSlot::List(at) => {
                let at = take(&mut list, at).min(list.len());
                tiles.retain(|p| p != path);
                list.insert(at, path.to_path_buf());
                PinSlot::List(at)
            }
            PinSlot::Row(_) => unreachable!("row insertion is handled above"),
        };
        self.favorites = Some(tiles);
        self.pinned = list;
        landed
    }

    /// Unpins, from the tiles or the list. The name the user gave it goes with it.
    pub(crate) fn unpin(&mut self, path: &Path, places: &[crate::shell::Place]) {
        let tiles = self.tiles(places);
        if tiles.iter().any(|p| p == path) {
            self.favorites = Some(tiles.into_iter().filter(|p| p != path).collect());
        }
        self.pinned.retain(|p| p != path);
        for g in &mut self.favorite_groups {
            g.folders.retain(|p| !iris_core::path::same(p, path));
        }
        self.favorite_names.remove(&crate::place_names::key(path));
        self.favorite_icons.remove(&crate::place_names::key(path));
    }

    /// Custom Iris-only folder color for `path`, inherited from the user-created group holding it.
    /// Default favorites never have custom colors.
    pub(crate) fn favorite_color(&self, path: &Path) -> Option<u32> {
        self.favorite_groups
            .iter()
            .find(|g| g.folders.iter().any(|p| iris_core::path::same(p, path)))
            .and_then(FavoriteGroup::parsed_color)
    }

    /// Custom Iris-only color configured on user-created group `group_name`, if any (`0xRRGGBB`).
    pub(crate) fn favorite_group_color(&self, group_name: &str) -> Option<u32> {
        self.favorite_groups
            .iter()
            .find(|g| g.name.eq_ignore_ascii_case(group_name))
            .and_then(FavoriteGroup::parsed_color)
    }

    /// Sets or clears (`None`) the Iris-only color on user-created group `group_name`.
    pub(crate) fn set_favorite_group_color(&mut self, group_name: &str, color: Option<u32>) {
        if let Some(group) = self
            .favorite_groups
            .iter_mut()
            .find(|g| g.name.eq_ignore_ascii_case(group_name))
        {
            group.color = color.map(|rgb| Accent::hex(rgb).to_ascii_lowercase());
        }
    }

    /// Finds the configured action for a mouse gesture stroke (e.g. `"R"`, `"DR"`).
    pub(crate) fn mouse_gesture_action(&self, stroke: &str) -> Option<&GestureAction> {
        self.mouse_gesture_bindings
            .iter()
            .find(|b| b.stroke.eq_ignore_ascii_case(stroke) && b.action != GestureAction::None)
            .map(|b| &b.action)
    }

    /// Pins or unpins. Returns where the pin went, or `None` when unpinned.
    pub(crate) fn toggle_pin(
        &mut self,
        path: &Path,
        places: &[crate::shell::Place],
    ) -> Option<PinPlace> {
        if self.is_pinned(path, places) {
            self.unpin(path, places);
            None
        } else {
            Some(self.pin(path, places))
        }
    }

    /// Moves a tile to the front of the list below.
    pub(crate) fn move_to_list(&mut self, path: &Path, places: &[crate::shell::Place]) {
        let tiles = self.tiles(places);
        if !tiles.iter().any(|p| p == path) {
            return;
        }
        self.favorites = Some(tiles.into_iter().filter(|p| p != path).collect());
        self.pinned.retain(|p| p != path);
        self.pinned.insert(0, path.to_path_buf());
    }

    /// Moves a list entry to the last tile. Returns `false` and does nothing if the tiles are full.
    pub(crate) fn move_to_tiles(&mut self, path: &Path, places: &[crate::shell::Place]) -> bool {
        let mut tiles = self.tiles(places);
        if tiles.iter().any(|p| p == path) {
            return true;
        }
        if tiles.len() >= FAVORITES_MAX {
            return false;
        }
        self.pinned.retain(|p| p != path);
        tiles.push(path.to_path_buf());
        self.favorites = Some(tiles);
        true
    }
}

pub(crate) struct SettingsStore {
    pub(crate) settings: Settings,
    /// The settings file has been read; defaults are used until then.
    pub(crate) loaded: bool,
    /// Last folder before the previous exit (first recent entry at load time), for "Open at last location".
    pub(crate) last_session_folder: Option<PathBuf>,
    /// There was no settings file at startup: Iris runs for the first time with this profile.
    pub(crate) first_run: bool,
    path: Option<PathBuf>,
    save_task: Option<Task<()>>,
    session_task: Option<Task<()>>,
    /// Changes made so far; each write says which change it holds (see [`save_change`]).
    changes: u64,
    /// The newest change written to the file so far (see [`save_change`]).
    written: Arc<parking_lot::Mutex<u64>>,
    _quit: Option<Subscription>,
}

pub(crate) struct GlobalSettings(pub(crate) Entity<SettingsStore>);

impl Global for GlobalSettings {}

impl SettingsStore {
    /// Creates the global settings and reads the file in the background. With `path` `None` it is memory only (tests).
    pub(crate) fn init(path: Option<PathBuf>, cx: &mut App) -> Entity<Self> {
        let store = Self::unread(path.clone(), cx);
        // Tests compare whole menus: the one-time line in More options is left to its own test.
        #[cfg(test)]
        store.update(cx, |s, _| s.settings.pin_hint_seen = true);
        if let Some(path) = path {
            let (tx, rx) = flume::bounded::<(Settings, bool)>(1);
            let spawned = std::thread::Builder::new()
                .name("settings-load".into())
                .spawn(move || {
                    // No file (first run) still has to report "loaded" with defaults, otherwise nothing is saved until the next launch.
                    let _ = tx.send(read_at_start(&path));
                });
            if spawned.is_ok() {
                // Wait briefly. The UI thread does not touch the file, it only waits for the background result.
                if let Ok((loaded, first_run)) = rx.recv_timeout(STARTUP_WAIT) {
                    store.update(cx, |store, cx| {
                        store.first_run = first_run;
                        store.merge_loaded(loaded, cx);
                    });
                    return store;
                }
                let weak = store.downgrade();
                cx.spawn(async move |cx| {
                    if let Ok((loaded, first_run)) = rx.recv_async().await {
                        let _ = weak.update(cx, |store, cx| {
                            store.first_run = first_run;
                            store.merge_loaded(loaded, cx);
                        });
                    }
                })
                .detach();
            }
        }
        store
    }

    /// The global settings on `path`, at the defaults until the file is read.
    fn unread(path: Option<PathBuf>, cx: &mut App) -> Entity<Self> {
        let store = cx.new(|cx| Self {
            settings: Settings::default(),
            loaded: false,
            last_session_folder: None,
            first_run: false,
            _quit: path
                .is_some()
                .then(|| cx.on_app_quit(Self::save_before_quit)),
            path,
            save_task: None,
            session_task: None,
            changes: 0,
            written: Arc::default(),
        });
        cx.set_global(GlobalSettings(store.clone()));
        store
    }

    /// Settings on `path` whose file is read only when the test calls [`Self::finish_reading`]
    /// (a slow disk).
    #[cfg(test)]
    pub(crate) fn reading_slowly(path: PathBuf, cx: &mut App) -> Entity<Self> {
        Self::unread(Some(path), cx)
    }

    /// The file read at last for [`Self::reading_slowly`].
    #[cfg(test)]
    pub(crate) fn finish_reading(&mut self, path: &Path, cx: &mut Context<Self>) {
        let loaded = load(path).unwrap_or_default();
        self.merge_loaded(loaded, cx);
    }

    /// Global settings. Creates a memory-only copy when not initialized (unit tests).
    pub(crate) fn global(cx: &mut App) -> Entity<Self> {
        match cx.try_global::<GlobalSettings>() {
            Some(g) => g.0.clone(),
            None => Self::init(None, cx),
        }
    }

    /// Global settings if they were set up, for callers that can't create them.
    pub(crate) fn try_global(cx: &App) -> Option<Entity<Self>> {
        cx.try_global::<GlobalSettings>().map(|g| g.0.clone())
    }

    /// Applies the loaded file, keeping folders visited in the few milliseconds since startup, and
    /// writes it if that added any.
    fn merge_loaded(&mut self, mut loaded: Settings, cx: &mut Context<Self>) {
        self.loaded = true;
        self.last_session_folder = loaded.recent.first().cloned();
        let file = loaded.clone();
        // What this start found out about RedirectionGuard, written like any change.
        loaded.redirection_guard_by_policy =
            crate::platform::sys::remembered_redirection_policy(loaded.redirection_guard_by_policy);
        for path in self.settings.recent.iter().rev() {
            loaded.remember(path);
        }
        let merged = loaded != file;
        self.settings = loaded;
        cx.notify();
        if merged {
            self.schedule_save(cx);
        }
    }

    /// Pretends the settings file was read (tests use memory-only settings).
    #[cfg(test)]
    pub(crate) fn mark_loaded(&mut self, cx: &mut Context<Self>) {
        self.loaded = true;
        cx.notify();
    }

    /// Changes settings: applies now, writes the file in the background shortly after. Until the
    /// file is read only memory changes: a write then would replace the user's settings with the
    /// defaults (the folders visited meanwhile are kept by [`Self::merge_loaded`]).
    pub(crate) fn update(&mut self, f: impl FnOnce(&mut Settings), cx: &mut Context<Self>) {
        let before = self.settings.clone();
        f(&mut self.settings);
        if self.settings == before {
            return;
        }
        cx.notify();
        if self.loaded {
            self.schedule_save(cx);
        }
    }

    /// Writes the settings shortly, as one write with any change that follows.
    fn schedule_save(&mut self, cx: &mut Context<Self>) {
        self.session_task = None;
        self.schedule_write(false, cx);
    }

    // Keep the single settings file for compatibility. Session churn can be
    // coalesced longer without postponing a pending preferences write.
    pub(crate) fn update_session(&mut self, f: impl FnOnce(&mut Settings), cx: &mut Context<Self>) {
        let before = (
            self.settings.session.clone(),
            self.settings.session_windows.clone(),
        );
        f(&mut self.settings);
        if self.settings.session == before.0 && self.settings.session_windows == before.1 {
            return;
        }
        cx.notify();
        if self.loaded {
            self.schedule_write(true, cx);
        }
    }
    fn schedule_write(&mut self, session: bool, cx: &mut Context<Self>) {
        let Some(path) = self.path.clone() else {
            return;
        };
        self.changes += 1;
        let written = Arc::clone(&self.written);
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(if session {
                    Duration::from_secs(2)
                } else {
                    SAVE_DELAY
                })
                .await;
            let Ok((snapshot, change)) =
                this.read_with(cx, |store, _| (store.settings.clone(), store.changes))
            else {
                return;
            };
            let _ = std::thread::Builder::new()
                .name("settings-save".into())
                .spawn(move || save_change(&path, &snapshot, change, &written));
        });
        // A newer change replaces the pending write.
        if session {
            self.session_task = Some(task);
        } else {
            self.save_task = Some(task);
        }
    }

    /// Quitting (the notification area's Quit, the last window closing) within the write delay of
    /// a change, such as a window closed just before: write it now instead of losing it. Nothing
    /// before the file is read, which would write the defaults.
    fn save_before_quit(&mut self, cx: &mut Context<Self>) -> impl Future<Output = ()> + use<> {
        let pending = self
            .path
            .clone()
            .filter(|_| {
                self.loaded
                    && (self.save_task.take().is_some() | self.session_task.take().is_some())
            })
            .map(|path| (path, self.settings.clone(), self.changes));
        let written = Arc::clone(&self.written);
        let background = cx.background_executor().clone();
        async move {
            if let Some((path, settings, change)) = pending {
                background
                    .spawn(async move { save_change(&path, &settings, change, &written) })
                    .await;
            }
        }
    }
}

/// Writes the settings as of change number `change`, unless a newer change is already written
/// (`written`): a write of an older one that finishes later is skipped, so the write at quit is
/// never overwritten by one that started before it.
fn save_change(path: &Path, settings: &Settings, change: u64, written: &parking_lot::Mutex<u64>) {
    let mut written = written.lock();
    if change <= *written {
        return;
    }
    match save(path, settings) {
        Ok(()) => *written = change,
        Err(err) => log::warn!("failed to write settings {}: {err}", path.display()),
    }
}

/// `%APPDATA%\Iris\settings.json` (string handling only).
pub(crate) fn default_path() -> Option<PathBuf> {
    crate::paths::settings_file()
}

/// Turns "Open folders in Iris" off in the settings file (for `--restore-explorer`, which runs
/// without the UI). A missing file counts as off; an unreadable one is left untouched.
pub(crate) fn turn_off_takeover(path: &Path) -> bool {
    if !path.exists() {
        return true;
    }
    let Some(mut settings) = load(path) else {
        return false;
    };
    if !settings.open_folders_in_iris {
        return true;
    }
    settings.open_folders_in_iris = false;
    save(path, &settings).is_ok()
}

/// The "Win+E and the File Explorer icon open Iris too" switch, read straight from the settings
/// file before anything else starts (the folder handler deciding where Home goes). Off when the
/// file is missing or unreadable; nothing is written.
pub(crate) fn home_opens_arke() -> bool {
    default_path()
        .and_then(|path| std::fs::read(path).ok())
        .is_some_and(|bytes| {
            switch(&bytes, "open_folders_in_iris") && switch(&bytes, "win_e_opens_iris")
        })
}

/// `redirection_guard_by_policy`, read straight from the settings file like [`home_opens_arke`]:
/// startup decides with it before the settings are loaded, and only when RedirectionGuard is on.
pub(crate) fn redirection_guard_by_policy() -> bool {
    file_switch("redirection_guard_by_policy")
}

/// One on/off setting from the settings file, without loading the rest. Off when the file is
/// missing or unreadable.
fn file_switch(key: &str) -> bool {
    default_path()
        .and_then(|path| std::fs::read(path).ok())
        .is_some_and(|bytes| switch(&bytes, key))
}

fn switch(bytes: &[u8], key: &str) -> bool {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    serde_json::from_slice::<serde_json::Value>(bytes)
        .ok()
        .and_then(|v| {
            v.get(key)
                .or_else(|| {
                    RENAMED_SETTINGS
                        .iter()
                        .find(|(_, new)| *new == key)
                        .and_then(|(old, _)| v.get(old))
                })
                .and_then(serde_json::Value::as_bool)
        })
        .unwrap_or(false)
}

/// The settings in the file at `path`; `None` when it is missing or can't be read. Not for the UI
/// thread.
pub(crate) fn load(path: &Path) -> Option<Settings> {
    let bytes = std::fs::read(path).ok()?;
    parse_settings(&bytes, path)
}

/// A file held by another process isn't a first run. An unreadable file must
/// be backed up before any repaired settings can be written over it.
fn read_at_start(path: &Path) -> (Settings, bool) {
    let bytes = match crate::profile_io::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Settings::default(), true),
        Err(e) => {
            log::warn!("settings temporarily unavailable: {e}");
            return (Settings::default(), false);
        }
    };
    let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes);
    if let Ok(settings) = decode(bytes) {
        return (settings, false);
    }
    if keep_unreadable(path).is_none() {
        crate::profile_io::protect(path);
    }
    (recover_fields(bytes).unwrap_or_default(), false)
}

// Only the error path probes individual fields. Keep the original object for
// migrations and unknown keys. Never try to reconstruct a malformed document.
fn recover_fields(bytes: &[u8]) -> Option<Settings> {
    use serde_json::{Map, Value};
    let Value::Object(mut object) = serde_json::from_slice(bytes).ok()? else {
        return None;
    };
    let mut valid = Map::new();
    for (key, value) in &mut object {
        let accepts = |v: &Value| {
            let mut single = Map::new();
            single.insert(key.clone(), v.clone());
            serde_json::from_value::<Settings>(Value::Object(single)).is_ok()
        };
        if !accepts(value) {
            if let Value::Array(entries) = value {
                entries.retain(|item| accepts(&Value::Array(vec![item.clone()])));
            }
            if !accepts(value) {
                continue;
            }
        }
        valid.insert(key.clone(), value.take());
    }
    decode(&serde_json::to_vec(&valid).ok()?).ok()
}

/// Copies a settings file this version can't read (broken JSON, not an object, a field of a type
/// it doesn't expect) to `settings.json.unreadable-<unix seconds>` beside it: it holds the user's
/// settings, perhaps a later version's, and the defaults used instead are saved over it at the
/// next change. Returns where the copy went.
fn keep_unreadable(path: &Path) -> Option<PathBuf> {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let mut name = path.file_name()?.to_os_string();
    name.push(format!(".unreadable-{secs}"));
    let copy = path.with_file_name(name);
    match std::fs::copy(path, &copy) {
        Ok(_) => {
            log::warn!(
                "settings file {} can't be read, using defaults; it was copied to {}",
                path.display(),
                copy.display()
            );
            Some(copy)
        }
        Err(err) => {
            log::error!(
                "settings file {} can't be read, using defaults; copying it to {} failed: {err}",
                path.display(),
                copy.display()
            );
            None
        }
    }
}

/// Parses the settings file. Strips a leading BOM first: Notepad and PowerShell add one for UTF-8 and
/// serde_json rejects it, which would fall back to defaults and overwrite the user's settings on next save.
fn parse_settings(bytes: &[u8], path: &Path) -> Option<Settings> {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    match decode(bytes) {
        Ok(settings) => Some(settings),
        Err(err) => {
            // A broken file must not stop startup: keep it for the user and use defaults.
            log::warn!(
                "invalid settings file, using defaults {}: {err}",
                path.display()
            );
            None
        }
    }
}

/// Schema version of the settings file, written in it as `version`. A file without one is version
/// 0: written by 0.11.0 or earlier, or by any version that doesn't know the key and so drops it.
/// Raising it means adding the step to [`MIGRATIONS`].
const SETTINGS_VERSION: u32 = 4;

/// The migrations, in order: `MIGRATIONS[n]` brings a version-n file to version n + 1. Each gets
/// the file's bytes (without a BOM) for keys that are no longer fields.
const MIGRATIONS: [fn(&mut Settings, &[u8]); SETTINGS_VERSION as usize] = [
    Settings::migrate_to_1,
    Settings::migrate_to_2,
    Settings::migrate_to_3,
    Settings::migrate_to_4,
];

/// Reads a settings file's contents (without a BOM): the fields, leniently, then the migrations
/// from the file's version up to this one. Shared by the settings file and imported backups.
fn decode(bytes: &[u8]) -> serde_json::Result<Settings> {
    let mut value: serde_json::Value = serde_json::from_slice(bytes)?;
    if let Some(object) = value.as_object_mut() {
        object.remove("show_search_box");
        object.remove("icon_style");
        // Only explicit user choices remain exclusions. Cached indexes validate their scope on load.
        for key in [
            "search_auto_exclude",
            "search_auto_excluded",
            "search_auto_allowed",
        ] {
            object.remove(key);
        }
        for (old, new) in RENAMED_SETTINGS {
            if let Some(legacy) = object.remove(old) {
                object.entry(new.to_owned()).or_insert(legacy);
            }
        }
    }
    let mut settings: Settings = serde_json::from_value(value)?;
    // Not a migration: every version writes Acrylic this way, for 0.10's sake.
    settings.read_backdrop(bytes);
    let from = usize::try_from(settings.version).unwrap_or(usize::MAX);
    for migrate in MIGRATIONS.iter().skip(from) {
        migrate(&mut settings, bytes);
    }
    // A file from a later version (a higher number) loads as this version understands it and
    // keeps its number when saved here, so that version doesn't run its migrations again on
    // settings it already migrated (its own are kept in `other`). The fields this version knows
    // are written as it understands them: a later version's migration must not change what an
    // existing key means, only move it to a new key.
    settings.version = settings.version.max(SETTINGS_VERSION);
    Ok(settings)
}

fn save(path: &Path, settings: &Settings) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut value = serde_json::to_value(settings).map_err(std::io::Error::other)?;
    downgrade_material(&mut value);
    let json = serde_json::to_vec_pretty(&value).map_err(std::io::Error::other)?;
    let tmp = path.with_extension("json.tmp");
    crate::profile_io::replace(path, &tmp, json)
}

/// "Open folders from other apps in a tab" before 0.7 (see [`Settings::migrate_single_window`]).
const OLD_TAB_SWITCH: &str = "open_external_in_tab";
/// This PC collapsed, before 0.8 (see [`Settings::migrate_this_pc_collapsed`]).
const OLD_THIS_PC_COLLAPSED: &str = "this_pc_collapsed";

/// Keys a map of custom names saved by settings version 1 or earlier again, in the form
/// [`crate::place_names::key`] saves (see [`Settings::migrate_to_2`]).
fn rekey_paths<V>(names: &mut std::collections::BTreeMap<String, V>) {
    // New keys whose entry came from an old key without `\\?\`.
    let mut plain = std::collections::HashSet::new();
    for (old, value) in std::mem::take(names) {
        // An old drive root `z:` stays `z:`, which is also the saved form.
        let new = crate::place_names::key(Path::new(&old));
        let is_plain = !old.starts_with(r"\\?\");
        if names.contains_key(&new) && (!is_plain || plain.contains(&new)) {
            continue;
        }
        if is_plain {
            plain.insert(new.clone());
        }
        names.insert(new, value);
    }
}

/// `D:\` for a drive written bare (`D:`, any letter case), which older versions took as the
/// drive's root. Windows only: elsewhere `D:` is a name like any other.
fn bare_drive_root(text: &str) -> Option<PathBuf> {
    let bytes = text.as_bytes();
    (cfg!(windows) && bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
        .then(|| PathBuf::from(format!(r"{text}\")))
}

impl Settings {
    /// Moves a previously selected launcher Shuangpin layout into the file search settings.
    fn migrate_to_3(&mut self, bytes: &[u8]) {
        use iris_core::SearchSpelling;
        let Ok(raw) = serde_json::from_slice::<serde_json::Value>(bytes) else {
            return;
        };
        if raw.get("search_spelling").is_some() {
            return;
        }
        let launcher = &raw["launcher_results"];
        let layout = &launcher["pinyin"];
        if layout["enabled"].as_bool() == Some(true) && layout["double"].as_bool() == Some(true) {
            self.search_spelling =
                serde_json::from_value(layout["layout"].clone()).unwrap_or(SearchSpelling::Xiaohe);
        } else if let Some(legacy) = layout
            .as_u64()
            .or_else(|| launcher["phonetic_scheme"].as_u64())
        {
            self.search_spelling = match legacy {
                2 => SearchSpelling::Xiaohe,
                3 => SearchSpelling::Ziranma,
                4 => SearchSpelling::Microsoft,
                5 => SearchSpelling::Abc,
                6 => SearchSpelling::Jiajia,
                _ => SearchSpelling::Pinyin,
            };
        }
    }

    /// Version 3's mutually exclusive modes map to independent monitoring and scan options.
    fn migrate_to_4(&mut self, bytes: &[u8]) {
        let legacy_mode = self.other.remove("search_update_mode");
        let legacy_interval = self.other.remove("search_update_interval");
        if serde_json::from_slice::<serde_json::Value>(bytes)
            .is_ok_and(|raw| raw.get("search_index_updates").is_some())
        {
            return;
        }
        match legacy_mode.as_ref().and_then(serde_json::Value::as_str) {
            Some("manual") => {
                self.search_index_updates.realtime = false;
                self.search_index_updates.schedule = IndexScheduleMode::Never;
            }
            Some("scheduled") => {
                self.search_index_updates.realtime = false;
                self.search_index_updates.schedule = IndexScheduleMode::Interval;
                self.search_index_updates.interval =
                    match legacy_interval.as_ref().and_then(serde_json::Value::as_str) {
                        Some("hour") => 1,
                        Some("twelve_hours") => 12,
                        Some("day") => 24,
                        _ => 6,
                    };
            }
            _ => {}
        }
    }

    /// Version 0 to 1: the conversions every file got when files had no version (0.11.0 and
    /// earlier), unchanged, so such a file loads as before.
    fn migrate_to_1(&mut self, bytes: &[u8]) {
        // Older versions also remembered WSL paths as network shares.
        self.net_places
            .retain(|p| iris_core::net::server_of(p).is_some());
        self.migrate_session();
        self.migrate_single_window(bytes);
        self.migrate_this_pc_collapsed(bytes);
        self.migrate_pin_owners(bytes);
        // The TeraCopy and QuickLook switches of 0.9, which ran only on Windows.
        #[cfg(windows)]
        crate::legacy_tools::migrate(self, bytes);
    }

    /// Version 1 to 2: paths compare by one rule, [`iris_core::path::key`], where each feature
    /// had its own. The custom names are keyed again in the form they are now saved under
    /// ([`crate::place_names::key`]): the old key kept a `\\?\` prefix, and a hand-edited file
    /// may hold `/` or capitals. A drive root stays `z:`, the form older versions read, so a
    /// downgrade still finds the name. Two old keys of one place keep the entry of the one
    /// without `\\?\` (what a lookup found before), else the first.
    ///
    /// Lists of folders keep their paths as written, except a drive written bare (`D:`): the old
    /// rules took it as the drive's root, the new one as the current folder on the drive, so it
    /// becomes `D:\`.
    fn migrate_to_2(&mut self, _bytes: &[u8]) {
        rekey_paths(&mut self.place_names);
        rekey_paths(&mut self.favorite_names);
        let lists = [
            &mut self.pinned,
            &mut self.search_skipped_drives,
            &mut self.search_excluded,
        ]
        .into_iter()
        .chain(self.favorites.as_mut())
        .chain(self.quick_access_seen.as_mut());
        for path in lists.flatten() {
            if let Some(root) = path.to_str().and_then(bare_drive_root) {
                *path = root;
            }
        }
    }

    /// Settings from before 0.7 kept one window's tabs (`session`) and the last placement: they
    /// become the one window of the last session.
    fn migrate_session(&mut self) {
        if self.session_windows.is_empty() && !self.session.tabs.is_empty() {
            self.session_windows = vec![SessionWindow {
                session: self.session.clone(),
                place: self.window.clone(),
                taskbar: None,
            }];
        }
    }

    /// "Open folders from other apps in a tab" (`open_external_in_tab`, before 0.7) became single
    /// window mode: a file that has only the old switch keeps its choice. The old key is read here
    /// rather than as an alias, which would fail the whole file (and so fall back to the defaults)
    /// when both keys are in it.
    fn migrate_single_window(&mut self, bytes: &[u8]) {
        const OLD: &str = OLD_TAB_SWITCH;
        if !bytes.windows(OLD.len()).any(|w| w == OLD.as_bytes()) {
            return;
        }
        let Ok(serde_json::Value::Object(map)) = serde_json::from_slice(bytes) else {
            return;
        };
        if !map.contains_key("single_window")
            && let Some(old) = map.get(OLD).and_then(serde_json::Value::as_bool)
        {
            self.single_window = old;
        }
    }

    /// `backdrop: "acrylic"` wins over `material` (written as `mica` for 0.10's sake). Read for
    /// every version's file, not as a migration: it is how Acrylic is stored.
    fn read_backdrop(&mut self, bytes: &[u8]) {
        let Ok(serde_json::Value::Object(map)) = serde_json::from_slice::<serde_json::Value>(bytes)
        else {
            return;
        };
        if map.get(BACKDROP_KEY).and_then(serde_json::Value::as_str) == Some(BACKDROP_ACRYLIC) {
            self.material = Material::Acrylic;
        }
    }

    /// Before 0.8 only This PC could collapse (`this_pc_collapsed`): a file that has only the old
    /// switch keeps This PC collapsed. Read here like [`Self::migrate_single_window`]; the key is
    /// dropped on the next save.
    fn migrate_this_pc_collapsed(&mut self, bytes: &[u8]) {
        const OLD: &str = OLD_THIS_PC_COLLAPSED;
        if !bytes.windows(OLD.len()).any(|w| w == OLD.as_bytes()) {
            return;
        }
        let Ok(serde_json::Value::Object(map)) = serde_json::from_slice(bytes) else {
            return;
        };
        if !map.contains_key("collapsed_sections")
            && map.get(OLD).and_then(serde_json::Value::as_bool) == Some(true)
            && !self.is_collapsed(SidebarSection::ThisPc)
        {
            self.collapsed_sections.push(SidebarSection::ThisPc);
        }
    }

    /// Before 0.8.0-rc.2 a pinned command in a cascading menu made in the registry was learned to
    /// have no source of its own (`-`, left to the whole Windows menu) and waited for it on every
    /// menu (#278). A file written before then (no `menu_pin_seen` yet) learns those again: an
    /// empty owner is learned anew at the next menu.
    fn migrate_pin_owners(&mut self, bytes: &[u8]) {
        const SINCE: &str = "menu_pin_seen";
        if bytes.windows(SINCE.len()).any(|w| w == SINCE.as_bytes()) {
            return;
        }
        for owner in self.menu_pin_owners.values_mut() {
            if owner == "-" {
                owner.clear();
            }
        }
    }

    /// Whether a sidebar section is collapsed to its heading.
    pub(crate) fn is_collapsed(&self, section: SidebarSection) -> bool {
        self.collapsed_sections.contains(&section)
    }

    /// Collapses a sidebar section, or expands it again.
    pub(crate) fn toggle_collapsed(&mut self, section: SidebarSection) {
        if let Some(ix) = self.collapsed_sections.iter().position(|s| *s == section) {
            self.collapsed_sections.remove(ix);
        } else {
            self.collapsed_sections.push(section);
        }
    }

    /// Whether a sidebar section is hidden (#323).
    pub(crate) fn is_hidden(&self, section: SidebarSection) -> bool {
        self.hidden_sections.contains(&section)
    }

    /// Whether folders other programs open go to Iris now: the choice, while Iris stays in the
    /// background to answer them (#2233). With "Keep running" off the choice is kept as the user
    /// made it, and the registration, the watcher and the hook stand down until it is back on.
    /// Every part that acts on the choice asks here, none reads the two switches on its own.
    pub(crate) fn folders_open_in_iris(&self) -> bool {
        self.open_folders_in_iris && self.keep_running
    }

    /// Whether Win+E and the File Explorer icon go to Iris now: [`Self::folders_open_in_iris`] and
    /// the choice of this one.
    pub(crate) fn win_e_opens_iris_now(&self) -> bool {
        self.folders_open_in_iris() && self.win_e_opens_iris
    }

    /// Hides a sidebar section, or shows it again.
    pub(crate) fn set_hidden(&mut self, section: SidebarSection, hidden: bool) {
        let at = self.hidden_sections.iter().position(|s| *s == section);
        match (hidden, at) {
            (true, None) => self.hidden_sections.push(section),
            (false, Some(ix)) => {
                self.hidden_sections.remove(ix);
            }
            _ => {}
        }
    }

    /// The windows of the last session that have something to restore, the one used last first;
    /// at most [`RESTORED_WINDOWS_MAX`].
    pub(crate) fn last_windows(&self) -> Vec<SessionWindow> {
        self.session_windows
            .iter()
            .filter(|w| w.first_folder().is_some())
            .take(RESTORED_WINDOWS_MAX)
            .cloned()
            .collect()
    }

    /// The pinned tabs of the last session's windows, in order: they come back at every start,
    /// whatever the start location is, as in a browser (#298). A tab pinned in two windows on the
    /// same folders comes back once, and none of them reopens Home over its folder.
    pub(crate) fn last_pinned_tabs(&self) -> Session {
        let mut tabs: Vec<SessionTab> = Vec::new();
        for tab in self
            .last_windows()
            .iter()
            .flat_map(|w| w.session.tabs.iter())
            .filter(|t| t.pinned)
        {
            if !tabs.iter().any(|t| t.same_pin(tab)) {
                tabs.push(tab.clone());
            }
        }
        Session {
            tabs,
            active: 0,
            workspace: None,
            other: serde_json::Map::new(),
        }
    }

    /// Whether auto mode adds `path` to global search: it is a network drive in `drives` or a recent
    /// share, and not on a WebDAV server (`unc` says where a mapped drive points). Walking one of
    /// those whole gets the connection throttled and dropped (#1592); the user can still add it by
    /// hand. The one place that decides what auto mode covers.
    pub(crate) fn auto_covers(
        &self,
        path: &Path,
        drives: &[PathBuf],
        unc: impl Fn(&Path) -> Option<PathBuf>,
    ) -> bool {
        self.search_network_auto
            && (drives.iter().chain(&self.net_places).any(|p| p == path))
            && !iris_core::net::is_webdav_location(path, unc)
    }

    /// Network locations global search actually indexes: user-added ones plus, when auto is on, network
    /// drives `drives` and recent shares (see [`Self::auto_covers`]), minus exclusions.
    pub(crate) fn searched_network(
        &self,
        drives: &[PathBuf],
        unc: impl Fn(&Path) -> Option<PathBuf>,
    ) -> Vec<PathBuf> {
        let mut out = self.search_network.clone();
        for p in drives.iter().chain(&self.net_places) {
            if !out.contains(p) && self.auto_covers(p, drives, &unc) {
                out.push(p.clone());
            }
        }
        out.retain(|p| !self.search_network_excluded.contains(p));
        out
    }

    pub(crate) fn update_channel(&self) -> crate::build_info::Channel {
        self.update_channel_choice
            .or_else(crate::build_info::built_channel)
            .unwrap_or_default()
    }
}

// --- Export and import ---

/// Why exporting or importing a settings backup failed. Display is the reason shown in the
/// Backup card.
#[derive(Debug, thiserror::Error)]
pub(crate) enum BackupError {
    /// Settings could not be serialized.
    #[error("{0}")]
    Serialize(#[source] serde_json::Error),
    /// The file to import does not exist.
    #[error("{}", rust_i18n::t!("backup.missing"))]
    Missing {
        /// The file that was asked for.
        path: PathBuf,
    },
    /// The file to import could not be read.
    #[error("{source}")]
    Read {
        /// The file being read.
        path: PathBuf,
        /// Underlying error.
        #[source]
        source: std::io::Error,
    },
    /// The export could not be written.
    #[error("{source}")]
    Write {
        /// The file being written.
        path: PathBuf,
        /// Underlying error.
        #[source]
        source: std::io::Error,
    },
    /// The file is not JSON.
    #[error("{}", rust_i18n::t!("backup.not_json"))]
    NotJson(#[source] serde_json::Error),
    /// The file is JSON but not Iris settings.
    #[error("{}", rust_i18n::t!("backup.not_iris"))]
    NotArke,
    /// The file looks like Iris settings but a field does not fit.
    #[error("{}", rust_i18n::t!("backup.broken", error = .0))]
    Broken(#[source] serde_json::Error),
}

/// Marker in exported files so import only accepts Iris settings, not arbitrary JSON.
const EXPORT_MARK: &str = "iris_settings_export";
const LEGACY_EXPORT_MARK: &str = "arke_settings_export";
const RENAMED_SETTINGS: [(&str, &str); 2] = [
    ("open_folders_in_arke", "open_folders_in_iris"),
    ("win_e_opens_arke", "win_e_opens_iris"),
];

impl Settings {
    /// Strips per-machine, per-session state for export (tabs, window placement, recent folders).
    fn for_export(&self) -> Self {
        let mut out = self.clone();
        out.session = Session::default();
        out.session_windows.clear();
        out.window = None;
        out.recent.clear();
        out.redirection_guard_by_policy = false;
        out.taskbar_pins_id = None;
        // Plugin approvals are local security decisions.
        #[cfg(feature = "plugins")]
        {
            out.plugins = crate::plugins::Preferences::default();
        }
        #[cfg(not(feature = "plugins"))]
        {
            out.plugins = serde_json::Value::Null;
        }
        out
    }

    /// Applies imported settings while keeping this machine's tabs, window placement and recent folders.
    pub(crate) fn imported(&self, mut from: Self) -> Self {
        let review = self.offered_by(&from);
        from.open_with_extra.clone_from(&self.open_with_extra);
        from.own_commands.clone_from(&self.own_commands);
        if review.external_copy.is_some() {
            from.external_copy.clone_from(&self.external_copy);
        }
        if review.external_preview.is_some() {
            from.external_preview.clone_from(&self.external_preview);
            from.external_preview_switch
                .clone_from(&self.external_preview_switch);
        }
        self.before_import(from)
    }
    pub(crate) fn offered_by(&self, from: &Self) -> Programs {
        let preview = |s: &Self| {
            (
                s.external_preview.clone(),
                s.external_preview_switch.clone(),
            )
        };
        // Without a program nothing is run: turned off as any setting is.
        let some = |line: &str| !line.trim().is_empty();
        Programs {
            own_commands: from
                .own_commands
                .iter()
                .filter(|c| c.valid() && !self.own_commands.contains(c))
                .cloned()
                .collect(),
            external_copy: Some(from.external_copy.clone())
                .filter(|theirs| some(theirs) && *theirs != self.external_copy),
            external_preview: Some(preview(from))
                .filter(|theirs| some(&theirs.0) && *theirs != preview(self)),
            open_with: (from.open_with_extra.iter())
                .filter(|theirs| !self.open_with_extra.contains(theirs))
                .cloned()
                .collect(),
        }
    }

    pub(crate) fn take_programs(&mut self, offered: Programs) {
        if let Some(copy) = offered.external_copy {
            self.external_copy = copy;
        }
        if let Some((preview, switch)) = offered.external_preview {
            self.external_preview = preview;
            self.external_preview_switch = switch;
        }
        for command in offered.own_commands {
            if !self.own_commands.contains(&command) {
                self.own_commands.push(command);
            }
        }
        for path in offered.open_with {
            if !self.open_with_extra.contains(&path) {
                self.open_with_extra.push(path);
            }
        }
    }

    pub(crate) fn before_import(&self, mut from: Self) -> Self {
        from.session.clone_from(&self.session);
        from.session_windows.clone_from(&self.session_windows);
        from.window.clone_from(&self.window);
        from.recent.clone_from(&self.recent);
        from.redirection_guard_by_policy = self.redirection_guard_by_policy;
        from.taskbar_pins_id.clone_from(&self.taskbar_pins_id);
        from.plugins.clone_from(&self.plugins);
        from
    }
}

/// Serializes settings for export (pure).
pub(crate) fn export_json(settings: &Settings) -> Result<Vec<u8>, BackupError> {
    let mut value = serde_json::to_value(settings.for_export()).map_err(BackupError::Serialize)?;
    if let Some(object) = value.as_object_mut() {
        object.insert(EXPORT_MARK.into(), serde_json::Value::from(1));
    }
    downgrade_material(&mut value);
    serde_json::to_vec_pretty(&value).map_err(BackupError::Serialize)
}

/// Parses an exported file (pure). Also accepts Iris's own `settings.json` (marker present, or settings-only fields).
pub(crate) fn parse_export(bytes: &[u8]) -> Result<Settings, BackupError> {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let value: serde_json::Value = serde_json::from_slice(bytes).map_err(BackupError::NotJson)?;
    let iris = value
        .get(EXPORT_MARK)
        .or_else(|| value.get(LEGACY_EXPORT_MARK))
        .is_some()
        || (value.get("tab_layout").is_some() && value.get("density").is_some());
    if !value.is_object() || !iris {
        return Err(BackupError::NotArke);
    }
    decode(bytes).map_err(BackupError::Broken)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_legacy_icon_style_is_discarded_without_losing_other_settings() {
        let settings = decode(br#"{"icon_style":"iris","animations":false}"#).unwrap();
        assert_eq!(settings.animations, Some(false));
        assert!(
            serde_json::to_value(&settings)
                .unwrap()
                .get("icon_style")
                .is_none()
        );
    }

    #[test]
    fn fast_create_defaults_on_for_old_settings_and_remembers_windows() {
        let mut settings = decode(br#"{"fast_copy":false}"#).unwrap();
        assert!(settings.fast_create);
        assert!(!settings.fast_copy);
        settings.fast_create = false;
        assert!(
            !decode(&serde_json::to_vec(&settings).unwrap())
                .unwrap()
                .fast_create
        );
    }

    #[test]
    fn old_search_box_preference_is_ignored() {
        for config in [
            br#"{"show_search_box":false,"animations":false}"#.as_slice(),
            br#"{"show_search_box":true,"animations":false}"#.as_slice(),
            br#"{"show_search_box":"obsolete","animations":false}"#.as_slice(),
        ] {
            let settings = decode(config).unwrap();
            assert_eq!(settings.animations, Some(false));
            assert!(
                serde_json::to_value(&settings)
                    .unwrap()
                    .get("show_search_box")
                    .is_none()
            );
        }
    }

    #[test]
    fn animation_preference_is_optional_and_preserves_saved_booleans() {
        assert_eq!(decode(b"{}").unwrap().animations, None);
        assert_eq!(decode(br#"{"animations":null}"#).unwrap().animations, None);
        for value in [true, false] {
            let settings = Settings {
                animations: Some(value),
                ..Settings::default()
            };
            let json = serde_json::to_vec(&settings).unwrap();
            assert_eq!(decode(&json).unwrap().animations, Some(value));
        }
        assert!(
            serde_json::to_value(Settings::default())
                .unwrap()
                .get("animations")
                .is_none()
        );
    }

    #[test]
    fn launcher_enablement_defaults_on_in_old_profiles_and_can_be_saved_off() {
        assert!(decode(b"{}").unwrap().launcher_enabled);
        assert!(
            !decode(br#"{"launcher_enabled":false}"#)
                .unwrap()
                .launcher_enabled
        );
    }

    #[test]
    fn a_saved_launcher_shuangpin_layout_moves_to_search() {
        let legacy = br#"{"version":2,"launcher_results":{"pinyin":{"enabled":true,"double":true,"layout":"microsoft"}}}"#;
        let settings = decode(legacy).unwrap();
        assert_eq!(
            settings.search_spelling,
            iris_core::SearchSpelling::Microsoft
        );
        let current =
            br#"{"version":2,"search_spelling":"pinyin","launcher_results":{"phonetic_scheme":2}}"#;
        assert_eq!(
            decode(current).unwrap().search_spelling,
            iris_core::SearchSpelling::Pinyin
        );
    }

    /// 0.10's enum: three variants, same rename rule. It must read what this version saves.
    #[derive(Deserialize)]
    #[serde(rename_all = "snake_case")]
    enum Material010 {
        Mica,
        MicaAlt,
        Solid,
    }

    /// The part of 0.10's settings that a file it can't read would fail on. Like 0.10's, it
    /// ignores keys it doesn't know, such as `version` and the keys kept unread.
    #[derive(Deserialize)]
    struct Look010 {
        material: Material010,
    }

    #[test]
    fn plugin_permissions_stay_local_when_exporting_and_importing_settings() {
        let local = parse_settings(
            br#"{"plugins":{"enabled":true,"allow_native":true}}"#,
            Path::new("settings.json"),
        )
        .unwrap();
        let exported: serde_json::Value =
            serde_json::from_slice(&export_json(&local).unwrap()).unwrap();
        assert!(exported.get("plugins").is_none());
        let imported = Settings::default().imported(local.clone());
        assert_eq!(
            serde_json::to_value(imported.plugins).unwrap(),
            serde_json::to_value(Settings::default().plugins).unwrap()
        );
        assert_eq!(
            serde_json::to_value(local.imported(Settings::default()).plugins).unwrap(),
            serde_json::to_value(local.plugins).unwrap()
        );
    }

    /// Global search network locations: user-added plus, when auto is on, network drives and recent shares,
    /// minus exclusions, without duplicates.
    #[test]
    fn searched_network_merges_auto_and_exclusions() {
        let p = PathBuf::from;
        let mut s = Settings {
            search_network: vec![p(r"\\nas\manual")],
            net_places: vec![p(r"\\nas\recent"), p(r"\\nas\manual")],
            search_network_excluded: vec![p(r"\\nas\recent")],
            ..Settings::default()
        };
        assert_eq!(
            s.searched_network(&[p(r"X:\"), p(r"Y:\")], |_| None),
            [p(r"\\nas\manual"), p(r"X:\"), p(r"Y:\")]
        );
        s.search_network_auto = false;
        assert_eq!(
            s.searched_network(&[p(r"X:\")], |_| None),
            [p(r"\\nas\manual")]
        );
    }

    /// Auto mode leaves WebDAV locations out (mapped drives and recent shares alike), while one the
    /// user added by hand is indexed as before (#1592).
    #[test]
    fn auto_mode_skips_webdav_locations() {
        let p = PathBuf::from;
        let dav_drive = p(r"W:\");
        let unc = |path: &Path| {
            (path == Path::new(r"W:\")).then(|| p(r"\\corp.sharepoint.com@SSL\DavWWWRoot\docs"))
        };
        let s = Settings {
            search_network: vec![p(r"\\h@SSL\DavWWWRoot\mine")],
            net_places: vec![p(r"\\nas\recent"), p(r"\\h@SSL\DavWWWRoot\recent")],
            ..Settings::default()
        };
        let drives = [p(r"X:\"), dav_drive.clone()];
        assert_eq!(
            s.searched_network(&drives, unc),
            [p(r"\\h@SSL\DavWWWRoot\mine"), p(r"X:\"), p(r"\\nas\recent")]
        );
        assert!(!s.auto_covers(&dav_drive, &drives, unc));
        assert!(s.auto_covers(Path::new(r"X:\"), &drives, unc));
        assert!(!s.auto_covers(Path::new(r"\\h@SSL\DavWWWRoot\recent"), &drives, unc));
    }

    /// A UTF-8 BOM from Notepad or PowerShell still loads instead of falling back to defaults,
    /// which would overwrite the settings on the next save.
    #[test]
    fn settings_with_a_byte_order_mark_still_load() {
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(br#"{"global_search": true, "show_hidden": true}"#);
        let s = parse_settings(&bytes, Path::new("settings.json")).unwrap();
        assert!(s.global_search && s.show_hidden);
    }

    /// #499: "first", as 0.10 saved it, now means "before files" (File Explorer); "always_first" is
    /// the new choice, and each gives its own sort spec.
    #[test]
    fn folder_order_is_read_and_reaches_the_sort_spec() {
        let path = Path::new("settings.json");
        let load = |json: &[u8]| parse_settings(json, path).unwrap();
        let before = load(br#"{"folders": "first"}"#);
        assert_eq!(before.folders, FolderOrder::First);
        let spec = before.default_sort();
        assert!(!spec.mixed && !spec.always_first);
        assert!(
            !SortSpec {
                ascending: false,
                ..spec
            }
            .folders_lead()
        );
        let always = load(br#"{"folders": "always_first"}"#);
        assert_eq!(always.folders, FolderOrder::AlwaysFirst);
        let spec = always.default_sort();
        assert!(!spec.mixed && spec.always_first);
        assert!(
            SortSpec {
                ascending: false,
                ..spec
            }
            .folders_lead()
        );
        let mixed = load(br#"{"folders": "mixed"}"#);
        assert!(mixed.default_sort().mixed);
        assert_eq!(
            load(b"{}").folders,
            FolderOrder::First,
            "File Explorer's by default"
        );
    }

    /// Changed shortcuts are written to the file and read back; files from before have none.
    #[test]
    fn changed_shortcuts_survive_a_save() {
        let mut s = Settings::default();
        s.shortcuts
            .insert("go_up".to_owned(), vec!["ctrl-alt-u".to_owned()]);
        s.shortcuts.insert("refresh".to_owned(), Vec::new());
        s.recent_commands = vec!["refresh".to_owned()];
        let bytes = serde_json::to_vec(&s).unwrap();
        let back = parse_settings(&bytes, Path::new("settings.json")).unwrap();
        assert_eq!(back.shortcuts, s.shortcuts);
        assert_eq!(back.recent_commands, s.recent_commands);
        let old = parse_settings(br#"{"show_hidden": true}"#, Path::new("settings.json")).unwrap();
        assert!(old.shortcuts.is_empty() && old.recent_commands.is_empty());
    }

    /// #604: a command cleared in Settings is stored as an empty list of keys and stays cleared
    /// after a save.
    #[test]
    fn a_cleared_shortcut_is_stored_as_an_empty_list() {
        let mut s = Settings::default();
        crate::commands::clear(&mut s.shortcuts, "refresh");
        assert_eq!(s.shortcuts.get("refresh"), Some(&Vec::new()));
        let bytes = serde_json::to_vec(&s).unwrap();
        let back = parse_settings(&bytes, Path::new("settings.json")).unwrap();
        assert_eq!(back.shortcuts, s.shortcuts);
        let refresh = crate::commands::find("refresh").unwrap();
        assert!(crate::commands::keys_of(refresh, &back.shortcuts).is_empty());
        crate::commands::clear(&mut s.shortcuts, "no_such_command");
        assert_eq!(s.shortcuts.len(), 1);
    }

    /// #278: pinned commands learned to have no source of their own before 0.8.0-rc.2 (a file
    /// without `menu_pin_seen`) are learned again; once it is written by this version, they keep it.
    #[test]
    fn ownerless_pins_are_learned_again_once() {
        let path = Path::new("settings.json");
        let old = parse_settings(
            br#"{"menu_pin_owners": {"Tools / 01_one": "-", "Edit": "verb:Edit"}}"#,
            path,
        )
        .unwrap();
        assert_eq!(old.menu_pin_owners["Tools / 01_one"], "", "learned again");
        assert_eq!(old.menu_pin_owners["Edit"], "verb:Edit", "kept");
        let saved = serde_json::to_vec(&old).unwrap();
        let mut back = parse_settings(&saved, path).unwrap();
        back.menu_pin_owners
            .insert("Tools / 01_one".into(), "-".into());
        let again = parse_settings(&serde_json::to_vec(&back).unwrap(), path).unwrap();
        assert_eq!(again.menu_pin_owners["Tools / 01_one"], "-", "only once");
    }

    /// Settings from before 0.5 get the new near-black dark theme; the gray one is a choice.
    #[test]
    fn dark_shade_defaults_to_black() {
        let old = parse_settings(br#"{"theme": "dark"}"#, Path::new("settings.json")).unwrap();
        assert_eq!(old.dark_shade, DarkShade::Black);
        for (written, shade) in [("gray", DarkShade::Gray), ("pure", DarkShade::Pure)] {
            let file = format!(r#"{{"dark_shade": "{written}"}}"#);
            let read = parse_settings(file.as_bytes(), Path::new("settings.json")).unwrap();
            assert_eq!(read.dark_shade, shade);
        }
    }

    /// Settings from before 0.7 kept one window's tabs and the last placement: they become the one
    /// window of the last session. A file with every window keeps them as they are.
    #[test]
    fn an_old_single_window_session_becomes_the_first_window() {
        let old = br#"{
            "session": {"tabs": [{"panes": ["C:\\a", "C:\\b"]}, {"panes": ["C:\\c"]}], "active": 1},
            "window": {"x": 10, "y": 20, "width": 900, "height": 700}
        }"#;
        let s = parse_settings(old, Path::new("settings.json")).unwrap();
        let windows = s.last_windows();
        assert_eq!(windows.len(), 1);
        assert_eq!(windows[0].session, s.session);
        assert_eq!(windows[0].session.active, 1);
        assert_eq!(windows[0].place, s.window);
        assert_eq!(windows[0].first_folder(), Some(&PathBuf::from(r"C:\a")));

        let tab = |path: &str| SessionTab {
            workspace: None,
            groups: Vec::new(),
            searches: Vec::new(),
            panes: vec![PathBuf::from(path)],
            active_pane: 0,
            ratio: 0.5,
            pinned: false,
            synced: false,
            home: false,
            page: None,
            other: serde_json::Map::new(),
        };
        let window = |path: &str| SessionWindow {
            session: Session {
                tabs: vec![tab(path)],
                active: 0,
                workspace: None,
                other: serde_json::Map::new(),
            },
            place: None,
            taskbar: None,
        };
        let new = Settings {
            session: window(r"C:\front").session,
            session_windows: vec![window(r"C:\front"), window(r"C:\behind")],
            ..Settings::default()
        };
        let bytes = serde_json::to_vec(&new).unwrap();
        let back = parse_settings(&bytes, Path::new("settings.json")).unwrap();
        assert_eq!(back.session_windows, new.session_windows);
        // Nothing to restore in an empty session.
        assert!(Settings::default().last_windows().is_empty());
    }

    /// "Open folders from other apps in a tab" turned off before 0.7 keeps single window mode off.
    #[test]
    fn the_old_tab_switch_carries_over_to_single_window() {
        let off = parse_settings(
            br#"{"open_external_in_tab": false}"#,
            Path::new("settings.json"),
        )
        .unwrap();
        assert!(!off.single_window);
        let default = parse_settings(b"{}", Path::new("settings.json")).unwrap();
        assert!(default.single_window);
        // The old key isn't written back.
        let json = serde_json::to_string(&off).unwrap();
        assert!(!json.contains("open_external_in_tab"), "{json}");
    }

    /// Before 0.8 only This PC collapsed: a file with `this_pc_collapsed: true` keeps it collapsed,
    /// the old key isn't written back, and a section name from a later version is skipped rather
    /// than failing the file.
    #[test]
    fn collapsed_this_pc_carries_over_to_the_sections() {
        let read = |json: &[u8]| parse_settings(json, Path::new("settings.json")).unwrap();
        let old = read(br#"{"this_pc_collapsed": true, "show_hidden": true}"#);
        assert_eq!(old.collapsed_sections, vec![SidebarSection::ThisPc]);
        assert!(old.show_hidden, "the rest of the file too");
        let json = serde_json::to_string(&old).unwrap();
        assert!(!json.contains("this_pc_collapsed"), "{json}");
        assert!(
            json.contains(r#""collapsed_sections":["this_pc"]"#),
            "{json}"
        );

        assert!(
            read(br#"{"this_pc_collapsed": false}"#)
                .collapsed_sections
                .is_empty()
        );
        // The new key wins once it is there.
        let both = read(br#"{"this_pc_collapsed": true, "collapsed_sections": ["network"]}"#);
        assert_eq!(both.collapsed_sections, vec![SidebarSection::Network]);
        // The tabs collapsed for a while during 0.8's development; that's dropped.
        assert!(
            read(br#"{"collapsed_sections": ["tabs"]}"#)
                .collapsed_sections
                .is_empty()
        );
        let later = read(br#"{"collapsed_sections": ["network", "someday", "network"]}"#);
        assert_eq!(later.collapsed_sections, vec![SidebarSection::Network]);

        let mut s = Settings::default();
        s.toggle_collapsed(SidebarSection::Favorites);
        assert!(s.is_collapsed(SidebarSection::Favorites));
        assert!(!s.is_collapsed(SidebarSection::ThisPc));
        s.toggle_collapsed(SidebarSection::Favorites);
        assert!(s.collapsed_sections.is_empty());
    }

    /// Hidden sidebar sections are kept, once each; a name from a later version is skipped.
    #[test]
    fn hidden_sections_are_kept() {
        let read = |json: &[u8]| parse_settings(json, Path::new("settings.json")).unwrap();
        assert!(Settings::default().hidden_sections.is_empty());
        let later =
            read(br#"{"hidden_sections": ["home", "someday", "this_pc", "home", "network"]}"#);
        assert_eq!(
            later.hidden_sections,
            vec![
                SidebarSection::Home,
                SidebarSection::ThisPc,
                SidebarSection::Network
            ]
        );
        let json = serde_json::to_string(&later).unwrap();
        assert!(
            json.contains(r#""hidden_sections":["home","this_pc","network"]"#),
            "{json}"
        );
        // The Shelf (0.11) is kept; the name 0.10 doesn't know is skipped without losing the rest.
        let shelf = read(br#"{"hidden_sections": ["shelf", "someday"]}"#);
        assert_eq!(shelf.hidden_sections, vec![SidebarSection::Shelf]);
        let json = serde_json::to_string(&shelf).unwrap();
        assert!(json.contains(r#""hidden_sections":["shelf"]"#), "{json}");

        let mut s = Settings::default();
        s.set_hidden(SidebarSection::Favorites, true);
        s.set_hidden(SidebarSection::Favorites, true);
        assert_eq!(s.hidden_sections, vec![SidebarSection::Favorites]);
        assert!(s.is_hidden(SidebarSection::Favorites));
        assert!(
            !s.is_collapsed(SidebarSection::Favorites),
            "hidden isn't collapsed"
        );
        s.set_hidden(SidebarSection::Favorites, false);
        assert!(s.hidden_sections.is_empty());
    }

    /// A file with both the old switch and single window mode (an older Iris ran after 0.7 and
    /// kept the key it knew) is read, not replaced by the defaults; the new key wins.
    #[test]
    fn both_tab_switches_in_one_file_still_read() {
        let both =
            br#"{"single_window": false, "open_external_in_tab": true, "show_hidden": true}"#;
        let s = parse_settings(both, Path::new("settings.json")).expect("read");
        assert!(!s.single_window);
        assert!(s.show_hidden, "the rest of the file too");
        let both = br#"{"open_external_in_tab": false, "single_window": true}"#;
        assert!(
            parse_settings(both, Path::new("settings.json"))
                .unwrap()
                .single_window
        );
    }

    /// Writes finishing out of order: a write of an older change that ends after a newer one
    /// leaves the newer one in the file.
    #[test]
    fn an_older_write_never_replaces_a_newer_one() {
        let tmp_dir = tempfile::tempdir().unwrap();
        let dir = tmp_dir.path().to_path_buf();
        let path = dir.join("settings.json");
        let written = parking_lot::Mutex::new(0);
        let with_recent = |p: &str| Settings {
            recent: vec![PathBuf::from(p)],
            ..Settings::default()
        };
        save_change(&path, &with_recent(r"C:\new"), 2, &written);
        save_change(&path, &with_recent(r"C:\old"), 1, &written);
        assert_eq!(load(&path).unwrap().recent, [PathBuf::from(r"C:\new")]);
        // The same change again is no newer either.
        save_change(&path, &with_recent(r"C:\again"), 2, &written);
        assert_eq!(load(&path).unwrap().recent, [PathBuf::from(r"C:\new")]);
        save_change(&path, &with_recent(r"C:\newer"), 3, &written);
        assert_eq!(load(&path).unwrap().recent, [PathBuf::from(r"C:\newer")]);
        assert_eq!(*written.lock(), 3);
    }

    /// Settings saved before the Recycle Bin moved into the pinned list keep it pinned.
    #[test]
    fn recycle_bin_is_pinned_unless_unpinned() {
        let old = parse_settings(br#"{"pinned": []}"#, Path::new("settings.json")).unwrap();
        assert!(old.recycle_pinned);
        let unpinned =
            parse_settings(br#"{"recycle_pinned": false}"#, Path::new("settings.json")).unwrap();
        assert!(!unpinned.recycle_pinned);
    }

    /// #416: the tree doesn't follow the folder on a new install, and a file that stores the
    /// switch keeps it, either way.
    #[test]
    fn sidebar_follow_is_off_unless_the_file_says_otherwise() {
        assert!(!Settings::default().sidebar_follow);
        let read = |json: &[u8]| parse_settings(json, Path::new("settings.json")).unwrap();
        assert!(!read(b"{}").sidebar_follow, "no value stored");
        assert!(read(br#"{"sidebar_follow": true}"#).sidebar_follow);
        assert!(!read(br#"{"sidebar_follow": false}"#).sidebar_follow);
        let on = Settings {
            sidebar_follow: true,
            ..Settings::default()
        };
        let bytes = serde_json::to_vec(&on).unwrap();
        assert!(
            read(&bytes).sidebar_follow,
            "written, so stored from then on"
        );
    }

    #[test]
    fn export_and_import_round_trip() {
        let mut mine = Settings {
            density: Density::Compact,
            show_hidden: true,
            recent: vec![PathBuf::from(r"C:\work")],
            ..Settings::default()
        };
        mine.session.tabs.push(SessionTab {
            workspace: None,
            groups: Vec::new(),
            searches: Vec::new(),
            panes: vec![PathBuf::from(r"C:\tab")],
            active_pane: 0,
            ratio: 0.5,
            pinned: false,
            synced: false,
            home: false,
            page: None,
            other: serde_json::Map::new(),
        });
        mine.session_windows.push(SessionWindow {
            session: mine.session.clone(),
            place: None,
            taskbar: None,
        });
        let bytes = export_json(&mine).unwrap();
        let text = String::from_utf8(bytes.clone()).unwrap();
        assert!(text.contains(EXPORT_MARK));
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            value["recent"],
            serde_json::json!([]),
            "recent folders are not exported"
        );
        assert_eq!(
            value["session"]["tabs"],
            serde_json::json!([]),
            "tabs are not exported"
        );
        assert_eq!(value["session_windows"], serde_json::json!([]));
        let back = parse_export(&bytes).unwrap();
        assert_eq!(back.density, Density::Compact);
        assert!(back.show_hidden);
        assert!(back.session.tabs.is_empty() && back.recent.is_empty());

        let other = Settings {
            recent: vec![PathBuf::from(r"D:\other")],
            ..Settings::default()
        };
        let applied = other.imported(back);
        assert_eq!(applied.density, Density::Compact);
        assert_eq!(applied.recent, vec![PathBuf::from(r"D:\other")]);

        assert!(matches!(
            parse_export(b"{\"name\": \"package\"}"),
            Err(BackupError::NotArke)
        ));
        assert!(matches!(
            parse_export(b"not json"),
            Err(BackupError::NotJson(_))
        ));
        assert!(matches!(parse_export(b"[1, 2]"), Err(BackupError::NotArke)));
    }

    /// Pinning fills the tiles first, then the list. Unpinning works from either. Entries can move
    /// between the two, but not onto full tiles.
    #[test]
    fn pin_fills_tiles_then_the_list() {
        use crate::shell::{KnownFolder, Place, PlaceKind};
        let places = vec![
            Place {
                label: "User".into(),
                path: PathBuf::from(r"C:\home"),
                kind: PlaceKind::Folder(KnownFolder::Profile),
            },
            Place {
                label: "Desktop".into(),
                path: PathBuf::from(r"C:\home\Desktop"),
                kind: PlaceKind::Folder(KnownFolder::Desktop),
            },
        ];
        let p = |n: usize| PathBuf::from(format!(r"D:\p{n}"));
        let mut s = Settings::default();
        // Default tiles (Desktop) count as pinned; the profile folder is not a tile.
        assert!(s.is_pinned(Path::new(r"C:\home\Desktop"), &places));
        assert!(!s.is_pinned(Path::new(r"C:\home"), &places));

        for n in 1..FAVORITES_MAX {
            s.pin(&p(n), &places);
        }
        assert_eq!(s.tiles(&places).len(), FAVORITES_MAX);
        assert!(s.pinned.is_empty());
        // Tiles full: further pins go to the list; pinning twice changes nothing.
        s.pin(&p(100), &places);
        s.pin(&p(100), &places);
        s.pin(&p(1), &places);
        assert_eq!(s.pinned, [p(100)]);
        assert_eq!(s.tiles(&places).len(), FAVORITES_MAX);
        assert!(s.is_pinned(&p(100), &places));

        // Tiles full, so a list entry cannot move up.
        assert!(!s.move_to_tiles(&p(100), &places));
        assert_eq!(s.pinned, [p(100)]);
        // Moving a tile down (to the front of the list) frees a slot, then the list entry can move up.
        s.move_to_list(&p(3), &places);
        assert_eq!(s.pinned, [p(3), p(100)]);
        assert!(s.move_to_tiles(&p(100), &places));
        assert_eq!(s.pinned, [p(3)]);
        assert_eq!(s.tiles(&places).last(), Some(&p(100)));

        // Unpinning works for tiles, list entries and defaults.
        s.toggle_pin(&p(3), &places);
        s.toggle_pin(&p(100), &places);
        s.unpin(Path::new(r"C:\home\Desktop"), &places);
        assert!(s.pinned.is_empty());
        assert!(!s.is_pinned(&p(100), &places));
        assert!(!s.is_pinned(Path::new(r"C:\home\Desktop"), &places));
        // Removed from the tiles: p100 and Desktop (p3 was in the list at that point).
        assert_eq!(s.tiles(&places).len(), FAVORITES_MAX - 2);
    }

    /// Dragging reorders within an area and moves across areas; onto full tiles a list entry swaps.
    #[test]
    fn dragging_pins_reorders_and_moves_between_areas() {
        let p = |n: usize| PathBuf::from(format!(r"D:\p{n}"));
        let mut s = Settings {
            favorites: Some(vec![p(0), p(1), p(2)]),
            pinned: vec![p(10), p(11)],
            ..Settings::default()
        };
        // Dragging forward within the tiles lands on that slot.
        s.place_pin(&p(0), PinSlot::Tile(2), &[]);
        assert_eq!(s.favorites, Some(vec![p(1), p(2), p(0)]));
        // List entry onto tiles with room: inserted before that slot.
        s.place_pin(&p(11), PinSlot::Tile(0), &[]);
        assert_eq!(s.favorites, Some(vec![p(11), p(1), p(2), p(0)]));
        assert_eq!(s.pinned, [p(10)]);
        // Tile to the end of the list.
        s.place_pin(&p(1), PinSlot::List(usize::MAX), &[]);
        assert_eq!(s.favorites, Some(vec![p(11), p(2), p(0)]));
        assert_eq!(s.pinned, [p(10), p(1)]);
        // Reorder within the list.
        s.place_pin(&p(1), PinSlot::List(0), &[]);
        assert_eq!(s.pinned, [p(1), p(10)]);
        // Dragging does not add unpinned folders.
        s.place_pin(&p(99), PinSlot::Tile(0), &[]);
        assert!(!s.is_pinned(&p(99), &[]));

        // Tiles full: a list entry dragged onto them swaps with that tile.
        let mut full = Settings {
            favorites: Some((0..FAVORITES_MAX).map(p).collect()),
            pinned: vec![p(50), p(51)],
            ..Settings::default()
        };
        full.place_pin(&p(51), PinSlot::Tile(3), &[]);
        let tiles = full.favorites.clone().unwrap();
        assert_eq!(tiles.len(), FAVORITES_MAX);
        assert_eq!(tiles[3], p(51));
        assert_eq!(full.pinned, [p(50), p(3)]);
    }

    /// Folders dragged onto the sidebar go in at an insertion point, whether pinned before or not.
    #[test]
    fn inserting_pins_adds_or_moves_them_to_the_insertion_point() {
        let p = |n: usize| PathBuf::from(format!(r"D:\p{n}"));
        let mut s = Settings {
            favorites: Some(vec![p(0), p(1), p(2)]),
            pinned: vec![p(10)],
            ..Settings::default()
        };
        // A new folder between the first two tiles.
        assert_eq!(s.insert_pin(&p(5), PinSlot::Tile(1), &[]), PinSlot::Tile(1));
        assert_eq!(s.favorites, Some(vec![p(0), p(5), p(1), p(2)]));
        // A tile moved forward: the point is counted with it still there.
        assert_eq!(s.insert_pin(&p(0), PinSlot::Tile(3), &[]), PinSlot::Tile(2));
        assert_eq!(s.favorites, Some(vec![p(5), p(1), p(0), p(2)]));
        // A list entry onto the tiles leaves the list; a tile into the list leaves the tiles.
        s.insert_pin(&p(10), PinSlot::Tile(0), &[]);
        assert_eq!(s.favorites, Some(vec![p(10), p(5), p(1), p(0), p(2)]));
        assert!(s.pinned.is_empty());
        s.insert_pin(&p(1), PinSlot::List(usize::MAX), &[]);
        assert_eq!(s.pinned, [p(1)]);

        // Full tiles: the last other tile makes room, to the top of the list.
        let mut full = Settings {
            favorites: Some((0..FAVORITES_MAX).map(p).collect()),
            pinned: vec![p(50)],
            ..Settings::default()
        };
        full.insert_pin(&p(99), PinSlot::Tile(usize::MAX), &[]);
        let tiles = full.favorites.clone().unwrap();
        assert_eq!(tiles.len(), FAVORITES_MAX);
        assert_eq!(tiles.last(), Some(&p(99)));
        assert_eq!(full.pinned, [p(FAVORITES_MAX - 1), p(50)]);
    }

    /// Acrylic saves so 0.10 still reads the file: `material` keeps a value 0.10 knows and the
    /// backdrop goes in a field 0.10 ignores.
    #[test]
    fn acrylic_saves_so_0_10_can_read_the_file() {
        let tmp_dir = tempfile::tempdir().unwrap();
        let path = tmp_dir.path().join("settings.json");
        let acrylic = Settings {
            material: Material::Acrylic,
            ..Settings::default()
        };
        save(&path, &acrylic).unwrap();
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(json["material"], "mica");
        assert_eq!(json["backdrop"], "acrylic");
        assert_eq!(load(&path).unwrap().material, Material::Acrylic);
        for material in [
            Material::Mica,
            Material::MicaAlt,
            Material::Acrylic,
            Material::Solid,
        ] {
            let saved = Settings {
                material,
                ..Settings::default()
            };
            save(&path, &saved).unwrap();
            let bytes = std::fs::read(&path).unwrap();
            let old: Look010 = serde_json::from_slice(&bytes).unwrap();
            let read_as_expected = match material {
                Material::Mica | Material::Acrylic => matches!(old.material, Material010::Mica),
                Material::MicaAlt => matches!(old.material, Material010::MicaAlt),
                Material::Solid => matches!(old.material, Material010::Solid),
            };
            assert!(read_as_expected, "0.10 reads {material:?}");
            let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(
                json.get("backdrop").is_some(),
                material == Material::Acrylic,
                "backdrop only for Acrylic"
            );
            assert_eq!(load(&path).unwrap().material, material);
        }
        // A pre-release that wrote `acrylic` into `material`, and a name nobody knows.
        std::fs::write(&path, br#"{"material":"acrylic"}"#).unwrap();
        assert_eq!(load(&path).unwrap().material, Material::Acrylic);
        std::fs::write(&path, br#"{"material":"glass","tint":"accent"}"#).unwrap();
        let odd = load(&path).unwrap();
        assert_eq!(
            (odd.material, odd.tint),
            (Material::default(), Tint::Accent)
        );
        std::fs::write(&path, br#"{"material":"solid","backdrop":"vibrant"}"#).unwrap();
        assert_eq!(load(&path).unwrap().material, Material::Solid);
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "setup and assertions share one settings file"
    )]
    fn round_trips_and_tolerates_missing_fields() {
        let tmp_dir = tempfile::tempdir().unwrap();
        let dir = tmp_dir.path().to_path_buf();
        let path = dir.join("settings.json");
        let mut s = Settings::default();
        s.toggle_pin(Path::new(r"C:\a"), &[]);
        s.remember(Path::new(r"C:\b"));
        s.remember(Path::new(r"C:\c"));
        s.remember(Path::new(r"C:\b"));
        s.density = Density::Compact;
        save(&path, &s).unwrap();
        assert_eq!(load(&path), Some(s.clone()));
        assert_eq!(
            s.recent,
            [PathBuf::from(r"C:\b"), PathBuf::from(r"C:\c")],
            "most recent first, no duplicates"
        );
        // Old settings files with missing fields get defaults.
        std::fs::write(&path, br#"{"pinned":["D:\\x"]}"#).unwrap();
        let old = load(&path).unwrap();
        assert_eq!(old.pinned, [PathBuf::from(r"D:\x")]);
        assert_eq!(old.tab_layout, TabLayout::Horizontal);
        assert_eq!(old.start_location, StartLocation::HomePage);
        assert!(
            old.show_extensions
                && old.show_thumbnails
                && old.keep_running
                && old.fast_recycle
                && old.fast_copy,
            "new switches default to on"
        );
        assert!(
            !old.open_folders_in_iris,
            "taking over Explorer is opt-in, never on by default"
        );
        // `--restore-explorer` flips only that switch in the file.
        std::fs::write(
            &path,
            br#"{"pinned":["D:\\x"],"open_folders_in_arke":true}"#,
        )
        .unwrap();
        assert!(turn_off_takeover(&path));
        let off = load(&path).unwrap();
        assert!(!off.open_folders_in_iris);
        assert_eq!(off.pinned, [PathBuf::from(r"D:\x")], "other settings stay");
        std::fs::write(&path, b"{ broken").unwrap();
        assert!(
            !turn_off_takeover(&path),
            "an unreadable file is left alone"
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"{ broken");
        // Accent is a string; unknown values fall back to the default and other settings still load.
        std::fs::write(&path, br##"{"accent":"#0078D4","density":"compact"}"##).unwrap();
        let blue = load(&path).unwrap();
        assert_eq!(blue.accent, Accent::Color(0x0078d4));
        assert_eq!(blue.density, Density::Compact);
        std::fs::write(&path, br#"{"accent":"sparkly","density":"compact"}"#).unwrap();
        let odd = load(&path).unwrap();
        assert_eq!(odd.accent, Accent::IrisPurple);
        assert_eq!(odd.density, Density::Compact);
        for accent in [
            "arke",
            "orange",
            "#C2410C",
            "c2410c",
            "iris",
            "iris_blue",
            "#0067C0",
        ] {
            let legacy = serde_json::json!({"accent": accent, "density": "compact"});
            std::fs::write(&path, serde_json::to_vec(&legacy).unwrap()).unwrap();
            let loaded = load(&path).unwrap();
            assert_eq!(loaded.accent, Accent::IrisPurple);
            assert_eq!(loaded.density, Density::Compact);
        }
        std::fs::write(&path, b"{}").unwrap();
        assert_eq!(load(&path).unwrap().accent, Accent::IrisPurple);
        std::fs::write(&path, br#"{"accent":"iris"}"#).unwrap();
        assert_eq!(load(&path).unwrap().accent, Accent::IrisPurple);
        assert_eq!(Settings::default().accent, Accent::IrisPurple);
        let windows = Settings {
            accent: Accent::Windows,
            ..Settings::default()
        };
        save(&path, &windows).unwrap();
        assert_eq!(load(&path).unwrap().accent, Accent::Windows);
        std::fs::write(&path, br#"{"tint":"accent","material":"mica_alt"}"#).unwrap();
        let look = load(&path).unwrap();
        assert_eq!(
            (look.tint, look.material, look.tint_strength),
            (Tint::Accent, Material::MicaAlt, 100)
        );
        // Acrylic is stored where 0.10 can read it: `mica` plus a `backdrop`.
        std::fs::write(&path, br##"{"tint":"#102030"}"##).unwrap();
        assert_eq!(load(&path).unwrap().tint, Tint::Color(0x10_2030));
        // The file list's color for the frame (#576) is read back as it was chosen.
        std::fs::write(&path, br#"{"tint":"paper"}"#).unwrap();
        assert_eq!(load(&path).unwrap().tint, Tint::Paper);
        assert_eq!(Accent::parse_hex("#0af"), Some(0x00aaff));
        assert_eq!(Accent::parse_hex("0078d4"), Some(0x0078d4));
        assert_eq!(Accent::parse_hex("#0078d"), None);
        assert_eq!(Accent::parse_hex("zzzzzz"), None);
        // What a drag does with no key: read back, and a later version's value is the default.
        std::fs::write(&path, br#"{"drag_default":"copy","density":"compact"}"#).unwrap();
        let copies = load(&path).unwrap();
        assert_eq!(
            copies.drag_default,
            crate::explorer::drop_policy::DragDefault::Copy
        );
        std::fs::write(&path, br#"{"drag_default":"ask","density":"compact"}"#).unwrap();
        let later = load(&path).unwrap();
        assert_eq!(
            later.drag_default,
            crate::explorer::drop_policy::DragDefault::Explorer
        );
        assert_eq!(later.density, Density::Compact);
        // A corrupt file does not panic.
        std::fs::write(&path, b"{not json").unwrap();
        assert_eq!(load(&path), None);
    }

    #[test]
    fn plain_http_allowances_are_per_origin_and_persist() {
        let mut s = Settings::default();
        assert!(s.insecure_http.is_empty(), "nothing is allowed by default");
        s.set_insecure_http("http://u@nas", true);
        s.set_insecure_http("http://u@nas", true);
        s.set_insecure_http("http://u@other", true);
        assert_eq!(s.insecure_http, ["http://u@nas", "http://u@other"]);
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.insecure_http, s.insecure_http);
        s.set_insecure_http("http://u@nas", false);
        assert_eq!(s.insecure_http, ["http://u@other"]);
    }

    /// #528: the status chip is on by default, also in a settings file from before it, and
    /// turned off it stays off.
    #[test]
    fn the_status_chip_is_on_unless_turned_off() {
        assert!(Settings::default().status_chip);
        let old: Settings = serde_json::from_str(r#"{"show_checkboxes": true}"#).unwrap();
        assert!(old.status_chip && old.item_checkboxes());
        let off = Settings {
            status_chip: false,
            ..Settings::default()
        };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&off).unwrap()).unwrap();
        assert!(!back.status_chip);
    }

    #[test]
    fn item_checkboxes_follow_windows_until_iris_has_an_override() {
        let defaults: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(
            defaults.item_checkboxes(),
            crate::platform::sys::system_item_checkboxes()
        );
        assert!(
            serde_json::to_value(defaults)
                .unwrap()
                .get("show_checkboxes")
                .is_none()
        );

        for enabled in [false, true] {
            let json = format!(r#"{{"show_checkboxes":{enabled}}}"#);
            let settings: Settings = serde_json::from_str(&json).unwrap();
            assert_eq!(settings.item_checkboxes(), enabled);
            assert_eq!(
                serde_json::to_value(settings).unwrap()["show_checkboxes"],
                enabled
            );
        }
    }

    #[test]
    fn office_preview_defaults_to_installed_until_overridden() {
        let defaults: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(defaults.office_preview, None);
        assert_eq!(
            defaults.use_office_preview(),
            crate::explorer::preview::office_preview_installed()
        );
        assert!(
            serde_json::to_value(defaults)
                .unwrap()
                .get("office_preview")
                .is_none()
        );

        for enabled in [false, true] {
            let json = format!(r#"{{"office_preview":{enabled}}}"#);
            let settings: Settings = serde_json::from_str(&json).unwrap();
            assert_eq!(settings.office_preview, Some(enabled));
            assert_eq!(settings.use_office_preview(), enabled);
            assert_eq!(
                serde_json::to_value(settings).unwrap()["office_preview"],
                enabled
            );
        }
    }

    #[test]
    fn saved_remote_places_replace_by_url_and_hold_no_password() {
        let mut s = Settings::default();
        let place = |url: &str, key: Option<&str>| RemotePlace {
            url: PathBuf::from(url),
            key_file: key.map(PathBuf::from),
            other: serde_json::Map::new(),
        };
        s.save_remote_place(place("sftp://a@nas", None));
        s.save_remote_place(place("https://dav.example.com/files", None));
        s.save_remote_place(place("sftp://a@nas", Some(r"C:\k\id_ed25519")));
        assert_eq!(s.remote_places.len(), 2, "same URL replaces");
        assert_eq!(
            s.remote_places[0],
            place("sftp://a@nas", Some(r"C:\k\id_ed25519"))
        );
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains("remote_places") && !json.contains("password"));
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(back.remote_places, s.remote_places);
        s.forget_remote_place(Path::new("sftp://a@nas"));
        assert_eq!(
            s.remote_places,
            [place("https://dav.example.com/files", None)]
        );
    }

    #[test]
    fn remembers_the_shares_of_network_folders() {
        let mut s = Settings::default();
        s.remember_share(Path::new(r"C:\Users"));
        s.remember_share(Path::new(r"\\?\C:\x"));
        s.remember_share(Path::new(r"\\wsl.localhost\Ubuntu\home"));
        s.remember_share(Path::new(r"\\wsl$\Ubuntu"));
        assert!(
            s.net_places.is_empty(),
            "local and WSL paths are not remembered"
        );
        s.remember_share(Path::new(r"\\nas\docs\2026\report"));
        s.remember_share(Path::new(r"\\nas\media"));
        s.remember_share(Path::new(r"\\NAS\DOCS\other"));
        assert_eq!(
            s.net_places,
            [PathBuf::from(r"\\NAS\DOCS"), PathBuf::from(r"\\nas\media")],
            "the share itself, case-insensitive, newest first"
        );
        for i in 0..10 {
            s.remember_share(Path::new(&format!(r"\\server{i}\share")));
        }
        assert_eq!(s.net_places.len(), NET_PLACES_MAX);
        assert!(s.net_places.contains(&PathBuf::from(r"\\server9\share")));
        s.forget_share(Path::new(r"\\server9\share"));
        assert!(!s.net_places.contains(&PathBuf::from(r"\\server9\share")));
    }

    #[test]
    fn the_win_e_switch_is_read_without_loading_the_rest() {
        assert!(switch(
            br#"{"win_e_opens_iris":true,"pinned":[]}"#,
            "win_e_opens_iris"
        ));
        assert!(switch(
            b"\xEF\xBB\xBF{\"win_e_opens_iris\":true}",
            "win_e_opens_iris"
        ));
        assert!(!switch(
            br#"{"win_e_opens_iris":false}"#,
            "win_e_opens_iris"
        ));
        assert!(
            !switch(br#"{"open_folders_in_iris":true}"#, "win_e_opens_iris"),
            "off unless set"
        );
        assert!(!switch(b"{ broken", "win_e_opens_iris"));
    }

    #[test]
    fn the_redirection_guard_policy_is_off_by_default_and_per_machine() {
        let key = "redirection_guard_by_policy";
        assert!(!Settings::default().redirection_guard_by_policy);
        let old = parse_settings(br#"{"pinned":[]}"#, Path::new("settings.json")).unwrap();
        assert!(!old.redirection_guard_by_policy, "missing in older files");
        let on = Settings {
            redirection_guard_by_policy: true,
            ..Settings::default()
        };
        let json = serde_json::to_vec(&on).unwrap();
        assert!(switch(&json, key), "read early without loading the rest");
        assert!(!switch(br#"{"pinned":[]}"#, key));
        let back: Settings = serde_json::from_slice(&json).unwrap();
        assert!(back.redirection_guard_by_policy);
        // A policy of this PC: not exported, and an import keeps this PC's.
        let exported = export_json(&on).unwrap();
        assert!(!parse_export(&exported).unwrap().redirection_guard_by_policy);
        assert!(on.imported(Settings::default()).redirection_guard_by_policy);
        assert!(!Settings::default().imported(on).redirection_guard_by_policy);
    }

    #[test]
    fn uninstall_keeps_settings_but_turns_takeover_off() {
        let tmp_dir = tempfile::tempdir().unwrap();
        let dir = tmp_dir.path().to_path_buf();
        let path = dir.join("settings.json");
        assert!(turn_off_takeover(&path), "no file, nothing to do");
        let settings = Settings {
            open_folders_in_iris: true,
            show_hidden: true,
            ..Settings::default()
        };
        save(&path, &settings).unwrap();
        assert!(turn_off_takeover(&path));
        let kept = load(&path).unwrap();
        assert!(!kept.open_folders_in_iris);
        assert!(kept.show_hidden, "other settings stay");
    }

    /// A file from a later version: unknown enum values (also nested, and a value of another
    /// shape), unknown top-level keys (one holding nested objects), unknown keys inside known
    /// structs (kept in their objects) and a higher version.
    const FUTURE: &str = r##"{
        "version": 99,
        "material": "glass",
        "theme": "sepia",
        "update_channel_choice": "beta",
        "tint": {"gradient": ["#102030", "#405060"]},
        "density": "compact",
        "show_hidden": true,
        "accent": "#0078d4",
        "pinned": ["D:\\work"],
        "hidden_sections": ["shelf", "someday"],
        "column_widths": {"name": 300, "rating": 80},
        "session_windows": [
            {"tabs": [{"panes": ["C:\\a"], "page": "downloads", "color": "red"}], "active": 0, "place": null}
        ],
        "future_switch": true,
        "future_look": {"glow": {"strength": 3, "colors": ["#fff", "#000"]}}
    }"##;

    /// The keys of [`FUTURE`] this version doesn't know, kept as they were.
    fn future_keys() -> serde_json::Map<String, serde_json::Value> {
        object(serde_json::json!({
            "future_switch": true,
            "future_look": {"glow": {"strength": 3, "colors": ["#fff", "#000"]}}
        }))
    }

    /// The map of a JSON object, as a struct's kept keys hold it.
    fn object(value: serde_json::Value) -> serde_json::Map<String, serde_json::Value> {
        serde_json::from_value(value).unwrap()
    }

    /// A later version's file loads with every setting this version knows, falls back to the
    /// default only for the values it doesn't know, and saves back with its unknown keys and its
    /// version, in a file 0.10 still reads.
    #[test]
    fn a_later_versions_file_loads_and_keeps_what_this_version_does_not_know() {
        let tmp_dir = tempfile::tempdir().unwrap();
        let path = tmp_dir.path().join("settings.json");
        std::fs::write(&path, FUTURE).unwrap();
        let loaded = load(&path).expect("a later version's file loads");
        let expected = Settings {
            version: 99,
            density: Density::Compact,
            show_hidden: true,
            accent: Accent::Color(0x0078d4),
            pinned: vec![PathBuf::from(r"D:\work")],
            hidden_sections: vec![SidebarSection::Shelf],
            column_widths: ColumnWidths {
                name: Some(300),
                other: object(serde_json::json!({"rating": 80})),
                ..ColumnWidths::default()
            },
            session_windows: vec![SessionWindow {
                session: Session {
                    tabs: vec![SessionTab {
                        workspace: None,
                        groups: Vec::new(),
                        searches: Vec::new(),
                        panes: vec![PathBuf::from(r"C:\a")],
                        active_pane: 0,
                        ratio: 0.5,
                        pinned: false,
                        synced: false,
                        home: false,
                        page: None,
                        other: object(serde_json::json!({"color": "red"})),
                    }],
                    active: 0,
                    workspace: None,
                    other: serde_json::Map::new(),
                },
                place: None,
                taskbar: None,
            }],
            // `material`, `theme`, `update_channel_choice` and `tint`: their defaults.
            other: future_keys(),
            ..Settings::default()
        };
        assert_eq!(loaded, expected);

        save(&path, &loaded).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let saved: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(saved["version"], 99, "a later version's number is kept");
        assert_eq!(saved["future_switch"], true);
        assert_eq!(saved["future_look"], future_keys()["future_look"]);
        assert_eq!(saved["column_widths"]["rating"], 80);
        assert_eq!(saved["session_windows"][0]["tabs"][0]["color"], "red");
        assert_eq!(saved["show_hidden"], true);
        assert_eq!(saved["density"], "compact");
        assert_eq!(saved["material"], "mica");
        assert!(saved.get("backdrop").is_none());
        assert!(
            serde_json::from_slice::<Look010>(&bytes).is_ok(),
            "0.10 reads it"
        );
        assert_eq!(load(&path), Some(loaded), "and it reads back the same");
    }

    /// A later version's keys inside each nested object of the file: a session tab, the session
    /// and its saved workspace, a session window and its place, the window place, the Properties
    /// window's place, a remote place, the column widths, the column view widths and a drive's
    /// table time.
    const FUTURE_NESTED: &str = r#"{
        "show_hidden": true,
        "session": {
            "tabs": [{"panes": ["C:\\a"], "tab_color": "red"}],
            "active": 0,
            "workspace": {"name": "Work", "tabs": [0], "workspace_icon": "star"},
            "session_mark": 1
        },
        "session_windows": [
            {
                "tabs": [{"panes": ["C:\\b"], "tab_color": "blue"}],
                "active": 0,
                "place": {"x": 10, "y": 20, "width": 900, "height": 700, "monitor": "DISPLAY2"},
                "window_mark": {"a": [1, 2]}
            }
        ],
        "window": {"x": 10, "y": 20, "width": 900, "height": 700, "snapped": "left"},
        "properties_window": {"x": 5, "y": 6, "width": 500, "pane": "details"},
        "remote_places": [{"url": "sftp://a@nas", "port_knock": [1, 2, 3]}],
        "column_widths": {"name": 300, "rating": 80},
        "column_view_widths": {"parent": 200, "preview": 400},
        "mft_list": {"C:\\": {"ms": 900, "done": true, "method": "usn"}}
    }"#;

    /// Where each of [`FUTURE_NESTED`]'s unknown keys is (a JSON pointer).
    const FUTURE_NESTED_KEYS: [&str; 12] = [
        "/session/tabs/0/tab_color",
        "/session/workspace/workspace_icon",
        "/session/session_mark",
        "/session_windows/0/tabs/0/tab_color",
        "/session_windows/0/window_mark",
        "/session_windows/0/place/monitor",
        "/window/snapped",
        "/properties_window/pane",
        "/remote_places/0/port_knock",
        "/column_widths/rating",
        "/column_view_widths/preview",
        "/mft_list/C:\\/method",
    ];

    /// A later version's keys inside nested objects load into the object they were in and are
    /// written back there when an unrelated setting changes: going back to an older version (a
    /// nightly or rc to stable) and forward again loses nothing.
    #[test]
    fn a_later_versions_keys_inside_nested_settings_are_kept() {
        let tmp_dir = tempfile::tempdir().unwrap();
        let path = tmp_dir.path().join("settings.json");
        std::fs::write(&path, FUTURE_NESTED).unwrap();
        let mut loaded = load(&path).expect("a later version's file loads");
        let keys = |map: &serde_json::Map<String, serde_json::Value>| {
            map.keys().cloned().collect::<Vec<_>>()
        };
        assert_eq!(keys(&loaded.session.tabs[0].other), ["tab_color"]);
        assert_eq!(keys(&loaded.session.other), ["session_mark"]);
        let workspace = loaded.session.workspace.as_ref().unwrap();
        assert_eq!(keys(&workspace.other), ["workspace_icon"]);
        let window = &loaded.session_windows[0];
        assert_eq!(keys(&window.session.tabs[0].other), ["tab_color"]);
        assert_eq!(
            keys(&window.session.other),
            ["window_mark"],
            "the window's own unknown keys, not its place"
        );
        assert_eq!(keys(&window.place.as_ref().unwrap().other), ["monitor"]);
        assert_eq!(keys(&loaded.window.as_ref().unwrap().other), ["snapped"]);
        assert_eq!(
            keys(&loaded.properties_window.as_ref().unwrap().other),
            ["pane"]
        );
        assert_eq!(keys(&loaded.remote_places[0].other), ["port_knock"]);
        assert_eq!(keys(&loaded.column_widths.other), ["rating"]);
        assert_eq!(loaded.column_widths.name, Some(300));
        assert_eq!(keys(&loaded.column_view_widths.other), ["preview"]);
        assert_eq!(keys(&loaded.mft_list[r"C:\"].other), ["method"]);
        assert!(loaded.other.is_empty(), "none of them at the top level");

        // An unrelated change is saved.
        loaded.show_hidden = false;
        save(&path, &loaded).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let saved: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let future: serde_json::Value = serde_json::from_str(FUTURE_NESTED).unwrap();
        for pointer in FUTURE_NESTED_KEYS {
            assert!(saved.pointer(pointer).is_some(), "{pointer} is lost");
            assert_eq!(saved.pointer(pointer), future.pointer(pointer), "{pointer}");
        }
        assert_eq!(saved["show_hidden"], false);
        assert!(
            serde_json::from_slice::<Look010>(&bytes).is_ok(),
            "0.10 reads it"
        );
        assert_eq!(load(&path), Some(loaded), "and it reads back the same");
    }

    /// A file of this version with nothing unknown in it saves byte for byte as it was, and its
    /// nested objects hold their fields and nothing more: an empty map of kept keys writes
    /// nothing.
    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "one value in every nested object, then each object checked"
    )]
    fn a_current_file_saves_byte_for_byte_as_it_was() {
        let place = WindowPlace {
            x: 10.,
            y: 20.,
            width: 1200.,
            height: 800.,
            maximized: true,
            other: serde_json::Map::new(),
        };
        let session = Session {
            tabs: vec![SessionTab {
                workspace: None,
                groups: Vec::new(),
                searches: Vec::new(),
                panes: vec![PathBuf::from(r"D:\projects"), PathBuf::from(r"D:\notes")],
                active_pane: 1,
                ratio: 0.4,
                pinned: true,
                synced: true,
                home: false,
                page: Some(SessionPage::Recycle),
                other: serde_json::Map::new(),
            }],
            active: 0,
            workspace: Some(SessionWorkspace {
                name: "Work".to_owned(),
                tabs: vec![0],
                other: serde_json::Map::new(),
            }),
            other: serde_json::Map::new(),
        };
        let settings = Settings {
            show_hidden: true,
            session: session.clone(),
            session_windows: vec![SessionWindow {
                session,
                place: Some(place.clone()),
                taskbar: None,
            }],
            window: Some(place),
            properties_window: Some(PropertiesPlace {
                x: 5.,
                y: 6.,
                width: 500.,
                height: Some(400.),
                scale: Some(1.5),
                other: serde_json::Map::new(),
            }),
            remote_places: vec![RemotePlace {
                url: PathBuf::from("sftp://a@nas"),
                key_file: Some(PathBuf::from(r"C:\k\id_ed25519")),
                other: serde_json::Map::new(),
            }],
            column_widths: ColumnWidths {
                name: Some(300),
                ..ColumnWidths::default()
            },
            column_view_widths: ColumnViewWidths {
                parent: Some(200),
                ..ColumnViewWidths::default()
            },
            mft_list: [(
                r"C:\".to_owned(),
                TableTime {
                    ms: 900,
                    done: true,
                    other: serde_json::Map::new(),
                },
            )]
            .into(),
            ..Settings::default()
        };
        let tmp_dir = tempfile::tempdir().unwrap();
        let path = tmp_dir.path().join("settings.json");
        save(&path, &settings).unwrap();
        let first = std::fs::read(&path).unwrap();

        let value: serde_json::Value = serde_json::from_slice(&first).unwrap();
        let keys = |pointer: &str| -> Vec<String> {
            let mut keys: Vec<String> = value
                .pointer(pointer)
                .and_then(serde_json::Value::as_object)
                .unwrap()
                .keys()
                .cloned()
                .collect();
            keys.sort();
            keys
        };
        let tab = ["active_pane", "page", "panes", "pinned", "ratio", "synced"];
        let place = ["height", "maximized", "width", "x", "y"];
        assert_eq!(keys("/session"), ["active", "tabs", "workspace"]);
        assert_eq!(keys("/session/tabs/0"), tab);
        assert_eq!(keys("/session/workspace"), ["name", "tabs"]);
        assert_eq!(
            keys("/session_windows/0"),
            ["active", "place", "tabs", "workspace"]
        );
        assert_eq!(keys("/session_windows/0/tabs/0"), tab);
        assert_eq!(keys("/session_windows/0/place"), place);
        assert_eq!(keys("/window"), place);
        assert_eq!(
            keys("/properties_window"),
            ["height", "scale", "width", "x", "y"]
        );
        assert_eq!(keys("/remote_places/0"), ["key_file", "url"]);
        assert_eq!(
            keys("/column_widths"),
            [
                "attributes",
                "bitrate",
                "created",
                "extension",
                "link_target",
                "location",
                "modified",
                "name",
                "size",
                "type"
            ]
        );
        assert_eq!(keys("/column_view_widths"), ["current", "parent"]);
        assert_eq!(keys("/mft_list/C:\\"), ["done", "ms"]);

        let loaded = load(&path).unwrap();
        assert_eq!(loaded, settings);
        save(&path, &loaded).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), first, "byte for byte");
    }

    /// The keys read or written by code of their own are not kept unread: `backdrop` is written
    /// once, for Acrylic only, and doesn't bring Acrylic back after it was turned off; the old
    /// switches the migrations read and the export marker are dropped.
    #[test]
    fn handled_keys_are_not_kept_or_written_twice() {
        let tmp_dir = tempfile::tempdir().unwrap();
        let path = tmp_dir.path().join("settings.json");
        std::fs::write(
            &path,
            br#"{
                "material": "mica", "backdrop": "acrylic",
                "open_external_in_tab": false, "this_pc_collapsed": true,
                "use_teracopy": false, "space_quicklook": false,
                "arke_settings_export": 1, "future_switch": true
            }"#,
        )
        .unwrap();
        let mut s = load(&path).unwrap();
        assert_eq!(s.material, Material::Acrylic);
        assert!(!s.single_window);
        assert_eq!(s.collapsed_sections, vec![SidebarSection::ThisPc]);
        assert_eq!(
            s.other.keys().collect::<Vec<_>>(),
            ["future_switch"],
            "only the key nothing reads"
        );

        save(&path, &s).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.matches("\"backdrop\"").count(), 1, "{text}");
        for old in HANDLED_KEYS.iter().filter(|k| **k != BACKDROP_KEY) {
            assert!(!text.contains(old), "{old} in {text}");
        }
        assert_eq!(load(&path).unwrap().material, Material::Acrylic);

        s.material = Material::Mica;
        save(&path, &s).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("backdrop"), "{text}");
        assert_eq!(
            load(&path).unwrap().material,
            Material::Mica,
            "not brought back"
        );
    }

    /// A file that exists but doesn't parse, even leniently, is copied aside when it is read at
    /// startup, before the defaults it gets can be saved over it; a missing or readable file is
    /// not copied.
    #[test]
    fn an_unreadable_file_is_copied_aside_before_anything_is_written() {
        let tmp_dir = tempfile::tempdir().unwrap();
        let path = tmp_dir.path().join("settings.json");
        let copies = || -> Vec<PathBuf> {
            std::fs::read_dir(tmp_dir.path())
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .filter(|p| {
                    p.file_name().is_some_and(|n| {
                        n.to_string_lossy().starts_with("settings.json.unreadable-")
                    })
                })
                .collect()
        };
        let broken: [&[u8]; 3] = [b"{ broken", b"[1, 2]", b"null"];
        for bytes in broken {
            std::fs::write(&path, bytes).unwrap();
            let (settings, first_run) = read_at_start(&path);
            assert!(!first_run, "a broken file is not a first run");
            assert_eq!(settings, Settings::default());
            let copies = copies();
            assert_eq!(copies.len(), 1, "one copy");
            assert_eq!(std::fs::read(&copies[0]).unwrap(), bytes);
            assert_eq!(
                std::fs::read(&path).unwrap(),
                bytes,
                "the file is left as it was"
            );
            // The defaults saved over it later leave the copy alone.
            save(&path, &settings).unwrap();
            assert_eq!(std::fs::read(&copies[0]).unwrap(), bytes);
            std::fs::remove_file(&copies[0]).unwrap();
        }

        std::fs::remove_file(&path).unwrap();
        let (settings, first_run) = read_at_start(&path);
        assert!(first_run, "no file: a first run");
        assert_eq!(settings, Settings::default());
        std::fs::write(&path, br#"{"show_hidden": true, "material": "glass"}"#).unwrap();
        let (settings, first_run) = read_at_start(&path);
        assert!(settings.show_hidden && !first_run);
        assert!(
            copies().is_empty(),
            "nothing copied for a missing or readable file"
        );
    }

    /// What 0.11.0 wrote for `settings`: this version's file without the `version` it added (and
    /// no kept keys, which 0.11.0 didn't have).
    fn as_0_11_0_wrote(settings: &Settings) -> serde_json::Value {
        assert!(settings.other.is_empty());
        let mut value = serde_json::to_value(settings).unwrap();
        downgrade_material(&mut value);
        value.as_object_mut().unwrap().remove("version");
        // Through text, as a file is read.
        serde_json::from_slice(&serde_json::to_vec_pretty(&value).unwrap()).unwrap()
    }

    /// Files of 0.10 and of 0.11 with Acrylic load as they did, through the migrations of a file
    /// without a version, and save the same apart from the `version` now written, in a file 0.10
    /// still reads.
    #[test]
    fn files_of_0_10_and_0_11_load_and_save_as_before() {
        let p = PathBuf::from;
        let place = WindowPlace {
            x: 10.,
            y: 20.,
            width: 1200.,
            height: 800.,
            maximized: true,
            other: serde_json::Map::new(),
        };
        let session = Session {
            tabs: vec![SessionTab {
                workspace: None,
                groups: Vec::new(),
                searches: Vec::new(),
                panes: vec![p(r"D:\projects"), p(r"D:\notes")],
                active_pane: 1,
                ratio: 0.5,
                pinned: true,
                synced: false,
                home: false,
                page: Some(SessionPage::Settings),
                other: serde_json::Map::new(),
            }],
            active: 0,
            workspace: None,
            other: serde_json::Map::new(),
        };
        let v0_11 = Settings {
            material: Material::Acrylic,
            tint: Tint::Paper,
            accent: Accent::Color(0x0078d4),
            theme: ThemeMode::Dark,
            dark_shade: DarkShade::Gray,
            density: Density::Comfortable,
            tab_layout: TabLayout::Horizontal,
            new_tab: NewTabAction::Home,
            last_tab: LastTabAction::Home,
            hidden_sections: vec![SidebarSection::Shelf],
            collapsed_sections: vec![SidebarSection::ThisPc],
            search_default: crate::explorer::scope::Scope::Subfolders,
            status_chip: false,
            start_location: StartLocation::LastSession,
            sort_by: SortBy::Modified,
            folders: FolderOrder::AlwaysFirst,
            default_view: ViewMode::Columns,
            nav_scope: NavScope::WithinTab,
            language: Language::Ja,
            update_channel_choice: Some(crate::build_info::Channel::Rc),
            pinned: vec![p(r"D:\projects")],
            favorites: Some(vec![p(r"C:\Users\u\Desktop")]),
            recent: vec![p(r"D:\projects"), p(r"C:\Users\u")],
            net_places: vec![p(r"\\nas\docs")],
            column_widths: ColumnWidths {
                name: Some(320),
                ..ColumnWidths::default()
            },
            menu_pin_owners: [("Edit".to_owned(), "verb:Edit".to_owned())].into(),
            session: session.clone(),
            session_windows: vec![SessionWindow {
                session,
                place: Some(place.clone()),
                taskbar: None,
            }],
            window: Some(place),
            ..Settings::default()
        };
        // 0.10: no Acrylic, no Shelf, and none of the fields 0.11 added.
        let v0_10 = Settings {
            material: Material::MicaAlt,
            hidden_sections: vec![SidebarSection::Network],
            search_default: crate::explorer::scope::Scope::default(),
            status_chip: true,
            taskbar_pins_id: None,
            ..v0_11.clone()
        };
        let mut file_0_10 = as_0_11_0_wrote(&v0_10);
        for added in ["search_default", "status_chip", "taskbar_pins_id"] {
            file_0_10.as_object_mut().unwrap().remove(added);
        }
        let file_0_11 = as_0_11_0_wrote(&v0_11);
        assert_eq!(file_0_11["material"], "mica");
        assert_eq!(file_0_11["backdrop"], "acrylic");

        let tmp_dir = tempfile::tempdir().unwrap();
        let path = tmp_dir.path().join("settings.json");
        for (file, expected) in [(file_0_10, v0_10), (file_0_11, v0_11)] {
            std::fs::write(&path, serde_json::to_vec_pretty(&file).unwrap()).unwrap();
            let loaded = load(&path).unwrap();
            assert_eq!(loaded, expected);
            assert_eq!(loaded.version, SETTINGS_VERSION);
            save(&path, &loaded).unwrap();
            let bytes = std::fs::read(&path).unwrap();
            assert!(
                serde_json::from_slice::<Look010>(&bytes).is_ok(),
                "0.10 reads it"
            );
            let mut saved: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            let version = saved.as_object_mut().unwrap().remove("version");
            assert_eq!(version, Some(SETTINGS_VERSION.into()));
            assert_eq!(saved, as_0_11_0_wrote(&expected));
            assert_eq!(load(&path), Some(loaded));
        }
    }

    /// The migrations run for a file below this version only; a file of this version or later
    /// is read as it is, and a later number is kept.
    #[test]
    fn migrations_run_only_for_older_files() {
        let read = |json: &[u8]| parse_settings(json, Path::new("settings.json")).unwrap();
        let old = read(br#"{"open_external_in_tab": false, "menu_pin_owners": {"x": "-"}}"#);
        assert!(!old.single_window);
        assert_eq!(old.menu_pin_owners["x"], "");
        assert_eq!(old.version, SETTINGS_VERSION, "migrated to this version");
        let current = read(
            br#"{"version": 2, "open_external_in_tab": false, "menu_pin_owners": {"x": "-"}}"#,
        );
        assert!(current.single_window);
        assert_eq!(current.menu_pin_owners["x"], "-");
        assert!(current.other.is_empty(), "the old key is still dropped");
        assert_eq!(read(br#"{"version": 7}"#).version, 7);
        assert_eq!(
            Settings::default().version,
            SETTINGS_VERSION,
            "new settings"
        );
        assert_eq!(MIGRATIONS.len(), SETTINGS_VERSION as usize);
    }

    /// Names saved under the path keys of version 1 (a drive root as `z:`, a `\\?\` path, letter
    /// case) are found after loading, and a drive root stays `z:` so older versions still find it;
    /// a file already at version 2 is read as it is.
    #[cfg(windows)]
    #[test]
    fn path_keyed_maps_are_keyed_again() {
        let read =
            |json: &str| parse_settings(json.as_bytes(), Path::new("settings.json")).unwrap();
        let old = read(
            r#"{
                "version": 1,
                "place_names": {
                    "z:": "Media",
                    "\\\\?\\z:": "Media (verbatim)",
                    "\\\\?\\c:\\users\\me\\nas": "Verbatim",
                    "\\\\?\\unc\\nas\\docs": "Docs (verbatim)",
                    "\\\\nas\\docs": "Docs",
                    "sftp://nas/Home": "Home"
                },
                "favorite_names": {"C:\\Work": "Work"},
                "pinned": ["D:", "C:\\Work"],
                "search_excluded": ["e:"]
            }"#,
        );
        assert_eq!(old.version, SETTINGS_VERSION);
        assert_eq!(old.place_name(Path::new(r"Z:\")), Some("Media"));
        assert_eq!(
            old.place_names["z:"], "Media",
            "a renamed drive keeps the key older versions look up"
        );
        assert!(!old.place_names.contains_key(r"z:\"));
        assert_eq!(
            old.place_name(Path::new(r"C:\Users\Me\NAS")),
            Some("Verbatim")
        );
        assert_eq!(
            old.place_name(Path::new(r"\\NAS\Docs\")),
            Some("Docs"),
            "the key a lookup found before wins"
        );
        assert_eq!(old.place_name(Path::new("sftp://nas/Home")), Some("Home"));
        assert_eq!(old.place_name(Path::new("sftp://nas/home")), None);
        assert_eq!(old.place_names.len(), 4);
        assert_eq!(old.favorite_name(Path::new(r"c:\work\")), Some("Work"));
        assert_eq!(
            old.pinned,
            [PathBuf::from(r"D:\"), PathBuf::from(r"C:\Work")]
        );
        assert_eq!(old.search_excluded, [PathBuf::from(r"e:\")]);

        let current = read(
            r#"{"version": 2, "place_names": {"z:": "Media", "Y:/": "Mixed"}, "pinned": ["D:"]}"#,
        );
        assert_eq!(
            current.place_names["z:"], "Media",
            "a version 2 file keeps a drive root under `z:`, the old key"
        );
        assert_eq!(current.place_name(Path::new(r"Z:\")), Some("Media"));
        assert_eq!(current.place_names["Y:/"], "Mixed", "not migrated again");
        assert_eq!(current.pinned, [PathBuf::from("D:")]);

        // Renaming a drive now writes the old key too.
        let mut renamed = Settings::default();
        renamed.rename_place(Path::new(r"X:\"), "Backup", "");
        assert_eq!(renamed.place_names["x:"], "Backup");
    }

    /// A backup exported from a later version's settings keeps its unknown keys and version
    /// through export and import; Acrylic survives a backup too.
    #[test]
    fn a_backup_of_a_later_versions_settings_keeps_its_unknown_keys() {
        let future = parse_settings(FUTURE.as_bytes(), Path::new("settings.json")).unwrap();
        let bytes = export_json(&future).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["future_switch"], true);
        assert_eq!(value["future_look"], future_keys()["future_look"]);
        assert_eq!(value["version"], 99);
        assert!(value.get(EXPORT_MARK).is_some());

        let back = parse_export(&bytes).unwrap();
        assert_eq!(back.other, future_keys(), "without the export marker");
        assert_eq!(back.version, 99);
        assert!(back.show_hidden && back.density == Density::Compact);
        let applied = Settings::default().imported(back);
        assert_eq!(applied.other, future_keys());
        assert_eq!(applied.version, 99);

        let acrylic = Settings {
            material: Material::Acrylic,
            ..Settings::default()
        };
        let back = parse_export(&export_json(&acrylic).unwrap()).unwrap();
        assert_eq!(back.material, Material::Acrylic);
        assert!(back.other.is_empty());
    }

    /// Reads `json` as a settings object, the way the file is read.
    fn from<T: serde::de::DeserializeOwned>(json: serde_json::Value) -> T {
        serde_json::from_value(json).unwrap()
    }

    /// A session built from the tabs on screen keeps the unknown keys of the session it replaces:
    /// its own, each tab's (found by its folders, wherever it moved), and its workspace's.
    #[test]
    fn a_rebuilt_session_keeps_the_saved_unknown_keys() {
        let saved: Session = from(serde_json::json!({
            "tabs": [
                {"panes": ["C:\\a"], "color": "red"},
                {"panes": ["C:\\b"], "group": 2},
            ],
            "active": 0,
            "workspace": {"name": "Work", "tabs": [0], "icon": "star"},
            "layout": "grid",
        }));
        let mut rebuilt: Session = from(serde_json::json!({
            "tabs": [
                {"panes": ["C:\\b"]},
                {"panes": ["C:\\c"]},
                {"panes": ["C:\\a"], "color": "blue"},
            ],
            "active": 1,
            "workspace": {"name": "Work", "tabs": [2]},
        }));
        rebuilt.keep_unknown_keys_of(&saved);
        assert_eq!(rebuilt.other["layout"], "grid");
        assert_eq!(rebuilt.tabs[0].other["group"], 2);
        assert!(rebuilt.tabs[1].other.is_empty());
        // A key the rebuilt tab has is its own.
        assert_eq!(rebuilt.tabs[2].other["color"], "blue");
        assert_eq!(rebuilt.workspace.unwrap().other["icon"], "star");
    }

    /// Two tabs on the same folder each take one saved tab's keys, and a workspace that was
    /// renamed takes none.
    #[test]
    fn saved_keys_go_to_one_tab_each_and_not_to_another_workspace() {
        let saved: Session = from(serde_json::json!({
            "tabs": [{"panes": ["C:\\a"], "n": 1}, {"panes": ["C:\\a"], "n": 2}],
            "active": 0,
            "workspace": {"name": "Old", "tabs": [0], "icon": "star"},
        }));
        let mut rebuilt: Session = from(serde_json::json!({
            "tabs": [{"panes": ["C:\\a"]}, {"panes": ["C:\\a"]}, {"panes": ["C:\\a"]}],
            "active": 0,
            "workspace": {"name": "New", "tabs": [0]},
        }));
        rebuilt.keep_unknown_keys_of(&saved);
        assert_eq!(rebuilt.tabs[0].other["n"], 1);
        assert_eq!(rebuilt.tabs[1].other["n"], 2);
        assert!(rebuilt.tabs[2].other.is_empty());
        assert!(rebuilt.workspace.unwrap().other.is_empty());
    }

    /// Each open window keeps the keys of the saved window that shares a tab with it: the
    /// window's own (kept in its session's map) and its place's.
    #[test]
    fn open_windows_keep_the_keys_of_the_saved_window_they_share_a_tab_with() {
        let saved: Vec<SessionWindow> = from(serde_json::json!([
            {
                "tabs": [{"panes": ["C:\\a"]}], "active": 0, "monitor": "left",
                "place": {"x": 0.0, "y": 0.0, "width": 800.0, "height": 600.0, "snapped": true},
            },
            {
                "tabs": [{"panes": ["C:\\b"], "color": "red"}], "active": 0, "monitor": "right",
                "place": {"x": 900.0, "y": 0.0, "width": 800.0, "height": 600.0, "snapped": false},
            },
        ]));
        let mut open: Vec<SessionWindow> = from(serde_json::json!([
            {
                "tabs": [{"panes": ["C:\\c"]}, {"panes": ["C:\\b"]}], "active": 0,
                "place": {"x": 10.0, "y": 0.0, "width": 800.0, "height": 600.0},
            },
            {"tabs": [{"panes": ["C:\\d"]}], "active": 0},
        ]));
        SessionWindow::keep_unknown_keys_of(&mut open, &saved);
        assert_eq!(open[0].session.other["monitor"], "right");
        assert_eq!(open[0].session.tabs[1].other["color"], "red");
        let place = open[0].place.as_ref().unwrap();
        assert_eq!(
            (place.x, &place.other["snapped"]),
            (10.0, &serde_json::json!(false))
        );
        assert!(open[1].session.other.is_empty());
    }

    /// A drive's table time learned anew keeps the keys the saved one had.
    #[test]
    fn a_learned_table_time_keeps_the_saved_unknown_keys() {
        let mut times = std::collections::BTreeMap::from([(
            "C:\\".to_owned(),
            from::<TableTime>(serde_json::json!({"ms": 50, "done": false, "disk": "ssd"})),
        )]);
        let took: TableTime = from(serde_json::json!({"ms": 40, "done": true}));
        TableTime::learn(&mut times, "C:\\".to_owned(), took);
        assert_eq!(times["C:\\"].ms, 40);
        assert_eq!(times["C:\\"].other["disk"], "ssd");
    }

    /// Signing in to a saved remote place again keeps the keys it was saved with.
    #[test]
    fn a_remote_place_saved_again_keeps_its_unknown_keys() {
        let mut settings = Settings {
            remote_places: vec![
                from(serde_json::json!({"url": "sftp://me@a/", "label": "A"})),
                from(serde_json::json!({"url": "sftp://me@b/", "port_knock": [1, 2]})),
            ],
            ..Settings::default()
        };
        settings.save_remote_place(from(serde_json::json!({"url": "sftp://me@b/"})));
        let urls: Vec<_> = settings
            .remote_places
            .iter()
            .map(|p| p.url.clone())
            .collect();
        assert_eq!(
            urls,
            [PathBuf::from("sftp://me@b/"), PathBuf::from("sftp://me@a/")]
        );
        assert_eq!(
            settings.remote_places[0].other["port_knock"],
            serde_json::json!([1, 2])
        );
        assert_eq!(settings.remote_places[1].other["label"], "A");
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum IndexSpeed {
    #[default]
    Auto,
    Quiet,
    Fast,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(crate) struct VolumeIndex {
    pub(crate) speed: IndexSpeed,
    pub(crate) external: bool,
    pub(crate) removable: bool,
    pub(crate) keep_days: u32,
    pub(crate) show_offline: bool,
    pub(crate) excluded: Vec<String>,
}

impl Default for VolumeIndex {
    fn default() -> Self {
        Self {
            speed: IndexSpeed::Auto,
            external: true,
            removable: false,
            keep_days: 30,
            show_offline: false,
            excluded: Vec::new(),
        }
    }
}

fn read_index_updates<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<IndexUpdates, D::Error> {
    fn get<T: serde::de::DeserializeOwned>(raw: &serde_json::Value, key: &str, default: T) -> T {
        raw.get(key)
            .and_then(|value| T::deserialize(value).ok())
            .unwrap_or(default)
    }
    let raw = serde_json::Value::deserialize(deserializer)?;
    let defaults = IndexUpdates::default();
    let mut value = IndexUpdates {
        realtime: get(&raw, "realtime", defaults.realtime),
        schedule: get(&raw, "schedule", defaults.schedule),
        day: get(&raw, "day", defaults.day),
        hour: get(&raw, "hour", defaults.hour).min(23),
        interval: get(&raw, "interval", defaults.interval),
        unit: get(&raw, "unit", defaults.unit),
        catch_up: get(&raw, "catch_up", defaults.catch_up),
    };
    value.interval = value.normalized_interval();
    Ok(value)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum IndexScheduleMode {
    #[default]
    #[serde(alias = "smart")]
    Automatic,
    Calendar,
    Interval,
    Never,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum IndexDay {
    #[default]
    Daily,
    Sunday,
    Monday,
    Tuesday,
    Wednesday,
    Thursday,
    Friday,
    Saturday,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum IndexIntervalUnit {
    Minutes,
    #[default]
    Hours,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(crate) struct IndexUpdates {
    pub(crate) realtime: bool,
    pub(crate) schedule: IndexScheduleMode,
    pub(crate) day: IndexDay,
    pub(crate) hour: u8,
    pub(crate) interval: u32,
    pub(crate) unit: IndexIntervalUnit,
    pub(crate) catch_up: bool,
}

impl Default for IndexUpdates {
    fn default() -> Self {
        Self {
            realtime: true,
            schedule: IndexScheduleMode::Automatic,
            day: IndexDay::Daily,
            hour: 3,
            interval: 6,
            unit: IndexIntervalUnit::Hours,
            catch_up: true,
        }
    }
}

impl IndexIntervalUnit {
    pub(crate) const fn bounds(self) -> (u32, u32) {
        match self {
            // Bound both units to a u32's worth of minutes. This fits the platform
            // clock and lets the user choose intervals longer than a week.
            Self::Minutes => (5, u32::MAX),
            Self::Hours => (1, u32::MAX / 60),
        }
    }
}

impl IndexUpdates {
    pub(crate) fn normalized_interval(self) -> u32 {
        let (min, max) = self.unit.bounds();
        self.interval.clamp(min, max)
    }

    fn policy(self) -> iris_core::index_service::UpdatePolicy {
        use iris_core::index_service::{ScanSchedule, UpdatePolicy, Weekday};
        let schedule = match self.schedule {
            IndexScheduleMode::Calendar => ScanSchedule::Calendar {
                weekday: match self.day {
                    IndexDay::Daily => None,
                    IndexDay::Sunday => Some(Weekday::Sunday),
                    IndexDay::Monday => Some(Weekday::Monday),
                    IndexDay::Tuesday => Some(Weekday::Tuesday),
                    IndexDay::Wednesday => Some(Weekday::Wednesday),
                    IndexDay::Thursday => Some(Weekday::Thursday),
                    IndexDay::Friday => Some(Weekday::Friday),
                    IndexDay::Saturday => Some(Weekday::Saturday),
                },
                hour: self.hour.min(23),
            },
            IndexScheduleMode::Interval => {
                let amount = u64::from(self.normalized_interval());
                let interval = match self.unit {
                    IndexIntervalUnit::Minutes => std::time::Duration::from_mins(amount),
                    IndexIntervalUnit::Hours => std::time::Duration::from_hours(amount),
                };
                ScanSchedule::Interval(interval)
            }
            IndexScheduleMode::Never => ScanSchedule::Never,
            IndexScheduleMode::Automatic => {
                ScanSchedule::Interval(std::time::Duration::from_hours(24))
            }
        };
        UpdatePolicy {
            realtime: self.realtime,
            schedule,
            catch_up: self.schedule == IndexScheduleMode::Automatic || self.catch_up,
        }
    }
}

impl Settings {
    pub(crate) fn index_update_policy(&self) -> iris_core::index_service::UpdatePolicy {
        self.search_index_updates.policy()
    }

    pub(crate) fn index_exclusions(&self) -> impl Iterator<Item = &PathBuf> {
        self.search_excluded.iter()
    }

    pub(crate) fn exclude_index_folder(&mut self, path: PathBuf) {
        if !self
            .index_exclusions()
            .any(|existing| iris_core::path::same(existing, &path))
        {
            self.search_excluded.push(path);
        }
    }

    pub(crate) fn restore_index_folder(&mut self, path: &std::path::Path) {
        self.search_excluded
            .retain(|p| !iris_core::path::same(p, path));
    }

    pub(crate) fn clear_index_exclusions(&mut self) {
        self.search_excluded.clear();
    }
}

#[cfg(test)]
mod index_settings_tests {
    use super::*;

    #[test]
    fn existing_configs_keep_realtime_monitoring() {
        let settings: Settings = serde_json::from_str("{}").unwrap();
        assert!(settings.index_update_policy().realtime);
        assert_eq!(settings.search_index_updates, IndexUpdates::default());
    }

    #[test]
    fn old_update_modes_preserve_manual_and_interval_choices() {
        use iris_core::index_service::ScanSchedule;
        let manual = decode(br#"{"version":3,"search_update_mode":"manual"}"#).unwrap();
        assert!(!manual.index_update_policy().realtime);
        assert_eq!(manual.index_update_policy().schedule, ScanSchedule::Never);
        assert!(!manual.other.contains_key("search_update_mode"));
        for (input, hours) in [
            ("hour", 1),
            ("six_hours", 6),
            ("twelve_hours", 12),
            ("day", 24),
        ] {
            let json = format!(
                r#"{{"version":3,"search_update_mode":"scheduled","search_update_interval":"{input}"}}"#
            );
            let loaded = decode(json.as_bytes()).unwrap();
            assert!(!loaded.index_update_policy().realtime);
            assert_eq!(
                loaded.index_update_policy().schedule,
                ScanSchedule::Interval(std::time::Duration::from_hours(hours))
            );
        }
        let active = decode(br#"{"version":3,"search_update_mode":"realtime"}"#).unwrap();
        assert!(active.index_update_policy().realtime);
        assert_eq!(
            active.search_index_updates.schedule,
            IndexScheduleMode::Automatic
        );
        assert_eq!(
            active.index_update_policy().schedule,
            ScanSchedule::Interval(std::time::Duration::from_hours(24))
        );
    }

    #[test]
    fn smart_configs_migrate_to_automatic_without_enabling_monitoring() {
        let settings: Settings = serde_json::from_str(
            r#"{"search_index_updates":{"schedule":"smart","realtime":false,"catch_up":false}}"#,
        )
        .unwrap();
        assert_eq!(
            settings.search_index_updates.schedule,
            IndexScheduleMode::Automatic
        );
        let policy = settings.index_update_policy();
        assert!(!policy.listens());
        assert!(policy.catch_up);
        assert_eq!(
            policy.schedule,
            iris_core::index_service::ScanSchedule::Interval(std::time::Duration::from_hours(24))
        );
        assert_eq!(
            serde_json::to_value(settings.search_index_updates).unwrap()["schedule"],
            "automatic"
        );
    }

    #[test]
    fn index_interval_has_a_unit_aware_floor_and_safe_field_fallbacks() {
        use iris_core::index_service::ScanSchedule;
        let read = |text: &str| decode(text.as_bytes()).unwrap();
        let a = read(
            r#"{"search_index_updates":{"realtime":false,"schedule":"interval","interval":2,"unit":"minutes"}}"#,
        );
        assert_eq!(
            a.index_update_policy().schedule,
            ScanSchedule::Interval(std::time::Duration::from_mins(5))
        );
        assert!(!a.index_update_policy().realtime);
        let b = read(
            r#"{"search_index_updates":{"realtime":false,"schedule":"interval","interval":0,"unit":"hours"}}"#,
        );
        assert_eq!(
            b.index_update_policy().schedule,
            ScanSchedule::Interval(std::time::Duration::from_hours(1))
        );
        let c = read(
            r#"{"search_index_updates":{"realtime":false,"schedule":"interval","interval":4294967295,"unit":"hours","hour":-1}}"#,
        );
        assert_eq!(
            c.index_update_policy().schedule,
            ScanSchedule::Interval(std::time::Duration::from_hours(u64::from(u32::MAX / 60)))
        );
        assert_eq!(c.search_index_updates.hour, 3);
        assert!(!c.index_update_policy().realtime);
    }

    #[test]
    fn old_automatic_exclusions_are_retired_without_removing_manual_choices() {
        let manual = PathBuf::from(r"C:\work\manual");
        let auto = PathBuf::from(r"C:\work\automatic");
        let json = serde_json::json!({"search_auto_exclude":true,"search_auto_excluded":[auto,manual],"search_excluded":[manual],"search_auto_allowed":[auto]});
        let settings = decode(&serde_json::to_vec(&json).unwrap()).unwrap();
        assert_eq!(settings.search_excluded, [manual]);
        let saved = serde_json::to_value(settings).unwrap();
        assert!(saved.get("search_auto_excluded").is_none());
        assert!(saved.get("search_auto_exclude").is_none());
        assert!(saved.get("search_auto_allowed").is_none());
    }

    #[test]
    fn favorite_color_persists_per_user_group_not_default_favorites() {
        let mut settings = Settings::default();
        let default_fav = Path::new(r"C:\Work\DefaultFav");
        let grouped = Path::new(r"C:\Work\Design");
        settings.pinned.push(default_fav.to_path_buf());
        settings.create_favorite_group("Projects");
        settings.favorite_groups[0]
            .folders
            .push(grouped.to_path_buf());

        assert_eq!(settings.favorite_color(default_fav), None);
        assert_eq!(settings.favorite_color(grouped), None);

        settings.set_favorite_group_color("Projects", Some(0x2F_74_F5));
        assert_eq!(settings.favorite_group_color("projects"), Some(0x2F_74_F5));
        assert_eq!(
            settings.favorite_color(Path::new(r"c:\work\design\")),
            Some(0x2F_74_F5)
        );
        assert_eq!(settings.favorite_color(default_fav), None);

        let saved = serde_json::to_string(&settings).unwrap();
        let restored: Settings = serde_json::from_str(&saved).unwrap();
        assert_eq!(restored.favorite_color(grouped), Some(0x2F_74_F5));

        let mut cleared = restored;
        cleared.set_favorite_group_color("Projects", None);
        assert_eq!(cleared.favorite_color(grouped), None);
    }

    #[test]
    fn mouse_gesture_bindings_and_stroke_normalization() {
        assert_eq!(normalize_gesture_stroke("drr u l"), "DRUL");
        assert_eq!(format_gesture_stroke("DR"), "↓ →");
        let settings = Settings::default();
        assert_eq!(
            settings.mouse_gesture_action("r"),
            Some(&GestureAction::GoBack)
        );
        assert_eq!(
            settings.mouse_gesture_action("L"),
            Some(&GestureAction::GoForward)
        );
        assert_eq!(
            settings.mouse_gesture_action("DR"),
            Some(&GestureAction::CloseTab)
        );
        assert_eq!(settings.swipe_right_action, GestureAction::GoBack);
        assert_eq!(settings.swipe_left_action, GestureAction::GoForward);
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Programs {
    pub(crate) own_commands: Vec<crate::own_commands::Command>,
    pub(crate) external_copy: Option<String>,
    /// The external preview program, and what it is sent as the selection moves.
    pub(crate) external_preview: Option<(String, String)>,
    /// Programs for "Open with".
    pub(crate) open_with: Vec<PathBuf>,
}

#[test]
fn imported_programs_require_a_separate_choice() {
    let old = Settings {
        external_copy: "mine".into(),
        ..Settings::default()
    };
    let from = Settings {
        external_copy: "new".into(),
        external_preview: "preview".into(),
        external_preview_switch: "--open".into(),
        open_with_extra: vec![PathBuf::from("editor.exe")],
        ..Settings::default()
    };
    let programs = old.offered_by(&from);
    let mut next = old.imported(from);
    assert_eq!(next.external_copy, "mine");
    assert!(next.external_preview.is_empty() && next.open_with_extra.is_empty());
    next.take_programs(programs);
    assert_eq!(next.external_copy, "new");
    assert_eq!(next.external_preview_switch, "--open");
    assert_eq!(next.open_with_extra.len(), 1);
    assert_eq!(next.before_import(old.clone()), old);
}

#[test]
fn bad_profile_fields_leave_valid_list_members_and_unknown_keys_intact() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    std::fs::write(
        &path,
        br#"{"show_hidden":"no","pinned":["one",false,"two"],"future":123}"#,
    )
    .unwrap();
    let (s, first) = read_at_start(&path);
    assert!(!first);
    assert_eq!(s.pinned, [PathBuf::from("one"), PathBuf::from("two")]);
    save(&path, &s).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(json["future"], 123);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
}
