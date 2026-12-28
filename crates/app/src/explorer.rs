//! Contents of one tab: toolbar (back/forward/up/refresh, path bar, filter box), sidebar,
//! virtualized file list (or subfolder search results) and status bar. The tab strip lives in
//! `workspace.rs`.
//!
//! Everything here runs on the UI thread and must not do file system or Shell I/O.
//! Directory I/O goes through `DirService`, search through `SearchService`, and Shell calls run
//! on background threads. Results come back over flume channels and are handled in `handle_event`.

use rust_i18n::t;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyBinding, Pixels, ScrollStrategy,
    SharedString, Subscription, Task, UniformListScrollHandle, Window, actions, prelude::*, px,
};
use iris_core::{
    DirModel, DirService, Entry, Fs, Gen, History, IoEvent, ListTiming, NavKind, NavPage,
    SearchResults, SearchService, Selection, SortSpec, TypeAhead,
};

pub(crate) mod menu;
#[cfg(test)]
pub(crate) use menu::{
    ContextMenu as ContextMenuForTest, MenuCommand, MenuEntry as MenuEntryForTest,
};
mod backdrop;
mod batch_rename;
pub(crate) use batch_rename::BatchOptions;
mod archive;
pub(crate) use archive::ArchiveFolderState;
pub(crate) mod ahead;
mod bin_ask;
pub(crate) mod checks;
mod cloud;
mod columns;
mod compare;
pub(crate) mod confirm;
mod conflict_dialog;
mod conflicts;
mod copying;
mod details;
pub(crate) use details::text_width;
mod dnd;
pub(crate) use dnd::runs_dropped_files;
pub(crate) use dnd::stage_temp_drop;
pub(crate) use dnd::{archive_drop_hint, report_archive_drop};
// The shared drop policy: every place that takes drops asks it (through `dnd.rs`).
mod address;
mod bitlocker;
pub(crate) mod drop_policy;
pub(crate) mod elevate;
mod events;
mod extract_undo;
mod filters;
mod fold;
mod folder_view;
mod frame;
mod gestures;
pub(crate) mod groups;
mod icons;
pub(crate) use dnd::keys_changed_mid_drag;
pub(crate) mod late_files;
mod layout;
mod localized_names;
mod markdown_view;
pub(crate) mod marquee;
mod navigation;
pub(crate) use navigation::{PlacesTarget, reload_places_of};
mod op_view;
pub(crate) mod ops;
pub(crate) use address::TabLocation;
mod path_bar;
pub(crate) use path_bar::{omnibox_accessory_appear, omnibox_submit_pill};
mod path_edit;
pub(crate) mod preview;
mod refresh_flash;
#[cfg(test)]
pub(crate) use refresh_flash::TINT as REFRESH_TINT;
pub(crate) mod scope;
mod search;
mod search_draft;
mod search_dropdown;
mod search_format_row;
mod search_parts;
pub(crate) use preview::popup_preview_column;
pub(crate) mod list_ime;
pub(crate) mod search_select;
mod selection;
mod selection_totals;
mod shelf_ops;
pub(crate) mod similar;
pub(crate) mod sizes;
mod sort_filter;
mod sortopts;
mod status_chip;
mod toolbar;
mod top_bar;
mod tree;
#[cfg(test)]
pub(crate) use sizes::{FolderSize, outdate as outdate_sizes};
mod version_marks;
mod view;
mod viewopts;

pub(crate) use dnd::{
    Added, DragPreview, DraggedFiles, DraggingOutside, DropPlace, Look, PendingDragOut,
    PendingDrop, RecycledDrag, RightDrag, ScrollAxis, ShelfDrag, TakesDrops, archive_target,
    clear_drop_hover, decide_other, edge_scroller, end_list_drag, favorite_leaves_at,
    forget_shortcuts, hovered_at, list_drag_ended, new_drop_folder, report_nothing, stop_drag,
    told_highlight,
};
#[cfg(test)]
pub(crate) use dnd::{ListDragStart, decide_for_test, drop_for_test, drop_hover_for_test};
pub(crate) use icons::{
    IconSize, ZoomTarget, lines_per_notch, take_steps, wheel_notches, zoom as icon_zoom,
};
pub(crate) use layout::{SharedPreview, shared_preview};
pub(crate) use menu::{app_name, open_with_list, pin_is_submenu};
// The keys of a menu, which the window's own menus (`workspace/sidebar/menu.rs`) answer too.
pub(crate) use menu::{
    MenuConfirm, MenuDismiss, MenuDown, MenuEnd, MenuHome, MenuLeft, MenuRight, MenuUp,
};
// The access keys of those menus, drawn and told as the file list's menu does.
pub(crate) use menu::{Cues, access_key_text, access_text, assign_access};
#[cfg(test)]
pub(crate) use preview::VideoShown;
pub(crate) use preview::{EmbeddedPreview, PreviewStatusEvent};
#[cfg(test)]
pub(crate) use preview::{PreviewBody, PreviewData};
#[cfg(test)]
pub(crate) use preview::{Saved, saved_since, take_built_rows_for_test};

// What the Properties window asks before and after a rename, as the list does.
pub(crate) use confirm::{ConfirmButton, ConfirmKeys, admin_item, confirm_keys, extension_changed};
pub(crate) use conflicts::Answers;
#[cfg(test)]
pub(crate) use conflicts::Choice;
pub(crate) use ops::commit_problem;
pub(crate) use ops::{
    CopyFiles, DeleteFiles, NewFolder, PasteFiles, RedoFileOp, RedoStack, RenameFile, UndoFileOp,
    UndoHistory,
};
#[cfg(test)]
pub(crate) use ops::{changes_share_list, typing_problem};
pub(crate) use path_bar::{address_field, breadcrumb_chip};
pub(crate) use view::buttons::{
    caption_buttons, caption_buttons_with_inset, ghost_button, icon_ink,
};
pub(crate) use view::cells::{colored_folder_icon, kind_icon, shown_name};
#[cfg(test)]
pub(crate) use view::cells::{date_cell, location_box};
pub(crate) use view::toasts::comparison_toast;
pub(crate) use view::toasts::error_toast_keyed;
#[cfg(feature = "plugins")]
pub(crate) use view::toasts::plugin_notification_toast;
pub(crate) use view::toasts::{Progress as NotificationProgress, extension_install_toast};

use crate::bench::Bench;
use crate::media::MediaStore;
use crate::redraw::Stores;
use crate::settings::{Density, SettingsStore};
use crate::shell::WindowRef;
use crate::shell::{Place, Shell};
use crate::text_input::TextInput;

actions!(
    explorer,
    [
        SelectPrev,
        SelectNext,
        SelectPageUp,
        SelectPageDown,
        SelectFirst,
        SelectLast,
        ExtendPrev,
        ExtendNext,
        ExtendPageUp,
        ExtendPageDown,
        ExtendFirst,
        ExtendLast,
        /// Ctrl+arrows, Ctrl+Home and Ctrl+End: move the cursor and leave the selection as it is,
        /// to pick items that aren't next to each other with Ctrl+Space (D#1160).
        CursorPrev,
        CursorNext,
        CursorLeft,
        CursorRight,
        CursorFirst,
        CursorLast,
        SelectAll,
        SpacePreview,
        InvertSelection,
        ToggleCursor,
        Escape,
        OpenSelected,
        OpenInNewTab,
        OpenInSplit,
        /// Alt+Enter: the Properties window for the selection.
        ShowProperties,
        OpenLocation,
        GoUp,
        GoBack,
        GoForward,
        Refresh,
        FocusPathBar,
        FocusFilter,
        FocusSearch,
        /// Ctrl+K: the search box, searching the whole computer.
        FocusComputerSearch,
        ToggleSearchMode,
        ToggleHidden,
        /// Ctrl+Shift+C: quoted paths of the selection, one per line, or the current folder if
        /// nothing is selected.
        CopyAsPath,
        CopyPathPlain,
        CopyPathForwardSlash,
        ExpandAllGroups,
        CollapseAllGroups,
        MoveLeft,
        MoveRight,
        ExtendLeft,
        ExtendRight,
        ViewDetails,
        /// Large icons (Ctrl+Shift+2).
        ViewIcons,
        /// Extra large icons (Ctrl+Shift+1).
        ViewIconsExtraLarge,
        /// Medium icons (Ctrl+Shift+3).
        ViewIconsMedium,
        /// Small icons (Ctrl+Shift+4).
        ViewIconsSmall,
        ViewColumns,
        /// Details view: folders expand in the list (setting, also in the view options flyout).
        ToggleTree,
        CopyToPeer,
        MoveToPeer,
        FocusOtherPane,
        /// Ctrl+Shift+A: put the selection on the shelf.
        AddToShelf,
        /// Ctrl+= / Ctrl+- / Ctrl+0 in Quick Look: zoom the preview in, out, back to normal.
        LookZoomIn,
        LookZoomOut,
        LookZoomReset,
        /// Ctrl+Shift+Enter in Quick Look: choose the app to open the item with.
        LookOpenWith,
    ]
);

pub(crate) fn bind_keys(cx: &mut App) {
    // The confirmation and conflict dialogs' Tab and Enter (the window binds them too).
    crate::components::dialog::bind_keys(cx);
    path_bar::bind_keys(cx);
    view::toasts::bind_keys(cx);
    view::list::bind_failed_keys(cx);
    crate::properties::bind_keys(cx);
    let list = Some("FileList");
    let root = Some("Explorer");
    let address = Some("PathBar");
    cx.bind_keys([
        KeyBinding::new("up", SelectPrev, list),
        KeyBinding::new("down", SelectNext, list),
        KeyBinding::new("pageup", SelectPageUp, list),
        KeyBinding::new("pagedown", SelectPageDown, list),
        KeyBinding::new("home", SelectFirst, list),
        KeyBinding::new("end", SelectLast, list),
        KeyBinding::new("shift-up", ExtendPrev, list),
        KeyBinding::new("shift-down", ExtendNext, list),
        KeyBinding::new("shift-pageup", ExtendPageUp, list),
        KeyBinding::new("shift-pagedown", ExtendPageDown, list),
        KeyBinding::new("shift-home", ExtendFirst, list),
        KeyBinding::new("shift-end", ExtendLast, list),
        // Ctrl+PageUp and Ctrl+PageDown stay the tab switch.
        KeyBinding::new("ctrl-up", CursorPrev, list),
        KeyBinding::new("ctrl-down", CursorNext, list),
        KeyBinding::new("ctrl-left", CursorLeft, list),
        KeyBinding::new("ctrl-right", CursorRight, list),
        KeyBinding::new("ctrl-home", CursorFirst, list),
        KeyBinding::new("ctrl-end", CursorLast, list),
        KeyBinding::new("ctrl-a", SelectAll, list),
        KeyBinding::new("space", SpacePreview, list),
        KeyBinding::new("ctrl-space", ToggleCursor, list),
        KeyBinding::new("escape", Escape, list),
        KeyBinding::new("enter", OpenSelected, list),
        KeyBinding::new("ctrl-enter", OpenInNewTab, list),
        KeyBinding::new("shift-enter", OpenLocation, list),
        KeyBinding::new("alt-enter", ShowProperties, list),
        KeyBinding::new("ctrl-alt-enter", ShowProperties, list),
        KeyBinding::new("backspace", GoUp, list),
        // Grid view: move one cell left or right (no-op in details view).
        // Details view with the folder tree on: expand/collapse.
        KeyBinding::new("left", MoveLeft, list),
        KeyBinding::new("right", MoveRight, list),
        KeyBinding::new("shift-left", ExtendLeft, list),
        KeyBinding::new("shift-right", ExtendRight, list),
        // Dual pane: Alt+C copies and Alt+M moves to the other side (as in OneCommander). Tab and
        // Shift+Tab reach the other pane as the next and previous stop (`workspace.rs`), so
        // there is no separate key to switch (`FocusOtherPane` stays as a command).
        // Total Commander's F5/F6 are avoided on purpose: F5 is refresh on Windows, and a slip
        // would copy files.
        // Without a split these keys fall through to other handlers.
        KeyBinding::new("alt-c", CopyToPeer, list),
        KeyBinding::new("alt-m", MoveToPeer, list),
        // Only while Quick Look is open; otherwise they pass on.
        KeyBinding::new("ctrl-=", LookZoomIn, list),
        KeyBinding::new("ctrl--", LookZoomOut, list),
        KeyBinding::new("ctrl-0", LookZoomReset, list),
        KeyBinding::new("ctrl-shift-enter", LookOpenWith, list),
        KeyBinding::new("shift-enter", OpenLocation, address),
        KeyBinding::new("alt-up", GoUp, root),
        KeyBinding::new("alt-left", GoBack, root),
        KeyBinding::new("alt-right", GoForward, root),
        KeyBinding::new("f5", Refresh, root),
        KeyBinding::new("ctrl-r", Refresh, root),
        KeyBinding::new("ctrl-l", FocusPathBar, root),
        KeyBinding::new("alt-d", FocusPathBar, root),
        KeyBinding::new("ctrl-f", FocusFilter, root),
        KeyBinding::new("ctrl-shift-f", FocusSearch, root),
        KeyBinding::new("ctrl-k", FocusComputerSearch, root),
        KeyBinding::new("alt-s", ToggleSearchMode, root),
        KeyBinding::new("ctrl-h", ToggleHidden, root),
        KeyBinding::new("ctrl-shift-c", CopyAsPath, root),
        KeyBinding::new("ctrl-shift-a", AddToShelf, root),
    ]);
    // Same as Explorer: Ctrl+Shift+6 details, Ctrl+Shift+1/2/3/4 extra large, large, medium and
    // small icons.
    // On Windows Shift+digit produces a symbol (Shift+2 = @). KeyBinding::new doesn't map that, so
    // KeyBinding::load is needed to apply the platform keyboard mapping or the keys never match.
    let platform_bindings: Vec<KeyBinding> = [
        (
            "ctrl-shift-6",
            Box::new(ViewDetails) as Box<dyn gpui::Action>,
        ),
        ("ctrl-shift-1", Box::new(ViewIconsExtraLarge)),
        ("ctrl-shift-2", Box::new(ViewIcons)),
        ("ctrl-shift-3", Box::new(ViewIconsMedium)),
        ("ctrl-shift-4", Box::new(ViewIconsSmall)),
    ]
    .into_iter()
    .filter_map(|(keys, action)| {
        let context = gpui::KeyBindingContextPredicate::parse("Explorer")
            .ok()
            .map(std::rc::Rc::new);
        KeyBinding::load(keys, action, context, false, None, cx).ok()
    })
    .collect();
    cx.bind_keys(platform_bindings);
    scope::bind_keys(cx);
    ops::bind_keys(cx);
    confirm::bind_keys(cx);
    conflict_dialog::bind_keys(cx);
    menu::bind_keys(cx);
}

/// Up to this many items, filter inline on the UI thread (microseconds) to avoid an extra frame of
/// flicker. Pages that filter their own items do the same (`page_filter.rs`).
pub(crate) const INLINE_FILTER_MAX: usize = 3_000;

/// Button on the error banner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ErrorAction {
    /// Try opening this location again.
    Retry(PathBuf),
    /// Log in to the share containing this location, then open it.
    Login(PathBuf),
    /// Ask for a BitLocker password and then continue navigation.
    UnlockDrive(BitLockerRequest),
    /// Run this file operation again: the items of a failed one that are worth retrying (a
    /// program had them open, say).
    RetryOp(Box<crate::shell::FileOp>),
    /// Open this archive with the app Windows has for it: Iris can't read how it is compressed
    /// (#341).
    OpenDefault(PathBuf),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BitLockerRequest {
    path: PathBuf,
    kind: NavKind,
    select: Vec<Arc<str>>,
}

#[derive(Clone)]
pub(crate) struct Services {
    pub(crate) fs: Arc<dyn Fs>,
    pub(crate) shell: Arc<dyn Shell>,
    /// SFTP and WebDAV servers (sign-in, host keys); `fs` and `shell` already route remote
    /// paths there.
    pub(crate) remotes: Arc<iris_remote::Remotes>,
}

pub(crate) enum AppEvent {
    Io(IoEvent),
    Search(SearchResults),
    SearchPart(search_parts::Partition, SearchResults),
    Places(u64, Vec<Place>),
    /// Refreshed disk capacity: (root, (free, total)).
    DiskSpace(
        Arc<crate::platform::path_request::PathRequest>,
        Vec<(PathBuf, (u64, u64))>,
    ),
    OpenFailed {
        path: PathBuf,
        error: crate::shell::ShellError,
    },
    RecycleListChanged,
    ClipboardSet {
        result: Result<u32, crate::shell::ShellError>,
        cut: bool,
        count: usize,
        parent: PathBuf,
        names: std::collections::HashSet<Arc<str>>,
    },
    OpFinished {
        verb: &'static str,
        result: Result<crate::shell::OpOutcome, crate::shell::ShellError>,
        /// Boxed: the follow-up is large and events stay small.
        follow: Box<ops::OpFollowUp>,
    },
    /// A copy or move found names taken in its destination and waits for the user to say what to
    /// do about them (`conflicts.rs`, `conflict_dialog.rs`).
    ConflictAsk(Box<conflicts::Ask>),
    /// Some items of a delete don't fit the Recycle Bin, and it waits for the user to say what to
    /// do before anything moves (`bin_ask.rs`, `confirm.rs`).
    BinAsk(Box<bin_ask::Ask>),
    /// A command of Windows' own menu ended: it may have pinned a folder to Quick Access (#1735).
    ShellCommandDone,
    /// Status bar message (Ok) or error (Err), already as display text.
    Notice(Result<String, String>),
    /// Open this folder in Iris (e.g. a shortcut to a folder).
    OpenFolder(PathBuf),
    FolderShortcutResolved(Gen, PathBuf, Option<PathBuf>),
    OpenArchive(PathBuf),
    /// Go to the item's folder and select it ("Open file location" on a shortcut).
    RevealPath(PathBuf),
    /// Progress of the extraction or compression with this progress center id.
    ExtractProgress {
        job: u64,
        progress: iris_core::archive::ExtractProgress,
    },
    /// One subfolder's progress or result, tied to the originating listing.
    FolderSize {
        job: u64,
        name: Arc<str>,
        size: sizes::FolderSize,
        ticket: Option<sizes::SizeTicket>,
    },
    CompressDone {
        job: u64,
        proof: Option<Arc<crate::platform::types::RemovalSnapshot>>,
        result: Result<iris_core::archive::CompressSummary, iris_core::archive::ArchiveError>,
        name: String,
        dest: PathBuf,
    },
    ExtractDone {
        job: u64,
        result: Result<iris_core::archive::ExtractSummary, iris_core::archive::ArchiveError>,
        folder: Option<String>,
        undo: extract_undo::ExtractUndo,
    },
    /// The queued extraction or compression with this id was cancelled before it started.
    ArchiveJobDropped(u64),
    PdfTurn {
        generation: u64,
        request: u64,
        data: preview::PreviewData,
    },
    Preview {
        generation: u64,
        data: preview::PreviewData,
    },
    /// A page rendered for the preview pane's page list
    PanePdfPage(preview::RenderedPage),
    /// More of a previewed text file: its index, or lines read as they come into view.
    PreviewText {
        generation: u64,
        update: preview::TextUpdate,
    },
    /// Full file metadata for a Home card or recent entry.
    PreviewEntry {
        generation: u64,
        entry: iris_core::Entry,
    },
    /// Creation time of the previewed item, read when its entry came without one (search hits).
    PreviewCreated {
        generation: u64,
        created: std::time::SystemTime,
    },
    /// A previewed video's or audio file's details (frame size, length, bitrate).
    PreviewMedia {
        generation: u64,
        details: iris_core::media_info::MediaDetails,
    },
    /// High-resolution image for Quick Look's actual-size mode.
    ZoomImage {
        generation: u64,
        image: Option<Arc<gpui::RenderImage>>,
    },
    /// A listing, change or failure for the column view's parent column (`column` tells it apart
    /// from an earlier parent's).
    ParentIo {
        column: u64,
        event: IoEvent,
    },
    /// Link target column: where these links in the folder listed as `generation` point (`None`
    /// when unreadable).
    LinkTargets {
        generation: Gen,
        found: Vec<(Arc<str>, Option<PathBuf>)>,
    },
    /// Path bar: folders for a breadcrumb dropdown or autocomplete.
    PathFolders {
        request: u64,
        dir: PathBuf,
        /// Every folder, hidden ones included; consumers apply the hidden rules.
        folders: Vec<Entry>,
    },
    /// Listing or change for a folder expanded in the Details view tree (`explorer/tree.rs`).
    Tree {
        node: u64,
        rel: Arc<str>,
        event: IoEvent,
    },
    /// Cloud sync states of a folder's items (`explorer/cloud.rs`).
    CloudScan {
        dir: PathBuf,
        version: u64,
        rows: cloud::ScannedRows,
        scan: crate::shell::CloudScan,
    },
    /// The shell hints that the items of this folder changed (`explorer/cloud.rs`).
    CloudFolderHint(PathBuf),
    /// A command changed whether these items are kept on the device ("Always keep on this device",
    /// "Free up space"): the ones in the folder shown are read again, as the sync client may change
    /// their attributes without any notice reaching the watcher (`explorer/cloud.rs`).
    CloudPinned(Vec<PathBuf>),
    /// Cloud provider states of the visible items read during this folder visit.
    CloudItems {
        dir: PathBuf,
        visit: u64,
        checked: Vec<crate::shell::CloudItem>,
        states: crate::shell::CloudItems,
    },
    /// Listing the folder shown as `generation` (at `version`) again finished; `changed`: items
    /// came or went.
    CloudRechecked {
        dir: PathBuf,
        generation: Gen,
        version: u64,
        changed: bool,
        /// What the folder holds now, for the log.
        counts: cloud::CloudCounts,
    },
    /// A "Show in folder" caller selected these items of `dir` through the shell's window list
    /// (`platform/src/windows/folder_visit.rs`).
    ShellSelected {
        dir: PathBuf,
        names: Vec<Arc<str>>,
    },
    /// The Windows context menu ("Show more options" and pinned commands).
    ShellMenu(menu::ShellMenuEvent),
}

/// A text box of this pane the keyboard is in (F6, `workspace/sidebar_keys.rs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TypingIn {
    PathBar,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ViewMode {
    /// Details: one row per item.
    #[default]
    Details,
    /// Large icons: grid with thumbnails for images.
    Icons,
    /// Columns: parent | current folder | preview.
    Columns,
}

/// Events handled by the tab strip (`Workspace`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ExplorerEvent {
    OpenInSplit {
        path: PathBuf,
    },
    OpenInNewTab {
        path: PathBuf,
        activate: bool,
    },
    OpenArchive(PathBuf),
    OpenArchiveAt(PathBuf, String),
    ConvertVideos(Vec<PathBuf>),
    OpenRecycledItem(String),
    /// A pinned tab was asked to go to another folder: it stays, and `path` opens in a new tab
    /// with `select` selected there.
    LockedNav {
        path: PathBuf,
        select: Vec<Arc<str>>,
    },
    /// "New folder in…" / "New file in…" on a subfolder of a pinned tab: `dir` opens in a new
    /// tab (or the one already on it), and the item is made there.
    LockedNewItem {
        dir: PathBuf,
        kind: ops::NewItem,
    },
    /// Split or unsplit the current tab.
    ToggleSplit,
    /// This pane was clicked (becomes the active side in dual pane).
    Activated,
    /// Dual pane: switch to the other side.
    FocusOtherPane,
    /// Tab (`true`) or Shift+Tab was pressed where the pane has its own meaning for the key and
    /// has nothing to do with it: the window moves to the next or previous stop.
    StepStop(bool),
    /// A copy or move from this pane finished in `dir`, which this pane isn't showing: the other
    /// side selects `names` if it shows `dir` (Alt+C/Alt+M, drags between the panes).
    Arrived {
        dir: PathBuf,
        names: Vec<Arc<str>>,
    },
    /// A copy or move from this pane asks about the names taken where it goes, or a delete about
    /// items that don't fit the Recycle Bin. The question is drawn over this pane and the job waits
    /// for it, so the workspace brings the pane's tab forward if another one is shown (#642).
    ConflictAsked,
    /// Needs a login for this network location (Workspace opens the dialog).
    NetLogin(PathBuf),
    /// Extracting an archive needs its password (Workspace asks, then calls `extract_archive`).
    ArchivePassword(crate::archive_password::PasswordAsk),
    /// Moved to another folder (recorded in Recent).
    /// Arrived at a folder; `stepped` when the history recorded a step back to where it was.
    /// `kind` is how it got there (a history menu jump moves the timeline only once it lands).
    Navigated {
        path: PathBuf,
        stepped: bool,
        kind: NavKind,
    },
    /// Back, forward or a history jump went to a page: the workspace shows it over the tab.
    /// `kind` is how it got there (a history menu jump moves the timeline only once it lands).
    PageShown {
        page: NavPage,
        kind: NavKind,
    },
    /// Back, forward or a history jump went to the folder the page covers: the workspace closes
    /// the page.
    PageBack(NavPage),
    PageHidden {
        kind: NavKind,
    },
    /// Refresh was asked (the button, F5, the menu) while the pane is on `page`: the workspace
    /// refreshes what the tab shows, the page, as well as the folder under it.
    RefreshPage(NavPage),
    /// Home picked from the path bar's drive menu: the workspace shows the Home page.
    OpenHome,
    /// A folder typed or picked in the path bar on the Home page (#479): the workspace opens it
    /// as a folder picked on Home.
    PathFromHome(PathBuf),
    AddressTabs,
    AddressTab(u64),
    AddressSearchFromPage,
    NavigationHistory(gpui::Point<gpui::Pixels>),
    ToolbarBack,
    ToolbarForward,
    OpenSearchSettings,
    /// An operation changed this remote folder (servers send no change notifications; panes
    /// showing it relist).
    RemoteChanged(PathBuf),
    FolderRescanned(PathBuf),
    /// Right-click on the empty part of the top bar (window drag area): window menu, owned by
    /// Workspace.
    #[cfg(test)]
    WindowMenu(gpui::Point<gpui::Pixels>),
    /// "Import Iris settings" on a `.json` (the settings page is owned by Workspace).
    ImportSettings(PathBuf),
    /// Dual pane: turn synchronized browsing on or off for this tab.
    ToggleSync,
    /// Dual pane: compare the two folders, or stop comparing.
    ToggleCompare,
    /// Dual pane: select what the comparison marked, in both panes.
    /// F2 with nothing to rename in the list while a drive or network place is open: the
    /// workspace renames that place if it can be renamed.
    RenamePlace(PathBuf),
    /// Right-click on a folder of the path bar: the workspace shows the folder's menu, the same
    /// one as in the sidebar (a drive's has its rows and Properties too) (#257).
    FolderMenu {
        path: PathBuf,
        position: gpui::Point<Pixels>,
    },
    /// Mouse right-button gesture or touchpad swipe asking the workspace to run a tab/window action.
    GestureAction(crate::settings::GestureAction),
}

/// Where this `Explorer` sits in its tab. Set by `Workspace` before every render.
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent facts about where the pane sits in its tab"
)]
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PaneInfo {
    pub(crate) layout_edit: Option<crate::workspace::edit_layout::ToolbarEdit>,
    pub(crate) gestures_blocked: bool,
    pub(crate) toolbar_at_top: bool,
    /// The tab is split into two panes.
    pub(crate) split: bool,
    /// This is the active side.
    pub(crate) active: bool,
    /// Current folder of the other pane (copy/move destination).
    pub(crate) peer: Option<PathBuf>,
    /// Share of the list area width.
    pub(crate) share: f32,
    /// Split tab: room at the tab's right end taken by the shared preview (both panes get it).
    pub(crate) reserve: Pixels,
    /// Split tab: this pane's box runs on under the shared preview (the rightmost pane).
    pub(crate) trailing: bool,
    /// Split tab: this is the active side and the tab's shared preview shows its item.
    pub(crate) preview_host: Option<SharedPreview>,
    /// Dual pane: synchronized browsing is on for this tab.
    pub(crate) synced: bool,
    /// Dual pane: the folders are being compared.
    pub(crate) comparing: bool,
    /// Dual pane: the sync and compare toggles go in this pane's context bar. They act on the
    /// pair, so a split tab draws them once (the rightmost pane), not once per side.
    pub(crate) pair_toggles: bool,
    /// Closing split transition: renders visually without restarting background syncs.
    pub(crate) exiting_split: bool,
}

impl Default for PaneInfo {
    fn default() -> Self {
        Self {
            layout_edit: None,
            gestures_blocked: false,
            toolbar_at_top: false,
            split: false,
            active: true,
            peer: None,
            share: 1.,
            reserve: px(0.),
            trailing: false,
            preview_host: None,
            synced: false,
            comparing: false,
            pair_toggles: false,
            exiting_split: false,
        }
    }
}

impl EventEmitter<ExplorerEvent> for Explorer {}

/// A location that failed on first open with nothing to go back to. The list shows an error page
/// and the path bar keeps the path.
pub(crate) struct FailedNav {
    pub(crate) path: PathBuf,
    /// Reason text from the system, e.g. folder not found.
    pub(crate) reason: String,
}

/// What [`Explorer::page_closed`] did to the history.
pub(crate) enum PageClosed {
    /// Nothing: no page, or a folder is opening.
    Nothing,
    /// It stepped back to the folder under the page.
    Undone,
    /// It recorded a step to the folder under the page.
    Stepped,
}

struct PendingNav {
    generation: Gen,
    path: PathBuf,
    kind: NavKind,
    /// Names to select once listed (e.g. "Open file location", or the items another program
    /// asked to show selected).
    select: Vec<Arc<str>>,
    /// Per-folder view state to save or put back when this finishes.
    folder_view: folder_view::PendingView,
    /// Arriving starts the history over (the drive the folder was on is gone).
    fresh: bool,
}

#[derive(Default, Clone, Copy, Debug)]
pub(crate) struct Metrics {
    pub(crate) first_frame: Option<Duration>,
    pub(crate) first_listing: Option<Duration>,
    listing_ready: bool,
    /// What this pane's first frame and listing are logged as, if anything.
    pub(crate) clock: StartClock,
    /// First frame, timed by `clock`.
    pub(crate) clock_first_frame: Option<Duration>,
    /// The listing the first frame waited for. A listing of another one (the window started on
    /// Home, and a folder was opened minutes later) isn't the start's (#343).
    timed_listing: Option<Gen>,
    /// When the pane was made, once its window was there.
    made: Option<Instant>,
    /// When its first full listing was taken in, to be drawn in the next frame.
    listed: Option<Instant>,
    /// Frames drawn so far, up to the one with that listing.
    pub(crate) frames: u32,
}

/// How a pane's first frame and first full listing are logged. A window hands its timing to the
/// pane it shows in its first frame (`Workspace::render`); every other pane is untimed, since it
/// may first be drawn hours later (a restored tab, a folder under Home).
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StartClock {
    #[default]
    Untimed,
    /// The window the process started with: a cold start, from process start.
    Cold(Instant),
    /// A window the resident process opened when asked: from when the request arrived.
    Request(Instant),
}

impl StartClock {
    /// A new window's: a cold start if it is the window the process started with.
    pub(crate) fn for_window(started_at: Instant) -> Self {
        if claim_cold_start(started_at) {
            Self::Cold(started_at)
        } else {
            Self::Untimed
        }
    }
}

/// When the process started (set by `main`, except for a launch in the background, which opens
/// no window). The window created with exactly this time is the first one; any other window (one
/// a resident Iris opens hours later) would log hours as a "cold start".
static PROCESS_START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();

pub(crate) fn mark_process_start(at: Instant) {
    let _ = PROCESS_START.set(at);
}

/// Whether a window created with `started_at` logs the cold-start timings; true at most once.
pub(crate) fn claim_cold_start(started_at: Instant) -> bool {
    static CLAIMED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    PROCESS_START.get() == Some(&started_at)
        && !CLAIMED.swap(true, std::sync::atomic::Ordering::Relaxed)
}

/// A sort running in the background: (folder, content version, sort, folder size version, system
/// type name version) it was started with.
type SortJob = (Gen, u64, SortSpec, Option<u64>, Option<u32>);

/// What the list's current order was made with, and the background sort making the next one
/// ([`Explorer::ensure_sorted`]).
#[derive(Default)]
struct Resort {
    /// The sort running in the background.
    inflight: Option<SortJob>,
    task: Option<Task<()>>,
    /// Version of the system type names the current order was sorted with (`None`: the sort
    /// doesn't use the Type column). Names arrive after the first sort.
    type_names: Option<u32>,
    /// Folder size version the current order was sorted with (dir, content version, size
    /// version). `None` if sizes weren't used.
    sizes: Option<(Gen, u64, u64)>,
}

/// Commands moved from this pane's view controls into the toolbar overflow.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct RowFold {
    pub(crate) sort: bool,
    pub(crate) sync: bool,
}

pub(crate) struct Explorer {
    pub(crate) services: Services,
    events_tx: flume::Sender<AppEvent>,
    dir_service: DirService,
    /// Only a watcher rescan may recover from deletion by going up.
    watcher_rescan: Option<Gen>,
    /// The search below this folder or across the PC (`search.rs` keeps it).
    pub(crate) search: search::Search,
    pub(crate) model: Option<DirModel>,
    pub(crate) archive_location: Option<crate::workspace::archive_page::ArchiveLocation>,
    pending: Option<PendingNav>,
    pub(crate) history: History,
    pub(crate) back_target_name: Option<String>,
    pub(crate) forward_target_name: Option<String>,
    /// The page the workspace shows over this pane (Home, the Recycle Bin), which is where the
    /// pane is as far as the history goes: the folder under it stays loaded. Set when a page
    /// opens or history steps to one, cleared once a folder is opened.
    page: Option<NavPage>,
    /// Back and forward button states set by the workspace when they follow the timeline
    /// across tabs (`workspace/nav.rs`); `None`: this pane's own history.
    pub(crate) global_nav: Option<(bool, bool)>,
    /// The pane is in a pinned tab, which keeps its folder: going anywhere else opens a new tab
    /// instead ([`ExplorerEvent::LockedNav`]), and its own back and forward are off. Set by the
    /// workspace.
    pub(crate) locked: bool,
    pub(crate) sort: SortSpec,
    /// Per-folder view memory as this tab sees it (`explorer/folder_view.rs`).
    folder_view: folder_view::State,
    /// The display settings this pane follows (`on_settings_changed` keeps them).
    pub(crate) display: DisplayPrefs,
    /// Folders' localized names in this listing (#370).
    pub(crate) localized: localized_names::LocalizedNames,
    /// The Details view's divider drag and link targets (`details.rs` keeps them).
    details: details::DetailsView,
    /// The column view's parent column and divider drag (`columns.rs` keeps them).
    column_view: columns::ColumnView,
    /// A drop whose menu is still open (Alt, or a right drag).
    pub(crate) pending_drop: Option<PendingDrop>,
    /// Right button down on an item, not yet a drag (see `explorer/dnd.rs`).
    pub(crate) right_press: Option<dnd::RightPress>,
    /// The list's sections: which are collapsed, and their layouts (`groups.rs` keeps them).
    sections: groups::Sections,
    /// What the list's order was made with and the sort running now (`ensure_sorted`).
    resort: Resort,
    hidden_count: usize,
    pub(crate) selection: Selection,
    /// Cursor index in the displayed list (cache of `selection.cursor()`).
    pub(crate) cursor: Option<usize>,
    /// Scroll to the cursor once it resolves (a folder opened with an item to select, an operation
    /// that names its result), and how.
    scroll_to_cursor: Option<ScrollStrategy>,
    /// The item a navigation selected (the folder we came from) while folder sizes may still
    /// re-sort the list under it: each re-sort scrolls it back into view (#161).
    arrival_focus: Option<Arc<str>>,
    scroll: UniformListScrollHandle,
    list_focus: FocusHandle,
    /// The path bar: its text box, folder menus and autocomplete (`path_bar.rs` keeps it).
    path_bar: path_bar::PathBar,
    /// Marquee selection in progress.
    marquee: Option<marquee::Marquee>,
    list_bounds: marquee::ListBounds,
    /// What the pane row measured of itself on the last frame (`view.rs` keeps it).
    row_slots: view::RowSlots,
    /// Where the pane row's folded Sort went (#474).
    pub(crate) row_fold: RowFold,
    /// Address suggestions and backward navigation controls.
    top_row: top_bar::TopRow,
    spelling: iris_core::Transliteration,
    /// The pane row's buttons from the keyboard (F6).
    toolbar: toolbar::ToolbarKeys,
    /// The keyboard in the row's flyouts, Sort and View options.
    flyout: toolbar::FlyoutKeys,
    /// What the search box holds: its tokens, then its text (without an uncommitted IME
    /// composition).
    pub(crate) query: String,
    pub(crate) restored_search: Option<(PathBuf, crate::settings::SessionSearch)>,
    /// The query's result over this folder and the filter computing it (`filters.rs` keeps
    /// it).
    filter: filters::ListFilter,
    /// The search panel under the box: its filter menu, keyboard position and whether it is
    /// open (`scope.rs` keeps it).
    panel: scope::SearchPanel,
    /// What is selected in the search results (#413), with the list's own [`Selection`].
    pub(crate) search_pick: search_select::SearchPick,
    /// "Similar results" in the search results (`similar.rs` keeps it).
    similar: similar::Similar,
    /// The "this PC" query against the index (`scope.rs` keeps it).
    pc_query: scope::PcQuery,
    typeahead: TypeAhead,
    list_ime: list_ime::ListIme,
    pub(crate) view_mode: ViewMode,
    /// The Icons view's icon size and its zoom (`icons.rs` keeps them).
    pub(crate) icons: icons::IconZoom,
    gestures: gestures::Gestures,
    /// The view options flyout (`viewopts.rs` keeps it).
    pub(crate) view_options: viewopts::ViewOptions,
    /// The sort flyout (`sortopts.rs` keeps it).
    pub(crate) sort_options: sortopts::SortOptions,
    /// Details view tree: expanded folders and their listings (`explorer/tree.rs`).
    tree: tree::Tree,
    pub(crate) media: Entity<MediaStore>,
    version_marks: version_marks::VersionMarks,
    pub(crate) tag_checks: crate::tags::VisibleChecks,
    /// Parent window (HWND) for file operation dialogs.
    owner: Option<WindowRef>,
    pub(crate) renaming: Option<ops::Renaming>,
    /// PowerRename-style batch rename modal dialog when renaming multiple files.
    pub(crate) batch_rename: Option<batch_rename::BatchRenameDialog>,
    pub(crate) batch_rename_closing:
        Option<crate::motion::Leaving<batch_rename::BatchRenameDialog>>,
    /// A rename sent and not finished yet, and whether the item was opened meanwhile
    /// (`ops.rs`).
    rename_in_flight: Option<ops::RenameInFlight>,
    /// The context menu: open, made on a right press and waiting for the release, or fading
    /// out (`menu.rs` keeps it).
    pub(crate) context_menu: menu::Menus,
    /// This tab's archive jobs and its place in the archive queue (`menu/archive.rs` keeps them).
    pub(crate) archives: menu::Archives,
    /// What file operations wait to see in the listing (`ops.rs` keeps it).
    awaited: ops::Awaited,
    /// The only selected item, taken out of the list by a change (an editor's save that deletes the
    /// file first) and when: if it comes back under the name soon, it is selected again (#434).
    vanished_selection: Option<(Arc<str>, Instant)>,
    /// File operations running in this tab and their progress (`ops.rs` keeps them).
    pub(crate) running: ops::Running,
    /// The progress center's dropdown in the top bar (`op_view.rs` keeps it).
    pub(crate) ops_list: op_view::OpsList,
    /// The notice toast ("Copied 3 items"), what it offers and its timer (`view/toasts.rs`
    /// draws it).
    pub(crate) notice: view::toasts::Notice,
    /// The sidebar's places, shared: the sidebar, the rail and Home take them on every frame,
    /// before drawing needs `cx` to itself, and a copy of the list would be made each time.
    pub(crate) places: Arc<[Place]>,
    /// Startup uses generation zero. Slow optical queries must not undo a newer reload.
    places_generation: std::cell::Cell<u64>,
    disk_space_request: std::cell::RefCell<Option<Arc<crate::platform::path_request::PathRequest>>>,
    pub(crate) pane: PaneInfo,
    /// Dual pane folder compare: how this pane's items differ from the other side's, by name.
    /// Dropped on navigation.
    pub(crate) compare: Option<Arc<std::collections::HashMap<Arc<str>, iris_core::compare::Mark>>>,
    /// What the last presses and clicks on items left for the next one: a selection to narrow
    /// on release, a slow second click's rename, point to select's timer.
    press: Press,
    /// Open/close width & opacity transition for the side preview pane.
    pub(crate) preview_motion: preview::PreviewPaneMotion,
    /// The user just picked another layout: the list brightens in.
    pub(crate) view_cue: crate::motion::Cue,
    /// Space-bar Quick Look, open or fading out (`preview.rs` keeps it).
    pub(crate) quick_look: preview::QuickLook,
    external_look: preview::ExternalLook,
    /// Tests: how many times the pane rendered (a playing video's frames must not add to it).
    #[cfg(test)]
    pub(crate) renders: u64,
    /// The confirmation dialog, open or fading out (`confirm.rs` keeps it).
    pub(crate) confirm_dialog: confirm::ConfirmDialog,
    /// Items a recycle left because they are too big for the Recycle Bin, waiting to be asked
    /// about (the dialog needs a Window; asked during render, once no other dialog is open).
    pub(crate) too_big_ask: Option<(Vec<PathBuf>, ops::OpFollowUp)>,
    no_bin_asks: std::collections::VecDeque<(Vec<PathBuf>, ops::OpFollowUp)>,
    /// A rename or new item refused for lack of permission, waiting to ask in its dialog whether
    /// to run it as administrator (#586).
    pub(crate) admin_ask: Option<crate::shell::FileOp>,
    /// Items copies and moves kept back because the destination can't keep some of their
    /// properties, waiting to be asked about, one operation at a time (asked like `too_big_ask`).
    pub(crate) properties_ask: Vec<ops::PropertiesAsk>,
    /// Subfolder sizes, computed in the background.
    folder_sizes: sizes::FolderSizes,
    /// The selection's totals, kept until the list or the selection changes
    /// (`selection_totals.rs`).
    sel_totals: selection_totals::TotalsCache,
    /// The preview pane and Quick Look: the item they show, its reads, scrolling, zoom and video
    /// (an entity of its own, `preview/pane.rs`, which redraws on its own when a read lands).
    pub(crate) preview: Entity<preview::PreviewPane>,
    /// The preview pane's edge, which this pane drags (`preview.rs` keeps it).
    preview_edge: preview::PaneEdge,
    /// Cloud sync states of the current folder (`explorer/cloud.rs`).
    pub(crate) cloud: cloud::CloudStates,
    /// The window, pane, preview and column sizes the last render worked out (`view.rs` keeps
    /// them).
    pub(crate) measured: view::Measured,
    /// A refresh the user asked for, and the list's fade (or the button's tint) once it lands
    /// (#612).
    refresh_flash: refresh_flash::RefreshFlash,
    pub(crate) show_loading: bool,
    pub(crate) error: Option<String>,
    /// Failed on first open: the list shows an error page instead of a toast.
    pub(crate) failed: Option<FailedNav>,
    /// The optical drive being opened (or open) holds a blank disc: the list shows a note instead
    /// of waiting to list nothing (#470).
    pub(crate) blank_disc: Option<PathBuf>,
    pub(crate) optical_root: Option<PathBuf>,
    /// Scrollbar drag state.
    pub(crate) scrollbar_drag: crate::scrollbar::ScrollbarDrag,
    /// The same for the sideways scrollbar under Details columns wider than the pane.
    pub(crate) hscrollbar_drag: crate::scrollbar::ScrollbarDrag,
    /// Where the progress ring is drawn now (eases toward the real progress), and its next frame.
    pub(crate) ring: std::rc::Rc<op_view::RingState>,
    /// Error banner button (server unreachable: retry; login needed: log in).
    pub(crate) error_action: Option<ErrorAction>,
    /// The full list of failed items behind an operation's error toast, with the toast's text it
    /// belongs to (it only shows while that text does, #575).
    pub(crate) error_failures: Option<(String, crate::shell::FailureList)>,
    /// The error toast's buttons for the keyboard (`view/toasts.rs`, #795).
    error_keys: view::toasts::ErrorKeys,
    /// The buttons of the page shown when a folder can't be opened, for the keyboard
    /// (`view/list.rs`, #795): Retry or Sign in, Up, Edit path.
    failed_keys: [FocusHandle; 3],
    /// Showing the last cached contents of a network folder (fresh listing pending, or the server
    /// is unreachable).
    pub(crate) showing_cached: bool,
    /// Changes on every navigation; auto-retry only reopens if the user hasn't gone elsewhere.
    retry_token: u64,
    bitlocker: bitlocker::BitLockerPrompt,
    last_timing: Option<ListTiming>,
    started_at: Instant,
    pub(crate) metrics: Metrics,
    first_visible_preview: std::cell::Cell<Option<Duration>>,
    bench: Option<Bench>,
    loading_task: Option<Task<()>>,
    /// Watcher changes too many for the UI thread in a large folder, merged in the background
    delta_merge: Option<DeltaMerge>,
    _event_loop: Task<()>,
    _subscriptions: Vec<Subscription>,
}

/// The display settings a pane follows, as of the last settings change: what the list shows
/// and how ([`Explorer::on_settings_changed`] copies them and acts on the ones that change).
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent settings (extensions, checkboxes, groups, thumbnails, ...), not a state machine"
)]
pub(crate) struct DisplayPrefs {
    /// Show extensions (settings).
    pub(crate) show_extensions: bool,
    /// Checkboxes next to items (settings).
    pub(crate) show_checkboxes: bool,
    /// The status row at the paper's bottom, with the item count (settings, #528).
    pub(crate) status_chip: bool,
    /// Group details view by sort column (settings).
    pub(crate) group_rows: bool,
    /// Show thumbnails in the grid (settings).
    pub(crate) show_thumbnails: bool,
    /// Read images and exe icons on network locations too (settings, off by default).
    pub(crate) network_thumbnails: bool,
    /// Names given to mapped drives and network places (settings), shown for their roots.
    pub(crate) place_names: crate::place_names::Names,
    /// Language currently used for input placeholders.
    language: crate::settings::Language,
    status_marks: bool,
    show_hidden: bool,
    /// Hidden-rules version the list was built with.
    hidden_rules: u32,
    /// List density (settings, shared by all tabs).
    pub(crate) density: Density,
    /// Preview pane on the right is open (settings).
    pub(crate) preview_pane: bool,
}

impl DisplayPrefs {
    fn new(settings: &crate::settings::Settings) -> Self {
        Self {
            show_extensions: settings.show_extensions,
            show_checkboxes: settings.item_checkboxes(),
            status_chip: settings.status_chip,
            group_rows: settings.group_rows,
            show_thumbnails: settings.show_thumbnails,
            network_thumbnails: settings.network_thumbnails,
            place_names: settings.place_names.clone(),
            language: settings.language,
            show_hidden: settings.show_hidden,
            status_marks: settings.status_marks,
            hidden_rules: iris_core::entry::hidden_rules_version(),
            density: settings.density,
            preview_pane: settings.preview_pane,
        }
    }
}

/// What presses and clicks on items leave for the handlers that run after them, and for the
/// next press or click of a quick run (`on_row_mouse_down`, `on_row_click`).
#[derive(Default)]
struct Press {
    /// The left press landed on an item, so the list's own handler doesn't start a marquee.
    row: bool,
    /// The last press landed on this item's name (set by the name, read by the item's handler,
    /// which runs after it).
    name: Option<usize>,
    /// Press inside a multi-selection: keep the selection (it may be dragged) and narrow to this
    /// item on release if no drag happened.
    narrow_to: Option<usize>,
    /// What the last single-click-mode click opened: the item and the folder it was in. A later
    /// click of the same quick run that lands on the same item in the same folder must not open
    /// it again (a file would launch twice; a folder that did not navigate is not worth a retry).
    /// A folder that did navigate never matches: the folder differs.
    last_open: Option<(PathBuf, Option<PathBuf>)>,
    /// An Alt+click just opened Properties (single-click mode); its double-click must not open a
    /// second window (#493).
    alt_props_opened: bool,
    /// A press on the name of the only selected item (#89): released without a second click, it
    /// renames once the double-click time has passed, like Explorer.
    rename: Option<(Arc<str>, bool)>,
    rename_wait: Option<Task<()>>,
    /// Single-click mode, point to select: the item the pointer rests on (row, name) and the
    /// timer that selects it when the system hover time has passed (#46).
    hover_pick: Option<(usize, Arc<str>, Task<()>)>,
}

/// Path for messages: only the last two components (`…\Projects\Reports`), since a full path crowds
/// out the reason.
pub(crate) fn short_path(path: &Path) -> String {
    let parts: Vec<_> = path.components().collect();
    if parts.len() <= 3 {
        return path.display().to_string();
    }
    let tail: PathBuf = parts[parts.len() - 2..].iter().collect();
    format!("…{}{}", std::path::MAIN_SEPARATOR, tail.display())
}

/// Watcher changes being merged in the background ([`Explorer::merge_in_background`]).
struct DeltaMerge {
    generation: Gen,
    /// Changes that arrived since, applied after the merge.
    backlog: Vec<iris_core::Delta>,
    _task: Task<()>,
}

/// A button on the notice toast that isn't a file operation's Undo: the notice text it belongs
/// to, its label and what it does.
pub(crate) struct NoticeAction {
    pub(crate) text: String,
    pub(crate) label: SharedString,
    pub(crate) run: std::rc::Rc<dyn Fn(&mut App)>,
}

pub(crate) use crate::platform::spawn_thread;

/// Most folders the back and forward buttons' menu lists.
pub(crate) const HISTORY_MENU_MAX: usize = 15;

impl Explorer {
    #[cfg(test)]
    pub(crate) fn filter_list_for_test(&mut self, query: &str, cx: &mut Context<Self>) {
        self.query = query.to_owned();
        self.on_query_changed(cx);
    }

    pub(crate) fn new(
        services: Services,
        start_path: PathBuf,
        bench: Option<Bench>,
        started_at: Instant,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_listing(services, Some(start_path), bench, started_at, window, cx)
    }

    #[expect(
        clippy::too_many_lines,
        reason = "keeps initialization and its callbacks together"
    )]
    pub(crate) fn new_listing(
        services: Services,
        start_path: Option<PathBuf>,
        bench: Option<Bench>,
        started_at: Instant,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (events_tx, dir_service, search, event_loop) =
            Self::start_services(&services, start_path.as_deref(), cx);

        let path_input = cx.new(|cx| TextInput::new(t!("address.placeholder").to_string(), cx));
        let input_focus = path_input.read(cx).focus_handle(cx);
        // Thumbnail and system icon cache is shared app-wide; repaint when new images load.
        let media = MediaStore::global(&services, cx);
        let settings = SettingsStore::global(cx);
        let folder_views = crate::folder_views::FolderViewStore::global(cx);
        let preview_owner = cx.entity().downgrade();
        let preview = cx.new(|cx| {
            preview::PreviewPane::new(preview_owner, services.clone(), events_tx.clone(), cx)
        });
        let mut subscriptions = vec![
            cx.subscribe_in(&preview, window, Self::on_preview_event),
            cx.observe(&media, |_, _, cx| cx.notify()),
            window.observe_window_visibility({
                let media = media.downgrade();
                move |visibility, window, cx| {
                    if !visibility.is_visible() {
                        let id = window.window_handle().window_id();
                        let _ = media.update(cx, |media, cx| media.hide_window(id, cx));
                    }
                }
            }),
            cx.observe(&settings, Self::on_settings_changed),
            cx.observe(&folder_views, Self::on_folder_views_changed),
            cx.subscribe_in(&path_input, window, Self::on_path_event),
            cx.on_blur(&input_focus, window, |this, window, cx| {
                if this.path_bar.editing && !(this.panel_held(window)) {
                    this.path_bar.editing = false;
                    this.cancel_search_draft(cx);
                    this.clear_suggestions();
                    cx.notify();
                }
            }),
            cx.observe_window_activation(window, Self::quick_look_activation_changed),
        ];
        // The rest of the shared state the list draws from: the progress center (start, finish,
        // the periodic poll: the top bar's ring and overlay), Undo and Redo, the items cut to the
        // clipboard (drawn faded), the column widths, which a drag in any window changes, and
        // folder sizes another tab found out of date.
        subscriptions.push(cx.observe_global::<crate::tags::Tags>(|this, cx| {
            if this.search.mode && this.query.trim().starts_with("tag:") {
                this.update_search(cx);
            }
            cx.notify();
        }));
        subscriptions.extend(crate::redraw::follow(
            Stores::OPS | Stores::UNDO | Stores::CUT | Stores::PREFS | Stores::SIZES,
            cx,
        ));

        let list_focus = cx.focus_handle();
        window.focus(&list_focus, cx);
        let grid_bench = bench
            .as_ref()
            .is_some_and(|b| b.mode() == crate::bench::BenchMode::ScrollGrid);
        let defaults = {
            let s = &settings.read(cx).settings;
            (s.default_sort(), s.default_view, s.default_icon_size)
        };

        let parts = search_parts::SearchParts::new(&services, &events_tx);
        let mut this = Self {
            services,
            events_tx,
            dir_service,
            watcher_rescan: None,
            search: search::Search::new(search, parts),
            model: None,
            archive_location: None,
            pending: None,
            history: History::default(),
            back_target_name: None,
            forward_target_name: None,
            page: None,
            global_nav: None,
            locked: false,
            sort: defaults.0,
            // A benchmark measures a fixed view, never one saved by the user
            folder_view: folder_view::State::new(
                settings.read(cx).settings.remember_folder_views && bench.is_none(),
                folder_views.read(cx),
                defaults,
                settings.read(cx).settings.group_rows,
            ),
            display: DisplayPrefs::new(&settings.read(cx).settings),
            localized: localized_names::LocalizedNames::default(),
            details: details::DetailsView::new(),
            column_view: columns::ColumnView::new(),
            pending_drop: None,
            right_press: None,
            sections: groups::Sections::new(),
            resort: Resort::default(),
            hidden_count: 0,
            selection: Selection::default(),
            cursor: None,
            scroll_to_cursor: None,
            arrival_focus: None,
            scroll: UniformListScrollHandle::new(),
            list_focus,
            path_bar: path_bar::PathBar::new(path_input),
            marquee: None,
            list_bounds: marquee::ListBounds::default(),
            row_slots: view::RowSlots::new(),
            row_fold: RowFold::default(),
            top_row: top_bar::TopRow::default(),
            spelling: settings.read(cx).settings.transliteration(),
            toolbar: toolbar::ToolbarKeys::new(cx.focus_handle()),
            flyout: toolbar::FlyoutKeys::new(cx.focus_handle()),
            query: String::new(),
            restored_search: None,
            filter: filters::ListFilter::default(),
            panel: scope::SearchPanel::new(cx.focus_handle()),
            search_pick: search_select::SearchPick::default(),
            similar: similar::Similar::new(),
            pc_query: scope::PcQuery::new(),
            typeahead: TypeAhead::default(),
            list_ime: list_ime::ListIme::default(),
            // The grid scroll benchmark starts in large icons.
            view_mode: if grid_bench {
                ViewMode::Icons
            } else {
                defaults.1
            },
            icons: {
                let mut icons = icons::IconZoom::default();
                icons.size = defaults.2;
                icons
            },
            gestures: gestures::Gestures::new(cx),
            view_options: viewopts::ViewOptions::new(),
            sort_options: sortopts::SortOptions::new(),
            tree: tree::Tree::new(settings.read(cx).settings.details_tree),
            media,
            version_marks: version_marks::VersionMarks::default(),
            tag_checks: crate::tags::VisibleChecks::default(),
            owner: Self::owner_from(window),
            renaming: None,
            batch_rename: None,
            batch_rename_closing: None,
            rename_in_flight: None,
            context_menu: menu::Menus::default(),
            archives: menu::Archives::new(),
            awaited: ops::Awaited::new(),
            vanished_selection: None,
            running: ops::Running::default(),
            ops_list: op_view::OpsList::default(),
            notice: view::toasts::Notice::new(),
            places: Arc::default(),
            places_generation: std::cell::Cell::new(0),
            disk_space_request: std::cell::RefCell::default(),
            pane: PaneInfo::default(),
            compare: None,
            press: Press::default(),
            preview_motion: preview::PreviewPaneMotion::default(),
            view_cue: crate::motion::Cue::default(),
            quick_look: preview::QuickLook::default(),
            external_look: preview::ExternalLook::default(),
            #[cfg(test)]
            renders: 0,
            confirm_dialog: confirm::ConfirmDialog::new(),
            too_big_ask: None,
            no_bin_asks: std::collections::VecDeque::default(),
            admin_ask: None,
            properties_ask: Vec::new(),
            folder_sizes: sizes::FolderSizes::default(),
            sel_totals: selection_totals::TotalsCache::default(),
            preview,
            preview_edge: preview::PaneEdge::default(),
            cloud: cloud::CloudStates::default(),
            measured: view::Measured::new(),
            refresh_flash: refresh_flash::RefreshFlash::default(),
            show_loading: false,
            error: None,
            failed: None,
            blank_disc: None,
            optical_root: None,
            scrollbar_drag: crate::scrollbar::ScrollbarDrag::default(),
            hscrollbar_drag: crate::scrollbar::ScrollbarDrag::default(),
            ring: std::rc::Rc::default(),
            error_action: None,
            error_failures: None,
            error_keys: view::toasts::ErrorKeys::new(cx),
            failed_keys: [cx.focus_handle(), cx.focus_handle(), cx.focus_handle()],
            showing_cached: false,
            retry_token: 0,
            bitlocker: bitlocker::BitLockerPrompt::default(),
            last_timing: None,
            started_at,
            first_visible_preview: std::cell::Cell::default(),
            metrics: Metrics {
                made: Some(Instant::now()),
                ..Metrics::default()
            },
            bench,
            loading_task: None,
            delta_merge: None,
            _event_loop: event_loop,
            _subscriptions: subscriptions,
        };
        if let Some(path) = start_path {
            this.navigate(path, NavKind::New, cx);
        }
        this
    }

    /// Starts background services and the foreground task that receives their results.
    fn start_services(
        services: &Services,
        start_path: Option<&std::path::Path>,
        cx: &mut Context<Self>,
    ) -> (flume::Sender<AppEvent>, DirService, SearchService, Task<()>) {
        let (events_tx, events_rx) = flume::unbounded::<AppEvent>();
        let io_tx = events_tx.clone();
        let fs = Arc::clone(&services.fs);
        let sink: iris_core::service::Sink = Arc::new(move |event| {
            let _ = io_tx.send(AppEvent::Io(event));
        });
        let mut dir_service = match start_path.and_then(|path| ahead::take(path, cx)) {
            Some(ahead) => ahead.hand_over(fs, sink),
            None => DirService::new(fs, sink),
        };
        if let Some(probe) = services.shell.net_probe() {
            dir_service = dir_service.with_probe(probe);
        }
        let search_tx = events_tx.clone();
        // Below a drive or network location in "this PC" search, its index stands in for walking
        // all of it (#563).
        let search = SearchService::with_filename_index(
            Arc::clone(&services.fs),
            Arc::new(move |results| {
                let _ = search_tx.send(AppEvent::Search(results));
            }),
            Arc::new(crate::global_search::indexed_tree),
            Arc::new(crate::global_search::indexed_filenames),
            iris_core::search::SearchDepth::Indexed,
        );
        // Background results are handled in order on this foreground task; awaiting doesn't block
        // the UI thread.
        let event_loop = cx.spawn(async move |this, cx| {
            // First what came before there was a pane, unless its first frame has it already.
            let _ = this.update(cx, Self::take_ahead);
            while let Ok(event) = events_rx.recv_async().await {
                if this
                    .update(cx, |this, cx| this.handle_event(event, cx))
                    .is_err()
                {
                    break;
                }
            }
        });

        if start_path.is_some() {
            let shell = Arc::clone(&services.shell);
            let tx = events_tx.clone();
            spawn_thread("places", move || {
                let _ = tx.send(AppEvent::Places(0, shell.load_places()));
            });
        }

        (events_tx, dir_service, search, event_loop)
    }

    fn on_settings_changed(&mut self, settings: Entity<SettingsStore>, cx: &mut Context<Self>) {
        let settings = settings.read(cx).settings.clone();
        let spelling = settings.transliteration();
        if self.spelling != spelling {
            self.spelling = spelling;
            spelling.set_active();
            self.typeahead.reset();
            if self.search.mode {
                self.update_search(cx);
            }
            if let Some(draft) = self.top_row.draft.as_ref() {
                let (query, virtual_page) = (draft.query.clone(), draft.virtual_page);
                self.close_quick_look(cx);
                self.stage_search(query, virtual_page, cx);
            }
        }
        // Saved SFTP locations may sign in with a key file (settings load after startup).
        for place in &settings.remote_places {
            if let Some(url) = iris_core::remote::RemoteUrl::from_path(&place.url) {
                self.services
                    .remotes
                    .set_key_file(&url, place.key_file.clone());
            }
        }
        self.display.density = settings.density;
        if settings.preview_pane != self.display.preview_pane {
            self.preview_motion
                .set_open(settings.preview_pane, cx.background_executor().now());
        }
        self.display.preview_pane = settings.preview_pane;
        self.display.show_extensions = settings.show_extensions;
        self.display.show_checkboxes = settings.item_checkboxes();
        self.display.status_chip = settings.status_chip;
        // New default sort/view/grouping: with per-folder memory on, folders without a remembered
        // view show the defaults and remembered ones keep theirs. With it off, tabs still on the
        // old defaults follow and tabs changed by hand keep theirs.
        let policy = self.folder_view_settings(settings.remember_folder_views);
        if self
            .folder_view
            .new_group_rows(settings.group_rows)
            .is_some()
            && self.display.group_rows != settings.group_rows
        {
            self.display.group_rows = settings.group_rows;
            self.ensure_sorted(cx);
        }
        self.display.show_thumbnails = settings.show_thumbnails;
        self.display.network_thumbnails = settings.network_thumbnails;
        self.display.place_names = settings.place_names.clone();
        self.tree_setting(settings.details_tree);
        if settings.language != self.display.language {
            self.display.language = settings.language;
            // Use the language from settings rather than the global locale; main's observer may not
            // have run yet.
            self.refresh_placeholders(&settings.language.locale(), cx);
            // Rebuild cached group headings and localized type sorting in the new language.
            let entity = cx.entity();
            cx.defer(move |cx| entity.update(cx, Self::ensure_sorted));
        }
        let defaults = (
            settings.default_sort(),
            settings.default_view,
            settings.default_icon_size,
        );
        if let Some((old_sort, old_view, old_icons)) = self.folder_view.new_defaults(defaults) {
            use folder_view::DefaultsPolicy;
            let follow_sort = match policy {
                DefaultsPolicy::Follow => true,
                DefaultsPolicy::FollowUnchanged => self.sort.same_order(&old_sort),
                DefaultsPolicy::Keep | DefaultsPolicy::KeepSort => false,
            };
            let follow_view = match policy {
                DefaultsPolicy::Follow | DefaultsPolicy::KeepSort => true,
                DefaultsPolicy::FollowUnchanged => self.view_mode == old_view,
                DefaultsPolicy::Keep => false,
            };
            let mut sort = if follow_sort { defaults.0 } else { self.sort };
            if policy != DefaultsPolicy::Keep {
                sort.mixed = defaults.0.mixed;
                sort.always_first = defaults.0.always_first;
            }
            if sort != self.sort {
                self.apply_sort(sort, cx);
            }
            if follow_view && defaults.1 != self.view_mode {
                self.set_view_mode(defaults.1, cx);
            }
            if follow_view
                && (policy != DefaultsPolicy::FollowUnchanged || self.icons.size == old_icons)
            {
                self.set_icon_size(defaults.2);
            }
        }
        let show_hidden = settings.show_hidden;
        // Hidden rules (dotfiles, protected system files) live in core; set them and check whether
        // they changed.
        iris_core::entry::set_hidden_rules(settings.hide_dotfiles, settings.show_protected);
        let rules = iris_core::entry::hidden_rules_version();
        // Showing hidden items applies to all tabs (global, like Explorer).
        if show_hidden != self.display.show_hidden || rules != self.display.hidden_rules {
            self.display.hidden_rules = rules;
            self.display.show_hidden = show_hidden;
            self.reload(cx);
            self.parent_relist();
            if self.search.mode {
                self.update_search(cx);
            }
        }
        cx.notify();
    }

    /// Whether items in `dir` may be read for thumbnails and exe icons: yes on local disks, on
    /// network
    /// locations only if the setting is on. Folder sizes ignore this and are never computed on
    /// network locations.
    pub(super) fn media_ok(&self, dir: &Path, cx: &mut Context<Self>) -> bool {
        // Thumbnails and file icons would download every file from the server.
        if iris_core::remote::is_remote(dir) {
            return false;
        }
        let network = self.display.network_thumbnails;
        self.media.update(cx, |m, _| {
            m.media_allowed(dir) || (network && m.known_remote(dir))
        })
    }
}

#[derive(Clone, Copy)]
enum Step {
    Prev,
    Next,
    Left,
    Right,
    PageUp,
    PageDown,
    First,
    Last,
}

impl Focusable for Explorer {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.list_focus.clone()
    }
}

impl Drop for Explorer {
    fn drop(&mut self) {
        self.cancel_disk_space();
        self.dir_service.cancel();
        self.search.service.stop();
    }
}

/// Whether two paths are the same folder ([`iris_core::path::same`]): local ones ignoring case
/// and separators, remote URLs exactly (a server may tell `Docs` from `docs`).
pub(crate) fn same_folder(a: &Path, b: &Path) -> bool {
    iris_core::path::same(a, b)
}
