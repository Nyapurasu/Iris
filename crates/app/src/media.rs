//! Thumbnail and system icon cache, one per app, shared by all tabs and windows.
//!
//! - Thumbnails: up to 3 background threads read via `Fs::read` and decode with
//!   `iris_core::thumbs` (a loader's threads start with work and end after a while without any,
//!   `iris_core::loader`).
//!   File results are also kept compressed ([`iris_core::thumb_cache`]) in memory and on disk, so
//!   seeing it again costs a 0.1–0.2 ms decode instead of reading the original.
//! - Design files get their embedded preview when available. Windows can supply thumbnails for
//!   media, documents, selected project formats and folders through the thumbnail host.
//!   Folder previews use the shared Windows cache and a bounded decoded working set only.
//! - System icons: 1 background thread (COM STA), only for `.exe`, `.lnk`, `.ico`, and folders'
//!   custom icons from their `desktop.ini` (#274).
//! - Both only on local fixed drives (cached per drive letter; the check itself runs in the
//!   background).
//! - The visible tab calls [`MediaStore::want`] every frame with visible items first; requests
//!   scrolled away are dropped before work starts (`iris_core::loader`).
//! - Decoded images have a small budget: least recently used ones are freed and removed from the GPU
//!   atlas, but never the ones on screen or one page around it, in any window or pane, nor a
//!   picture of another size standing in for one (`media_budget.rs` has the rules). Scrolling back
//!   decodes them again from the compressed copy, on the UI thread while it fits in a few
//!   milliseconds.
//! - Each view says per frame what it wants: [`MediaStore::drawing`] when it renders, then
//!   [`MediaStore::want`] per list. The loaders are told when the frame ends, if that changed.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use gpui::{
    App, AppContext, Context, Entity, EntityId, Global, RenderImage, Subscription, Task, WindowId,
};
use iris_core::Entry;
use iris_core::filetype::{
    FileKind, MAX_THUMBNAIL_SOURCE, can_audio_thumbnail, can_design_thumbnail,
    can_office_thumbnail, can_pdf_thumbnail, can_system_image_thumbnail, can_thumbnail,
    can_video_thumbnail, design_file, file_kind, maybe_transport_stream, sniffed_kind,
    wants_system_icon, wants_type_icon, wants_url_icon,
};
use iris_core::loader::Loader;
use iris_core::thumb_cache::{ThumbCache, ThumbKey};
use iris_core::thumbs::{SOURCE_SIZES, Thumbnail, decode_thumbnail};
use parking_lot::Mutex;

use crate::explorer::Services;
use crate::media_budget::{Decoded, Pins};

/// System icon pixel size (the grid shows them at 64 px, the list at 16).
pub(crate) const SYSTEM_ICON_SIZE: u32 = 64;
/// The most a system icon is asked for: the largest frame an icon holds, which Windows keeps
/// sharp (bigger tiles stretch it).
const MAX_ICON_PX: u32 = 256;
/// Path of a type icon's key: `*` can't be in a file name, so it never names a file.
const TYPE_ICON_PREFIX: &str = "*.";
/// Path of a DLL/EXE resource icon key: `*` can't be in a file name.
const RESOURCE_ICON_PREFIX: &str = "*resource.";
/// Decoded pixel bytes kept, counting what is on screen and a page around it (which stay even past
/// it). A 192px thumbnail is about 150 KB, so roughly 100 fit; the compressed copies cover the rest.
const CACHE_BUDGET: usize = 16 * 1024 * 1024;
const WINDOWS_TYPE_ICON_BUDGET: usize = 2 * 1024 * 1024;
const WINDOWS_PATH_ICON_BUDGET: usize = 6 * 1024 * 1024;
// Split the existing 48 MiB allowance. Windows owns the compressed folder
// copies, so only files need room in the in-process compressed cache.
const FOLDER_BUDGET: usize = 32 * 1024 * 1024;
const COMPRESSED_BUDGET: usize = 48 * 1024 * 1024 - FOLDER_BUDGET;
/// The disk cache folder's cap (`%LOCALAPPDATA%\Iris\thumbs`): tens of thousands of thumbnails.
const DISK_CAP: u64 = 256 * 1024 * 1024;
/// Time per frame for decoding compressed thumbnails on the UI thread (the rest go to the loader).
const SYNC_DECODE: Duration = Duration::from_millis(3);

/// Thumbnails the background loader was asked for (tests).
#[cfg(test)]
pub(crate) static THUMBNAIL_LOADS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// Compressed thumbnails in memory and on disk, for every window. Tests keep them in memory only.
pub(crate) fn thumb_cache() -> &'static ThumbCache {
    static CACHE: OnceLock<ThumbCache> = OnceLock::new();
    CACHE.get_or_init(|| {
        let dir = crate::paths::thumbs_dir().filter(|_| !cfg!(test));
        ThumbCache::new(COMPRESSED_BUDGET, dir.map(|d| (d, DISK_CAP)))
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum MediaKind {
    Thumbnail,
    SystemIcon,
    /// Windows thumbnail of a file, made in the thumbnail host.
    ShellThumbnail,
    /// OneDrive provider thumbnails or the local Windows cache for other cloud placeholders.
    CloudThumbnail,
    /// A grid file whose format may have a Windows thumbnail handler.
    RegisteredThumbnail,
    /// Windows folder icon with its contents, made in the thumbnail host.
    FolderPreview,
    /// A PDF's first page, rendered by Windows in process (the same renderer as the preview).
    Pdf,
    /// A folder's custom icon, named by its `desktop.ini` (#274), at `px` (up to the 256 px of
    /// an `.ico`'s largest frame, which then fills a large tile like a thumbnail).
    FolderIcon,
    WindowsIcon {
        source: WindowsIconSource,
        dpi: u16,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum WindowsIconSource {
    Type,
    Folder,
    Drive,
    NetworkDrive,
    Home,
    ThisPc,
    RecycleBin,
    DrivePath,
    PlacePath,
    FilePath,
    FolderPath,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum StockIcon {
    Folder,
    File(FileKind),
    Drive,
    NetworkDrive,
    Home,
    ThisPc,
    RecycleBin,
    Known(crate::assets::Icon),
}

type StockIconCache = Mutex<HashMap<(StockIcon, u32), Arc<RenderImage>>>;

static STOCK_ICONS: LazyLock<StockIconCache> = LazyLock::new(Mutex::default);

fn lookup_stock(kind: StockIcon, size: gpui::Pixels) -> Option<Arc<RenderImage>> {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped positive pixel edge"
    )]
    let target = f32::from(size).round().clamp(16., f32::from(u16::MAX)) as u32;
    let map = STOCK_ICONS.lock();
    if let Some(exact) = map.get(&(kind, target)) {
        return Some(Arc::clone(exact));
    }
    map.iter()
        .filter(|((k, _), _)| *k == kind)
        .min_by_key(|((_, px), _)| {
            if *px >= target {
                (0u8, px - target)
            } else {
                (1u8, target - px)
            }
        })
        .map(|(_, img)| Arc::clone(img))
}

/// Cached Windows system icon for a generic file or folder kind (from background warmup or prior loads).
pub(crate) fn stock_file_icon(kind: FileKind, size: gpui::Pixels) -> Option<Arc<RenderImage>> {
    if kind == FileKind::Folder {
        return lookup_stock(StockIcon::Folder, size);
    }
    lookup_stock(StockIcon::File(kind), size)
        .or_else(|| lookup_stock(StockIcon::File(FileKind::Other), size))
}

/// Cached Windows system icon for a sidebar place / known-folder role.
pub(crate) fn stock_place_icon(
    icon: crate::assets::Icon,
    size: gpui::Pixels,
) -> Option<Arc<RenderImage>> {
    use crate::assets::Icon;
    match icon {
        Icon::Folder => lookup_stock(StockIcon::Folder, size),
        Icon::Drive => lookup_stock(StockIcon::Drive, size),
        Icon::NetDrive => lookup_stock(StockIcon::NetworkDrive, size),
        Icon::KfHome => lookup_stock(StockIcon::Home, size),
        Icon::KfUser
        | Icon::KfDesktop
        | Icon::KfDownload
        | Icon::KfDocuments
        | Icon::KfPictures
        | Icon::KfMusic
        | Icon::KfVideos
        | Icon::Cloud => lookup_stock(StockIcon::Known(icon), size)
            .or_else(|| lookup_stock(StockIcon::Folder, size)),
        _ => None,
    }
}

/// Cached Windows This PC icon.
pub(crate) fn stock_this_pc_icon(size: gpui::Pixels) -> Option<Arc<RenderImage>> {
    lookup_stock(StockIcon::ThisPc, size)
}

/// Cached Windows Recycle Bin icon.
pub(crate) fn stock_recycle_bin_icon(size: gpui::Pixels) -> Option<Arc<RenderImage>> {
    lookup_stock(StockIcon::RecycleBin, size)
}

/// Fixed-size transparent placeholder while a Windows icon is warming in the background.
pub(crate) fn icon_placeholder(size: gpui::Pixels) -> gpui::AnyElement {
    use gpui::prelude::*;
    gpui::div().size(size).flex_none().into_any_element()
}

const fn representative_ext(kind: FileKind) -> &'static str {
    match kind {
        FileKind::Folder | FileKind::Other => "",
        FileKind::Pdf => "pdf",
        FileKind::Document => "docx",
        FileKind::Spreadsheet => "xlsx",
        FileKind::Presentation => "pptx",
        FileKind::Text => "txt",
        FileKind::Archive => "zip",
        FileKind::Image => "png",
        FileKind::Video => "mp4",
        FileKind::Audio => "mp3",
        FileKind::Code => "rs",
        FileKind::Executable => "exe",
        FileKind::Shortcut => "lnk",
        FileKind::Font => "ttf",
        FileKind::DiskImage => "iso",
    }
}

fn cache_stock_thumb(kind: StockIcon, px: u32, thumb: Option<Thumbnail>) {
    let Some(image) = thumb
        .and_then(|t| fit_icon(t, px))
        .and_then(to_render_image)
    else {
        return;
    };
    STOCK_ICONS.lock().entry((kind, px)).or_insert(image);
}

fn warm_stock_icons(shell: &dyn crate::shell::Shell) {
    use crate::assets::Icon;
    use crate::shell::{KnownFolder, PlaceKind};
    const SIZES: [u32; 5] = [16, 20, 24, 32, 48];
    const FILE_KINDS: [FileKind; 14] = [
        FileKind::Pdf,
        FileKind::Document,
        FileKind::Spreadsheet,
        FileKind::Presentation,
        FileKind::Text,
        FileKind::Archive,
        FileKind::Image,
        FileKind::Video,
        FileKind::Audio,
        FileKind::Code,
        FileKind::Executable,
        FileKind::Shortcut,
        FileKind::Font,
        FileKind::DiskImage,
    ];
    for px in SIZES {
        cache_stock_thumb(StockIcon::Folder, px, shell.attribute_icon("", true, px));
        cache_stock_thumb(StockIcon::Drive, px, shell.drive_icon(false, px));
        cache_stock_thumb(StockIcon::NetworkDrive, px, shell.drive_icon(true, px));
        cache_stock_thumb(StockIcon::Home, px, shell.home_icon(px));
        cache_stock_thumb(StockIcon::ThisPc, px, shell.this_pc_icon(px));
        cache_stock_thumb(StockIcon::RecycleBin, px, shell.recycle_bin_icon(px));
        cache_stock_thumb(
            StockIcon::File(FileKind::Other),
            px,
            shell.attribute_icon("", false, px),
        );
        for kind in FILE_KINDS {
            let ext = representative_ext(kind);
            let thumb = shell
                .type_icon(ext, px)
                .or_else(|| shell.attribute_icon(ext, false, px));
            cache_stock_thumb(StockIcon::File(kind), px, thumb);
        }
    }
    for place in shell.load_places() {
        let icon = match place.kind {
            PlaceKind::Folder(KnownFolder::Profile) => Icon::KfUser,
            PlaceKind::Folder(KnownFolder::Desktop) => Icon::KfDesktop,
            PlaceKind::Folder(KnownFolder::Downloads) => Icon::KfDownload,
            PlaceKind::Folder(KnownFolder::Documents) => Icon::KfDocuments,
            PlaceKind::Folder(KnownFolder::Pictures) => Icon::KfPictures,
            PlaceKind::Folder(KnownFolder::Music) => Icon::KfMusic,
            PlaceKind::Folder(KnownFolder::Videos) => Icon::KfVideos,
            PlaceKind::Cloud => Icon::Cloud,
            _ => continue,
        };
        for px in [16u32, 32] {
            cache_stock_thumb(StockIcon::Known(icon), px, shell.file_icon(&place.path, px));
        }
    }
}

impl MediaKind {
    const fn uses_thumbnail_host(self) -> bool {
        matches!(
            self,
            Self::ShellThumbnail
                | Self::CloudThumbnail
                | Self::RegisteredThumbnail
                | Self::FolderPreview
        )
    }

    /// A picture of the content (shown like a photo), not an icon.
    pub(crate) const fn is_picture(self) -> bool {
        matches!(
            self,
            Self::Thumbnail
                | Self::ShellThumbnail
                | Self::CloudThumbnail
                | Self::RegisteredThumbnail
                | Self::FolderPreview
                | Self::Pdf
        )
    }
}

/// File path plus mtime and size: an edited file gets a new key and never a stale thumbnail.
/// Thumbnails also carry the size they are decoded at (one of [`SOURCE_SIZES`]).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct MediaKey {
    pub(crate) path: PathBuf,
    modified: Option<SystemTime>,
    size: u64,
    pub(crate) kind: MediaKind,
    /// Longest side to decode a thumbnail at. For system icons the physical size they are drawn at
    /// (see [`icon_source_px`]), or 0 for the fixed [`SYSTEM_ICON_SIZE`].
    px: u32,
}

/// Per extension: whether the registered icon is the file itself (so no type icon exists), as
/// far as the background lookup ([`start_icon_probe`]) has found out; `false` until it answers.
#[derive(Default)]
struct PerFileIcons {
    known: HashMap<String, bool>,
    asked: HashSet<String>,
}

static PER_FILE_ICONS: LazyLock<Mutex<PerFileIcons>> = LazyLock::new(Mutex::default);
static PROBE: OnceLock<flume::Sender<String>> = OnceLock::new();

/// A file as listed: path, modified time and size (an edited file is another one).
type FileVersion = (PathBuf, Option<SystemTime>, u64);

/// Design files found to carry no thumbnail (or one that doesn't decode) this run: they get their
/// type's icon instead, and aren't read again until they change.
static NO_PREVIEW: LazyLock<Mutex<HashSet<FileVersion>>> = LazyLock::new(Mutex::default);
/// Forgotten past this many, so a long session over many folders doesn't grow it for good.
const NO_PREVIEW_MAX: usize = 4096;

fn has_no_preview(path: &Path, entry: &Entry) -> bool {
    NO_PREVIEW
        .lock()
        .contains(&(path.to_path_buf(), entry.modified, entry.size))
}

fn remember_no_preview(key: &MediaKey) {
    let mut known = NO_PREVIEW.lock();
    if known.len() >= NO_PREVIEW_MAX {
        known.clear();
    }
    known.insert((key.path.clone(), key.modified, key.size));
}

/// Largest side a folder's custom icon is asked at: an `.ico`'s largest frame.
const FOLDER_ICON_MAX: u32 = 256;

fn icon_is_per_file(ext: &str) -> bool {
    let mut state = PER_FILE_ICONS.lock();
    if let Some(&known) = state.known.get(ext) {
        return known;
    }
    if state.asked.len() >= 4096 {
        state.asked.clear();
    }
    if let Some(probe) = PROBE.get()
        && state.asked.insert(ext.to_owned())
    {
        let _ = probe.send(ext.to_owned());
    }
    drop(state);
    false
}

pub(crate) fn start_icon_probe(
    source: impl Fn(&str) -> Option<String> + Send + 'static,
    changed: impl Fn() + Send + 'static,
) {
    let (tx, rx) = flume::unbounded::<String>();
    if PROBE.set(tx).is_err() {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("icon-probe".into())
        .spawn(move || {
            while let Ok(ext) = rx.recv() {
                let per_file = source(&ext)
                    .is_some_and(|icon| iris_core::filetype::default_icon_is_the_file(&icon));
                let mut state = PER_FILE_ICONS.lock();
                if state.known.len() >= 4096 {
                    state.known.clear();
                }
                state.known.insert(ext, per_file);
                drop(state);
                changed();
            }
        });
    if let Err(e) = spawned {
        log::warn!("icon probe thread: {e}");
    }
}

impl MediaKey {
    fn windows_icon(path: PathBuf, source: WindowsIconSource, logical: f32, scale: f32) -> Self {
        let dpi = (scale * 96.).round().clamp(96., 1536.);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "DPI is clamped"
        )]
        let dpi = dpi as u16;
        Self {
            path,
            modified: None,
            size: 0,
            kind: MediaKind::WindowsIcon { source, dpi },
            px: icon_source_px(logical, scale),
        }
    }

    pub(crate) fn windows_type(extension: &str, logical: f32, scale: f32) -> Self {
        Self::windows_icon(
            PathBuf::from(extension.to_ascii_lowercase()),
            WindowsIconSource::Type,
            logical,
            scale,
        )
    }

    pub(crate) fn windows_folder(logical: f32, scale: f32) -> Self {
        Self::windows_icon(PathBuf::new(), WindowsIconSource::Folder, logical, scale)
    }

    /// Keep a bounded set of physical sizes while zooming. Details and chrome still
    /// request pixel-exact small icons. Intermediate buckets limit high-DPI overhead.
    pub(crate) fn grid_icon(mut self) -> Self {
        debug_assert!(matches!(self.kind, MediaKind::WindowsIcon { .. }));
        // Keep the same resource frame for stock AND desktop.ini folders.
        // Otherwise a size change can briefly replace a custom icon with a cover.
        if matches!(
            self.kind,
            MediaKind::WindowsIcon {
                source: WindowsIconSource::Folder | WindowsIconSource::FolderPath,
                ..
            }
        ) {
            self.px = MAX_ICON_PX;
            return self;
        }
        self.px = [16, 24, 32, 48, 64, 96, 128, 192]
            .into_iter()
            .find(|&edge| edge >= self.px)
            .unwrap_or(MAX_ICON_PX);
        self
    }

    pub(crate) fn windows_drive(remote: bool, logical: f32, scale: f32) -> Self {
        let source = if remote {
            WindowsIconSource::NetworkDrive
        } else {
            WindowsIconSource::Drive
        };
        Self::windows_icon(PathBuf::new(), source, logical, scale)
    }

    pub(crate) fn windows_home(logical: f32, scale: f32) -> Self {
        Self::windows_icon(PathBuf::new(), WindowsIconSource::Home, logical, scale)
    }

    pub(crate) fn windows_this_pc(logical: f32, scale: f32) -> Self {
        Self::windows_icon(PathBuf::new(), WindowsIconSource::ThisPc, logical, scale)
    }

    pub(crate) fn windows_recycle_bin(logical: f32, scale: f32, full: bool) -> Self {
        let mut key = Self::windows_icon(
            PathBuf::new(),
            WindowsIconSource::RecycleBin,
            logical,
            scale,
        );
        key.size = u64::from(full);
        key
    }

    pub(crate) fn windows_place(
        path: &Path,
        icon: crate::assets::Icon,
        logical: f32,
        scale: f32,
    ) -> (Self, Option<Self>) {
        use crate::assets::Icon;
        let drive_root = windows_drive_root(path);
        if drive_root || matches!(icon, Icon::Drive | Icon::NetDrive) {
            return (
                Self::windows_drive(icon == Icon::NetDrive, logical, scale),
                drive_root.then(|| {
                    Self::windows_icon(
                        path.to_path_buf(),
                        WindowsIconSource::DrivePath,
                        logical,
                        scale,
                    )
                }),
            );
        }
        let source = match icon {
            Icon::Cloud
            | Icon::KfUser
            | Icon::KfDesktop
            | Icon::KfDownload
            | Icon::KfDocuments
            | Icon::KfPictures
            | Icon::KfMusic
            | Icon::KfVideos => WindowsIconSource::PlacePath,
            _ => WindowsIconSource::FolderPath,
        };
        (
            Self::windows_folder(logical, scale),
            Some(Self::windows_icon(
                path.to_path_buf(),
                source,
                logical,
                scale,
            )),
        )
    }

    pub(crate) fn windows_entry(
        entry: &Entry,
        path: impl FnOnce() -> PathBuf,
        logical: f32,
        scale: f32,
    ) -> (Self, Option<Self>) {
        let folder = entry.is_dir_like();
        let fallback = if folder {
            Self::windows_folder(logical, scale)
        } else {
            Self::windows_type(entry.extension(), logical, scale)
        };
        let extension = entry.extension();
        let exact = !entry.is_cloud_placeholder()
            && if folder {
                crate::localized::may_have_name(entry.attributes)
            } else {
                ["exe", "lnk", "ico", "cur", "url"]
                    .iter()
                    .any(|ext| extension.eq_ignore_ascii_case(ext))
            };
        let exact = exact.then(|| {
            let source = if folder {
                WindowsIconSource::FolderPath
            } else {
                WindowsIconSource::FilePath
            };
            let mut key = Self::windows_icon(path(), source, logical, scale);
            key.modified = entry.modified;
            key.size = entry.size;
            key
        });
        (fallback, exact)
    }

    pub(crate) fn windows_recent(path: &Path, logical: f32, scale: f32) -> (Self, Option<Self>) {
        let ext = path
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or_default();
        let exact = ["exe", "lnk", "ico", "cur", "url"]
            .iter()
            .any(|kind| ext.eq_ignore_ascii_case(kind))
            .then(|| {
                Self::windows_icon(
                    path.to_path_buf(),
                    WindowsIconSource::FilePath,
                    logical,
                    scale,
                )
            });
        (Self::windows_type(ext, logical, scale), exact)
    }

    /// Media for an entry, with optional thumbnails decoded at `thumbnail_px`.
    /// `entry.name` may be a nested tree row's relative path.
    #[cfg(test)]
    pub(crate) fn sized(dir: &Path, entry: &Entry, thumbnail_px: Option<u32>) -> Option<Self> {
        Self::at(dir.join(&*entry.name), entry, thumbnail_px)
    }

    /// Key for the file at `path` (whose listing entry is `entry`).
    pub(crate) fn at(path: PathBuf, entry: &Entry, thumbnail_px: Option<u32>) -> Option<Self> {
        if entry.is_dir_like() {
            return Self::folder_icon(path, entry, thumbnail_px);
        }
        // A design file's own thumbnail (#365), until it turns out to have none: then its type's
        // icon, below. Without thumbnails (Details) that icon at once.
        if let Some(px) = thumbnail_px
            && can_design_thumbnail(entry)
            && !has_no_preview(&path, entry)
        {
            return Some(Self {
                path,
                modified: entry.modified,
                size: entry.size,
                kind: MediaKind::Thumbnail,
                px,
            });
        }
        if wants_type_icon(entry)
            && !entry.is_cloud_placeholder()
            && icon_is_per_file(entry.extension())
        {
            // The registered icon is the file's own (`%1`): ask for this file, like `.ico`. Not
            // for an online-only cloud file: reading it would download it.
            return Some(Self {
                path,
                modified: entry.modified,
                size: entry.size,
                kind: MediaKind::SystemIcon,
                px: 0,
            });
        }
        if let Some(key) = Self::type_icon(entry) {
            return Some(key);
        }
        if wants_system_icon(entry) || wants_url_icon(entry) {
            return Some(Self {
                path,
                modified: entry.modified,
                size: entry.size,
                kind: MediaKind::SystemIcon,
                px: 0,
            });
        }
        Self::picture_at(path, entry, thumbnail_px?)
    }

    fn can_cloud_thumbnail(entry: &Entry) -> bool {
        entry.kind == iris_core::EntryKind::File
            && entry.size > 0
            && matches!(
                file_kind(entry),
                FileKind::Image
                    | FileKind::Video
                    | FileKind::Pdf
                    | FileKind::Document
                    | FileKind::Spreadsheet
                    | FileKind::Presentation
            )
    }

    /// Content for an icon tile. Icon fallbacks are queued separately.
    pub(crate) fn grid_picture(
        dir: &Path,
        entry: &Entry,
        px: u32,
        preview_folders: bool,
    ) -> Option<Self> {
        let path = dir.join(&*entry.name);
        if entry.is_cloud_placeholder() {
            return Self::can_cloud_thumbnail(entry).then_some(Self {
                path,
                modified: entry.modified,
                size: entry.size,
                kind: MediaKind::CloudThumbnail,
                px,
            });
        }
        let kind = if entry.kind == iris_core::EntryKind::Dir && preview_folders {
            MediaKind::FolderPreview
        } else if let Some(kind) = Self::picture_kind(entry)
            .or_else(|| can_design_thumbnail(entry).then_some(MediaKind::Thumbnail))
            .filter(|kind| *kind != MediaKind::Thumbnail || !has_no_preview(&path, entry))
        {
            kind
        } else if entry.kind == iris_core::EntryKind::File
            && entry.size > 0
            && !entry.extension().is_empty()
        {
            MediaKind::RegisteredThumbnail
        } else {
            return None;
        };
        // One frame per directory version, including across pauses between
        // wheel ticks. Windows can return different artwork for other tiers.
        let px = if kind == MediaKind::FolderPreview {
            MAX_ICON_PX
        } else {
            px
        };
        Some(Self {
            path,
            modified: entry.modified,
            size: entry.size,
            kind,
            px,
        })
    }

    /// Read-ahead uses the established decoders and skips cloud placeholders.
    pub(crate) fn prefetched_picture(dir: &Path, entry: &Entry, px: u32) -> Option<Self> {
        if entry.is_cloud_placeholder() {
            return None;
        }
        let kind = Self::picture_kind(entry)?;
        let path = dir.join(&*entry.name);
        if kind == MediaKind::Thumbnail && has_no_preview(&path, entry) {
            return None;
        }
        Some(Self {
            path,
            modified: entry.modified,
            size: entry.size,
            kind,
            px,
        })
    }

    /// Key for a content thumbnail at an existing cache size.
    pub(crate) fn picture_at(path: PathBuf, entry: &Entry, px: u32) -> Option<Self> {
        let kind = Self::picture_kind(entry)?;
        Some(Self {
            path,
            modified: entry.modified,
            size: entry.size,
            kind,
            px,
        })
    }

    fn picture_kind(entry: &Entry) -> Option<MediaKind> {
        let kind = if can_video_thumbnail(entry)
            || can_audio_thumbnail(entry)
            || maybe_transport_stream(entry)
            || can_office_thumbnail(entry)
            || can_system_image_thumbnail(entry)
        {
            MediaKind::ShellThumbnail
        } else if can_pdf_thumbnail(entry) {
            MediaKind::Pdf
        } else if can_thumbnail(entry) {
            MediaKind::Thumbnail
        } else {
            return None;
        };
        Some(kind)
    }

    /// Key for a folder's custom icon: only folders Windows would read a `desktop.ini` for (the
    /// read-only or system attribute, `localized::may_have_name`), so most folders ask nothing; a
    /// folder whose `desktop.ini` names no icon keeps the theme's. With thumbnails (the icons
    /// view) it is asked at the thumbnail size, so it fills the tile as Explorer's extra large
    /// icons do; otherwise at the list icon's size ([`Self::with_icon_px`]).
    fn folder_icon(path: PathBuf, entry: &Entry, thumbnail_px: Option<u32>) -> Option<Self> {
        (crate::localized::may_have_name(entry.attributes) && !entry.is_cloud_placeholder()).then(
            || Self {
                path,
                modified: entry.modified,
                size: 0,
                kind: MediaKind::FolderIcon,
                px: thumbnail_px.map_or(0, |px| px.min(FOLDER_ICON_MAX)),
            },
        )
    }

    /// Key for the icon Windows has for `entry`'s type ([`wants_type_icon`]): one per
    /// extension, shared by every file of that type. Reads no file, so also for folders where
    /// thumbnails and file icons aren't loaded (network shares).
    pub(crate) fn type_icon(entry: &Entry) -> Option<Self> {
        (wants_type_icon(entry)
            && (entry.is_cloud_placeholder() || !icon_is_per_file(entry.extension())))
        .then(|| Self {
            path: PathBuf::from(format!("{TYPE_ICON_PREFIX}{}", entry.extension())),
            modified: None,
            size: 0,
            kind: MediaKind::SystemIcon,
            px: 0,
        })
    }

    /// A system icon key that wants its icon at `px` physical pixels (see [`icon_source_px`]), so
    /// it is drawn 1:1 instead of being shrunk by the GPU. Other kinds are returned as they are.
    pub(crate) fn with_icon_px(mut self, px: u32) -> Self {
        // A folder icon asked at the thumbnail size keeps it.
        if self.kind == MediaKind::SystemIcon
            || (self.kind == MediaKind::FolderIcon && self.px == 0)
        {
            self.px = px;
        }
        self
    }

    /// The extension of a [`Self::type_icon`] key.
    fn type_icon_extension(&self) -> Option<&str> {
        self.path.to_str()?.strip_prefix(TYPE_ICON_PREFIX)
    }

    /// File path and resource index/id of a [`Self::resource_icon`] key.
    fn resource_icon_spec(&self) -> Option<(&Path, i32)> {
        let rest = self.path.to_str()?.strip_prefix(RESOURCE_ICON_PREFIX)?;
        let (index, file) = rest.split_once(':')?;
        Some((Path::new(file), index.parse().ok()?))
    }

    fn thumb_key(&self) -> ThumbKey {
        ThumbKey {
            path: self.path.clone(),
            modified: self.modified,
            size: self.size,
            px: self.px,
            // Earlier Shell frames may have been flattened and stored as JPEG.
            // Leave photos and PDFs in the existing cache. Folder covers bypass it.
            decoder_revision: u8::from(self.kind.uses_thumbnail_host()),
        }
    }

    pub(crate) fn associated_icon(extension: &str, px: u32) -> Self {
        Self::shell_icon(PathBuf::from(format!("{TYPE_ICON_PREFIX}{extension}")), px)
    }

    pub(crate) fn resource_icon(path: PathBuf, index: i32, px: u32) -> Self {
        Self::shell_icon(
            PathBuf::from(format!("{RESOURCE_ICON_PREFIX}{index}:{}", path.display())),
            px,
        )
    }

    pub(crate) const fn shell_icon(path: PathBuf, px: u32) -> Self {
        Self {
            path,
            modified: None,
            size: 0,
            kind: MediaKind::SystemIcon,
            px,
        }
    }

    pub(crate) fn handler_icon(extension: &str, px: u32) -> Self {
        Self::shell_icon(
            PathBuf::from(format!("*handler.{}", extension.to_lowercase())),
            px,
        )
    }

    #[cfg(feature = "plugins")]
    pub(crate) fn plugin_icon(path: PathBuf, entry: Option<&Entry>, px: u32) -> Self {
        entry.and_then(Self::type_icon).map_or_else(
            || Self {
                path,
                modified: entry.and_then(|entry| entry.modified),
                size: entry.map_or(0, |entry| entry.size),
                kind: MediaKind::SystemIcon,
                px,
            },
            |key| key.with_icon_px(px),
        )
    }

    #[cfg(feature = "plugins")]
    pub(crate) fn load_for_plugin(
        &self,
        services: &Services,
        deadline: std::time::Instant,
        cancelled: &flume::Receiver<()>,
    ) -> Result<Option<Thumbnail>, crate::shell::ShellError> {
        let shell = services.shell.as_ref();
        match self.kind {
            MediaKind::Thumbnail => Ok(load_image_thumbnail(self, services.fs.as_ref())),
            MediaKind::SystemIcon | MediaKind::FolderIcon => {
                Ok(load_icon(self, services.fs.as_ref(), shell))
            }
            MediaKind::CloudThumbnail => {
                load_shell_thumbnail(self, |path, px| shell.shell_thumbnail_cached(path, px))
            }
            MediaKind::WindowsIcon { source, .. } => Ok(load_windows_icon(
                self,
                source,
                services.fs.as_ref(),
                shell,
                &AtomicBool::new(false),
            )),
            MediaKind::FolderPreview | MediaKind::RegisteredThumbnail => Ok(None),
            MediaKind::ShellThumbnail | MediaKind::Pdf => load_shell_thumbnail(self, |path, px| {
                crate::thumb_host::plugin_thumbnail(
                    path,
                    px,
                    self.kind == MediaKind::Pdf,
                    deadline,
                    cancelled,
                )
                .map_err(|error| std::io::Error::other(error).into())
            }),
        }
    }
}

fn load_image_thumbnail(key: &MediaKey, fs: &dyn iris_core::Fs) -> Option<Thumbnail> {
    let design = key
        .path
        .extension()
        .and_then(|ext| ext.to_str())
        .and_then(|ext| design_file(&ext.to_ascii_lowercase()));
    let thumb = thumb_cache().load(&key.thumb_key(), || match design {
        // Only the part that holds the picture is read, however big the file is.
        Some(design) => iris_core::thumbs::design_thumbnail(fs, &key.path, design, key.px.max(1)),
        None => fs
            .read(&key.path, MAX_THUMBNAIL_SOURCE)
            .ok()
            .and_then(|bytes| decode_thumbnail(&bytes, key.px.max(1)).ok()),
    });
    if thumb.is_none() {
        remember_no_preview(key);
    }
    thumb
}

fn load_icon(
    key: &MediaKey,
    fs: &dyn iris_core::Fs,
    shell: &dyn crate::shell::Shell,
) -> Option<Thumbnail> {
    if let Some((path, index)) = key.resource_icon_spec() {
        shell.icon_resource(path, index, icon_request_px(key.px))
    } else if let Some(ext) = key.type_icon_extension() {
        shell.type_icon(ext, key.px)
    } else if is_url_path(&key.path) {
        url_icon(fs, shell, &key.path, icon_request_px(key.px))
    } else {
        shell.file_icon(&key.path, icon_request_px(key.px))
    }
    .and_then(|icon| fit_icon(icon, key.px))
}

fn is_url_path(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("url"))
}

/// Resolves an Internet Shortcut (`.url`) icon such as a Steam game shortcut (`IconFile`/`IconIndex`),
/// falling back to Windows' file icon when the `.url` names none or the icon resource is missing.
fn url_icon(
    fs: &dyn iris_core::Fs,
    shell: &dyn crate::shell::Shell,
    path: &Path,
    px: u32,
) -> Option<Thumbnail> {
    if let Some(spec) = crate::localized::read_url_icon(fs, path) {
        let base = path.parent().unwrap_or_else(|| Path::new(""));
        let icon_path =
            crate::localized::icon_file(base, &spec.file, |text| shell.expand_env(text));
        if let Some(icon) = shell.icon_resource(&icon_path, spec.index, px) {
            return Some(icon);
        }
    }
    shell.file_icon(path, px)
}

fn windows_drive_root(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    let mut components = path.components();
    matches!(components.next(), Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        && components.next() == Some(Component::RootDir)
        && components.next().is_none()
}

fn load_windows_icon(
    key: &MediaKey,
    source: WindowsIconSource,
    fs: &dyn iris_core::Fs,
    shell: &dyn crate::shell::Shell,
    cancel: &AtomicBool,
) -> Option<Thumbnail> {
    use WindowsIconSource::{
        Drive, DrivePath, FilePath, Folder, FolderPath, Home, NetworkDrive, PlacePath, RecycleBin,
        ThisPc, Type,
    };
    if cancel.load(Ordering::Acquire) {
        return None;
    }
    let px = key.px;
    let icon = match source {
        Type => shell.attribute_icon(key.path.to_str()?, false, px),
        Folder => shell.attribute_icon("", true, px),
        Drive | NetworkDrive => shell.drive_icon(source == NetworkDrive, px),
        Home => shell.home_icon(px),
        ThisPc => shell.this_pc_icon(px),
        #[cfg(windows)]
        RecycleBin if key.size == 1 => {
            crate::platform::sys::full_bin_icon(px).or_else(|| shell.recycle_bin_icon(px))
        }
        RecycleBin => shell.recycle_bin_icon(px),
        DrivePath => shell.custom_drive_icon(&key.path, px),
        FolderPath => return folder_icon(fs, shell, &key.path, px).image(),
        FilePath | PlacePath => {
            if iris_core::remote::is_remote(&key.path) || iris_core::fs::is_network_path(&key.path)
            {
                return None;
            }
            let entry = fs.stat(&key.path).ok()?;
            if cancel.load(Ordering::Acquire) || entry.is_cloud_placeholder() {
                return None;
            }
            if is_url_path(&key.path) {
                url_icon(fs, shell, &key.path, px)
            } else {
                shell.file_icon(&key.path, px)
            }
        }
    }?;
    if cancel.load(Ordering::Acquire) {
        None
    } else {
        fit_icon(icon, px)
    }
}

/// Read PowerPoint's embedded thumbnail if a Windows handler didn't return one.
fn presentation_thumbnail(fs: &dyn iris_core::Fs, path: &Path, px: u32) -> Option<Thumbnail> {
    use iris_core::office::{OfficeKind, office_kind, read_embedded_thumbnail};
    let name = path.file_name()?.to_str()?;
    if office_kind(name) != Some(OfficeKind::Presentation) {
        return None;
    }
    let bytes = read_embedded_thumbnail(fs.open(path).ok()?).ok()??;
    decode_thumbnail(&bytes, px).ok()
}

fn load_shell_thumbnail(
    key: &MediaKey,
    render: impl FnOnce(&Path, u32) -> Result<Option<Thumbnail>, crate::shell::ShellError>,
) -> Result<Option<Thumbnail>, crate::shell::ShellError> {
    if key.kind == MediaKind::FolderPreview {
        // No Iris compressed or disk copy. Only misses need the thumbnail host.
        return render(&key.path, key.px);
    }
    let mut error = None;
    let image = thumb_cache().load(&key.thumb_key(), || {
        render(&key.path, key.px.max(1)).unwrap_or_else(|err| {
            error = Some(err);
            None
        })
    });
    error.map_or(Ok(image), Err)
}

enum MediaEvent {
    Loaded(MediaKey, Option<Thumbnail>),
    CloudMiss(MediaKey),
    /// The thumbnail host couldn't be asked: nothing is kept, so the item is asked again the next
    /// time it's wanted (by then the host may start).
    Unavailable(MediaKey),
    CancelledIcon(MediaKey),
    Icon(MediaKey, u64, IconRead),
    LocalDisk(PathBuf, bool),
    ThumbnailHandler(String, bool),
    StockWarmed,
}

struct GlobalMedia(Entity<MediaStore>);

impl Global for GlobalMedia {}

#[cfg(feature = "plugins")]
pub(crate) enum PluginCache {
    Miss,
    Unavailable,
    Image(Arc<RenderImage>),
}

#[derive(Default)]
struct NetworkTimers {
    /// The network lane held something back for a turn or a copy ([`NetLane`]): it is looked at
    /// again in a while.
    waits: bool,
    /// A look at the lane is on its way, soon after a read ended or after a wait ([`NET_SOON`],
    /// [`NET_POLL`]).
    soon: bool,
    poll: bool,
}

pub(crate) struct MediaStore {
    services: Services,
    /// Decoded images; a `None` means loading failed (not retried until the file changes).
    decoded: Decoded<MediaKey, Arc<RenderImage>>,
    folders: Decoded<MediaKey, Arc<RenderImage>>,
    windows_types: Decoded<MediaKey, Arc<RenderImage>>,
    windows_paths: Decoded<MediaKey, Arc<RenderImage>>,
    /// What each view on screen wants, by view and window.
    pins: Pins<MediaKey, EntityId, WindowId>,
    thumbs: Loader<MediaKey>,
    icons: Loader<MediaKey>,
    videos: Loader<MediaKey>,
    clouds: Loader<MediaKey>,
    cloud_wait: HashMap<MediaKey, std::time::Instant>,
    pdfs: Loader<MediaKey>,
    handler_probe: Loader<String>,
    thumbnail_handlers: HashMap<String, bool>,
    folder_preview_changes: HashMap<PathBuf, SystemTime>,
    network: NetworkTimers,
    /// Compressed thumbnails were decoded on the UI thread this frame (eviction is due after it).
    decoded_in_frame: bool,
    sync_decode_elapsed: Duration,
    /// The loaders are told what is wanted at the end of the next frame even if it didn't change
    /// (the thumbnail host couldn't be asked, and may start now).
    resend: bool,
    // Bumped once per refresh. Only visible icons read stale slots, never folder previews.
    icon_generation: Arc<AtomicU64>,
    pub(crate) bin_full: bool,
    #[cfg(windows)]
    _bin_task: Option<Task<()>>,
    local_disk: HashMap<PathBuf, bool>,
    local_pending: HashSet<PathBuf>,
    tx: flume::Sender<MediaEvent>,
    _task: Task<()>,
    _window_closed: Subscription,
}

/// Drive root (`C:\`); `None` for UNC or relative paths (never thumbnailed).
fn drive_root(path: &Path) -> Option<PathBuf> {
    match path.components().next()? {
        Component::Prefix(p) if matches!(p.kind(), std::path::Prefix::Disk(_)) => Some(
            PathBuf::from(format!("{}\\", p.as_os_str().to_string_lossy())),
        ),
        _ => None,
    }
}

/// Physical side a system icon drawn `logical` pixels wide on a display scaled by `scale` is
/// extracted at: the size it covers on screen, never above [`MAX_ICON_PX`] (the largest frame
/// Windows keeps) and never below 16. At 150% a 64 px tile icon is asked for at 96 px, not at 64
/// and stretched (#748).
pub(crate) fn icon_source_px(logical: f32, scale: f32) -> u32 {
    let physical = (logical * scale.max(1.)).round().clamp(16., 256.);
    // In 16..=256 after the clamp.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped"
    )]
    let px = physical as u32;
    px.min(MAX_ICON_PX)
}

/// The custom icon of the folder `dir` at `px`, as its `desktop.ini` names it (#274); `None`
/// when it names none, the folder isn't one Windows reads a `desktop.ini` for, or the icon is one
/// Windows itself gave a folder of its own (Documents, Downloads...: those keep Iris's icons).
/// The absence of a custom icon is authoritative. An I/O failure isn't.
enum IconRead {
    Image(Thumbnail),
    Default,
    Unavailable,
}
impl IconRead {
    fn loaded(image: Option<Thumbnail>) -> Self {
        image.map_or(Self::Unavailable, Self::Image)
    }
    fn image(self) -> Option<Thumbnail> {
        if let Self::Image(t) = self {
            Some(t)
        } else {
            None
        }
    }
}

fn folder_icon(
    fs: &dyn iris_core::Fs,
    shell: &dyn crate::shell::Shell,
    dir: &Path,
    px: u32,
) -> IconRead {
    if iris_core::remote::is_remote(dir) || iris_core::fs::is_network_path(dir) {
        return IconRead::Unavailable;
    }
    let Ok(entry) = fs.stat(dir) else {
        return IconRead::Unavailable;
    };
    if entry.is_cloud_placeholder() {
        return IconRead::Unavailable;
    }
    if !crate::localized::may_have_name(entry.attributes) {
        return IconRead::Default;
    }
    let spec = match crate::localized::read_icon(fs, dir) {
        Ok(Some(s)) => s,
        Ok(None) => return IconRead::Default,
        Err(_) => return IconRead::Unavailable,
    };
    let expand = |text: &str| shell.expand_env(text);
    let file = crate::localized::icon_file(dir, &spec.file, expand);
    let windows = PathBuf::from(shell.expand_env("%SystemRoot%"));
    if crate::localized::is_windows_default(&file, spec.index, &windows) {
        return IconRead::Default;
    }
    IconRead::loaded(
        shell
            .icon_resource(&file, spec.index, px)
            .or_else(|| {
                let bare = spec.file.strip_prefix('@')?;
                shell.icon_resource(
                    &crate::localized::icon_file(dir, bare, expand),
                    spec.index,
                    px,
                )
            })
            .and_then(|icon| fit_icon(icon, px)),
    )
}

/// Side to ask Windows for a system icon of a key with `px` (0: the fixed size).
const fn icon_request_px(px: u32) -> u32 {
    if px == 0 {
        SYSTEM_ICON_SIZE
    } else if px > MAX_ICON_PX {
        MAX_ICON_PX
    } else {
        px
    }
}

/// Brings an icon bigger than `px` down to `px` on its longest side by averaging the pixels each
/// new pixel covers (so a line one new pixel wide stays fully opaque), working
/// on premultiplied colour so transparent pixels don't darken the edge. `px` 0 or an icon not
/// bigger than `px` is returned as it is (never enlarged). `None` for a malformed bitmap.
pub(crate) fn fit_icon(icon: Thumbnail, px: u32) -> Option<Thumbnail> {
    let longest = icon.width.max(icon.height);
    if px == 0 || longest <= px {
        return Some(icon);
    }
    if icon.width == 0
        || icon.height == 0
        || icon.rgba.len() != icon.width as usize * icon.height as usize * 4
    {
        return None;
    }
    let width = (icon.width * px / longest).max(1);
    let height = (icon.height * px / longest).max(1);
    let mut rgba = icon.rgba;
    for p in rgba.as_chunks_mut::<4>().0 {
        let a = u16::from(p[3]);
        for c in &mut p[..3] {
            *c = ((u16::from(*c) * a + 127) / 255) as u8;
        }
    }
    let mut rgba = box_shrink(&rgba, (icon.width, icon.height), (width, height));
    for p in rgba.as_chunks_mut::<4>().0 {
        let a = u32::from(p[3]);
        if a != 0 && a != 255 {
            for c in &mut p[..3] {
                *c = ((u32::from(*c) * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    Some(Thumbnail {
        width,
        height,
        rgba,
    })
}

/// Area average of premultiplied RGBA `src` (`from` pixels) down to `to` pixels: each output pixel
/// is the mean of the source area it covers, partial source pixels weighted by their overlap.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "pixel arithmetic on bounded sizes"
)]
fn box_shrink(src: &[u8], from: (u32, u32), to: (u32, u32)) -> Vec<u8> {
    let (sw, sh) = (from.0 as usize, from.1 as usize);
    let (dw, dh) = (to.0 as usize, to.1 as usize);
    let (xs, ys) = (sw as f32 / dw as f32, sh as f32 / dh as f32);
    // Source pixels a span covers, with their overlap.
    let span = |start: f32, len: f32, max: usize| {
        let end = start + len;
        (start.floor() as usize..(end.ceil() as usize).min(max)).map(move |i| {
            let w = (end.min(i as f32 + 1.) - start.max(i as f32)).max(0.);
            (i, w)
        })
    };
    let mut out = vec![0u8; dw * dh * 4];
    for dy in 0..dh {
        for dx in 0..dw {
            let (mut sum, mut total) = ([0f32; 4], 0f32);
            for (y, wy) in span(dy as f32 * ys, ys, sh) {
                for (x, wx) in span(dx as f32 * xs, xs, sw) {
                    let w = wx * wy;
                    let p = &src[(y * sw + x) * 4..(y * sw + x) * 4 + 4];
                    for (s, &c) in sum.iter_mut().zip(p) {
                        *s += f32::from(c) * w;
                    }
                    total += w;
                }
            }
            let o = &mut out[(dy * dw + dx) * 4..(dy * dw + dx) * 4 + 4];
            for (o, s) in o.iter_mut().zip(sum) {
                *o = (s / total.max(f32::EPSILON) + 0.5).min(255.) as u8;
            }
        }
    }
    out
}

pub(crate) fn to_render_image(t: Thumbnail) -> Option<Arc<RenderImage>> {
    let mut bgra = t.rgba;
    for p in bgra.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
    }
    let buffer = image::RgbaImage::from_raw(t.width, t.height, bgra)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])))
}

pub(crate) fn icon_element(image: Arc<RenderImage>, size: gpui::Pixels) -> gpui::AnyElement {
    use gpui::prelude::*;
    gpui::img(image)
        .size(size)
        .flex_none()
        .object_fit(gpui::ObjectFit::Contain)
        .into_any_element()
}

/// Scroll handle's offset clamped to `[-max_offset, 0]`.
///
/// GPUI's wheel listener adds `delta` and notifies the view before `prepaint` clamps it, so
/// reading `.offset()` raw during `render` can see an out-of-bounds offset when scrolling past
/// the start/end or in a non-overflowing container.
pub(crate) fn clamped_scroll_offset(scroll: &gpui::ScrollHandle) -> gpui::Point<gpui::Pixels> {
    let max = scroll.max_offset();
    let offset = scroll.offset();
    gpui::point(
        offset.x.clamp(-max.x.max(gpui::px(0.)), gpui::px(0.)),
        offset.y.clamp(-max.y.max(gpui::px(0.)), gpui::px(0.)),
    )
}

pub(crate) fn visible_scroll_row(scroll: &gpui::ScrollHandle, row: usize) -> bool {
    let mut viewport = scroll.bounds();
    viewport.origin -= clamped_scroll_offset(scroll);
    scroll
        .bounds_for_item(row)
        .map_or(row == 0, |item| viewport.intersects(&item))
}

/// Pixels with less alpha than this are ignored when judging an icon (rounding noise).
const FAINT_ALPHA: u8 = 16;
/// Brightest channel a "dark" glyph pixel may have.
const DARK_MAX: u8 = 96;
/// Widest spread between a pixel's channels for it to count as gray.
const GRAY_SPREAD: u8 = 24;

/// Whether BGRA `pixels` are a monochrome dark glyph: every visible pixel is a dark, near-gray
/// color. Windows hands out these for the light theme, and they vanish on a dark menu.
pub(crate) fn is_dark_mono(pixels: &[u8]) -> bool {
    let mut seen = false;
    for p in pixels.as_chunks::<4>().0 {
        if p[3] < FAINT_ALPHA {
            continue;
        }
        let hi = p[0].max(p[1]).max(p[2]);
        let lo = p[0].min(p[1]).min(p[2]);
        if hi > DARK_MAX || hi - lo > GRAY_SPREAD {
            return false;
        }
        seen = true;
    }
    seen
}

/// A Windows menu icon, with a copy drawn in the dark theme's text color when the icon is a dark
/// monochrome glyph. Made once, where the icon is decoded, not per frame.
#[derive(Clone)]
pub(crate) struct MenuIcon {
    image: Arc<RenderImage>,
    light_on_dark: Option<Arc<RenderImage>>,
}

impl MenuIcon {
    pub(crate) fn new(image: Arc<RenderImage>) -> Self {
        let light_on_dark = recolored(&image);
        Self {
            image,
            light_on_dark,
        }
    }

    pub(crate) fn same_bitmap(&self, other: &Self) -> bool {
        self.image.size(0) == other.image.size(0)
            && self
                .image
                .as_bytes(0)
                .zip(other.image.as_bytes(0))
                .is_some_and(|(a, b)| a == b)
    }

    /// The image to draw in the current theme.
    pub(crate) fn shown(&self) -> Arc<RenderImage> {
        match &self.light_on_dark {
            Some(twin) if crate::theme::is_dark() => Arc::clone(twin),
            _ => Arc::clone(&self.image),
        }
    }

    /// The icon as Windows gave it.
    pub(crate) const fn original(&self) -> &Arc<RenderImage> {
        &self.image
    }
}

/// `image` redrawn in the dark theme's text color, keeping each pixel's alpha, if it is a dark
/// monochrome glyph.
fn recolored(image: &RenderImage) -> Option<Arc<RenderImage>> {
    let size = image.size(0);
    let (w, h) = (
        u32::try_from(size.width.0).ok()?,
        u32::try_from(size.height.0).ok()?,
    );
    let bytes = image.as_bytes(0).filter(|b| is_dark_mono(b))?;
    let ink = crate::theme::dark_text();
    let [b, g, r] = [ink.b, ink.g, ink.r].map(|c| (c.clamp(0., 1.) * 255.).round() as u8);
    let mut pixels = bytes.to_vec();
    for p in pixels.as_chunks_mut::<4>().0 {
        p[..3].copy_from_slice(&[b, g, r]);
    }
    let buffer = image::RgbaImage::from_raw(w, h, pixels)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])))
}

/// The network lane (#1606): what is read over the line for thumbnails goes through it, so a share
/// shows its pictures without slowing the list, a copy, other folders or another server.
///
/// - One read at a time per server (or mapped drive: its place), and two for all of them, so the
///   three threads that read pictures always have one left for the local disks, and a server that
///   doesn't answer holds one of the two, not all.
/// - Only what the views want now: what scrolled away is let go before it starts, as everywhere,
///   and a read that was started can't be called back, so the next one waits for it.
/// - Nothing while Iris copies from or to the place ([`crate::op_queue::transfers_at`]): the copy
///   has the line. Looked at again every [`NET_POLL`].
/// - Not the files above [`NET_MAX_SOURCE`] (videos and audio files aside, where Windows reads a
///   few places of the file, and a host process ends the attempt after a while), and not the
///   icons of programs and shortcuts, which are read from each file (shortcuts from what they
///   point at too): they keep the type's icon, as with thumbnails off.
const NET_PER_PLACE: usize = 1;
/// See [`NET_PER_PLACE`].
const NET_TOTAL: usize = 2;
/// The biggest picture or document thumbnailed from a network location: reading it whole is the
/// cost (a thumbnail of a JPEG without a preview in its EXIF block, a PNG, a document, all of it).
pub(crate) const NET_MAX_SOURCE: u64 = 16 << 20;
/// How long after a read over the network ends the next is looked for: the loader marks the file
/// done a moment after it sends it.
const NET_SOON: Duration = Duration::from_millis(15);
/// How often what the lane holds back is looked at again while it waits for a copy.
const NET_POLL: Duration = Duration::from_millis(500);

/// Whether a file `size` bytes long with the extension `ext` is too big to be thumbnailed over the
/// network ([`NET_MAX_SOURCE`]).
fn over_network_limit(ext: &str, size: u64) -> bool {
    size > NET_MAX_SOURCE
        && !matches!(
            iris_core::filetype::kind_for_extension(ext),
            FileKind::Video | FileKind::Audio
        )
}

/// Whether making `key` reads a file (a thumbnail, a frame, a page, a program's own icon), which
/// is what the network lane carries: not the icons of a type, which no file is read for, nor a
/// folder's pictures, a phone's, an online-only file's or a photo's EXIF preview, none of which
/// are made on a network location.
fn reads_a_file(key: &MediaKey) -> bool {
    match key.kind {
        MediaKind::Thumbnail
        | MediaKind::Pdf
        | MediaKind::ShellThumbnail
        | MediaKind::RegisteredThumbnail
        | MediaKind::FolderPreview => true,
        MediaKind::SystemIcon => key.type_icon_extension().is_none(),
        _ => false,
    }
}

/// `\\server` for a path on a share, which is how the network lane names the server, and what a
/// running copy's items are within ([`crate::op_queue::transfers_at`]); the path itself for any
/// other.
fn server_root(path: &Path) -> PathBuf {
    use std::path::{Component, Prefix};
    match path.components().next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::UNC(server, _) | Prefix::VerbatimUNC(server, _) => {
                let mut root = std::ffi::OsString::from(r"\\");
                root.push(server);
                PathBuf::from(root)
            }
            _ => path.to_path_buf(),
        },
        _ => path.to_path_buf(),
    }
}

/// What the network lane has let through while one set of wanted keys is looked through
/// ([`MediaStore::net_holds`]).
#[derive(Default)]
struct NetLane {
    /// The keys under way now on a network location.
    running: HashSet<MediaKey>,
    /// By place: how many are under way or let through, and whether a copy is running there.
    places: HashMap<PathBuf, (usize, bool)>,
    /// All places together.
    total: usize,
    /// The last folder asked about and its place: wanted keys come folder by folder.
    last: Option<(PathBuf, Option<PathBuf>)>,
}

impl NetLane {
    /// How many are under way or let through at `place`, and whether a copy is running there
    /// (asked of the queue once per place).
    fn place(&mut self, place: &Path) -> &mut (usize, bool) {
        self.places
            .entry(place.to_path_buf())
            .or_insert_with(|| (0, crate::op_queue::transfers_at(place)))
    }
}

impl MediaStore {
    /// The place on the network `path` is at, if it is: `\\server` for a share, the drive root or
    /// mount point for a volume found not to be a local disk. `None` for local disks, and for a
    /// volume not probed yet (a redraw follows once it is).
    fn network_place(&mut self, path: &Path) -> Option<PathBuf> {
        let dir = path.parent().unwrap_or(path);
        let volume = drive_root(dir);
        if !self.known_remote(dir) {
            return None;
        }
        Some(volume.unwrap_or_else(|| server_root(dir)))
    }

    /// What the loaders are reading on the network now, for the lane to count ([`NetLane`]).
    fn net_lane(&mut self) -> NetLane {
        let under_way: Vec<MediaKey> = [
            self.thumbs.in_flight(),
            self.videos.in_flight(),
            self.pdfs.in_flight(),
            self.icons.in_flight(),
        ]
        .concat();
        let mut lane = NetLane::default();
        for key in under_way.into_iter().filter(reads_a_file) {
            if let Some(place) = self.network_place(&key.path) {
                lane.place(&place).0 += 1;
                lane.total += 1;
                lane.running.insert(key);
            }
        }
        lane
    }

    /// Whether the network lane holds `key` back now (#1606, see [`NET_PER_PLACE`]): it is on the
    /// network, and it is one the lane never carries, or a copy is running there, or the place or
    /// all of them have a read under way already. One under way itself is let be. What is held
    /// for a turn or a copy is looked at again soon ([`NetworkTimers::waits`]).
    fn net_holds(&mut self, key: &MediaKey, lane: &mut NetLane) -> bool {
        if !reads_a_file(key) {
            return false;
        }
        // The wanted keys come folder by folder.
        let dir = key.path.parent().unwrap_or(&key.path);
        let cached = lane
            .last
            .as_ref()
            .filter(|(last, _)| last == dir)
            .map(|(_, place)| place.clone());
        let place = if let Some(place) = cached {
            place
        } else {
            let place = self.network_place(&key.path);
            lane.last = Some((dir.to_path_buf(), place.clone()));
            place
        };
        let Some(place) = place else {
            return false;
        };
        let ext = key
            .path
            .extension()
            .and_then(|ext| ext.to_str())
            .map_or_else(String::new, str::to_ascii_lowercase);
        if key.kind == MediaKind::SystemIcon || over_network_limit(&ext, key.size) {
            return true;
        }
        if lane.running.contains(key) {
            return false;
        }
        let (used, copying) = *lane.place(&place);
        if copying || used >= NET_PER_PLACE || lane.total >= NET_TOTAL {
            self.network.waits = true;
            return true;
        }
        lane.place(&place).0 += 1;
        lane.total += 1;
        false
    }

    /// Looks at the lane again after `wait` (once at a time of each sort): what it held back for a
    /// turn or a copy may go now. `soon`: a read just ended.
    fn net_recheck(&mut self, wait: Duration, soon: bool, cx: &mut Context<Self>) {
        let pending = if soon {
            &mut self.network.soon
        } else {
            &mut self.network.poll
        };
        if std::mem::replace(pending, true) {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |this, cx| {
                if soon {
                    this.network.soon = false;
                } else {
                    this.network.poll = false;
                }
                this.resend = true;
                this.open_frame(cx);
            });
        })
        .detach();
    }

    fn cache(&self, key: &MediaKey) -> &Decoded<MediaKey, Arc<RenderImage>> {
        match key.kind {
            MediaKind::WindowsIcon {
                source:
                    WindowsIconSource::FilePath
                    | WindowsIconSource::FolderPath
                    | WindowsIconSource::DrivePath
                    | WindowsIconSource::PlacePath,
                ..
            } => &self.windows_paths,
            MediaKind::WindowsIcon { .. } => &self.windows_types,
            MediaKind::FolderPreview => &self.folders,
            _ => &self.decoded,
        }
    }

    pub(crate) fn existing(cx: &App) -> Option<Entity<Self>> {
        cx.try_global::<GlobalMedia>()
            .map(|global| global.0.clone())
    }

    pub(crate) fn window_icons(
        &mut self,
        view: EntityId,
        keys: &[(MediaKey, Option<MediaKey>)],
        cx: &mut Context<Self>,
    ) -> Vec<Option<Arc<RenderImage>>> {
        let wanted = keys
            .iter()
            .flat_map(|(fallback, exact)| {
                std::iter::once(fallback.clone()).chain(exact.iter().cloned())
            })
            .collect();
        self.want(view, wanted, cx);
        keys.iter().map(|keys| self.window_icon(keys)).collect()
    }

    pub(crate) fn window_icon(
        &self,
        (fallback, exact): &(MediaKey, Option<MediaKey>),
    ) -> Option<Arc<RenderImage>> {
        exact
            .as_ref()
            .and_then(|key| self.get(key))
            .or_else(|| self.get(fallback))
    }

    /// Get the global media cache, creating it on first use.
    pub(crate) fn drives_changed(cx: &mut App) {
        if let Some(g) = cx.try_global::<GlobalMedia>() {
            g.0.clone().update(cx, |store, cx| {
                store.local_disk.clear();
                store.local_pending.clear();
                cx.notify();
            });
        }
    }
    pub(crate) fn global(services: &Services, cx: &mut App) -> Entity<Self> {
        if let Some(g) = cx.try_global::<GlobalMedia>() {
            return g.0.clone();
        }
        let services = services.clone();
        let store = cx.new(|cx| Self::new(services, cx));
        cx.set_global(GlobalMedia(store.clone()));
        store
    }

    #[expect(clippy::too_many_lines, reason = "one short loader per kind of media")]
    fn new(services: Services, cx: &mut Context<Self>) -> Self {
        let (tx, rx) = flume::unbounded::<MediaEvent>();
        let thumbs = {
            let fs = Arc::clone(&services.fs);
            let tx = tx.clone();
            Loader::new("thumbnail", 3, move |key: &MediaKey| {
                #[cfg(test)]
                THUMBNAIL_LOADS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let thumb = load_image_thumbnail(key, fs.as_ref());
                let _ = tx.send(MediaEvent::Loaded(key.clone(), thumb));
            })
        };
        let icon_generation = Arc::new(AtomicU64::new(0));
        let icons = {
            let epoch = Arc::clone(&icon_generation);
            let shell = Arc::clone(&services.shell);
            let fs = Arc::clone(&services.fs);
            let tx = tx.clone();
            Loader::cancellable("system-icon", 2, move |key: &MediaKey, cancel| {
                // Asked at the size it is drawn at (Windows then returns its hand-made small
                // frame), and brought down to exactly that: drawn from a bigger bitmap the GPU
                // samples every few source pixels and drops one-pixel lines.
                let generation = epoch.load(Ordering::Relaxed);
                let icon =
                    match key.kind {
                        MediaKind::FolderIcon
                        | MediaKind::WindowsIcon {
                            source: WindowsIconSource::FolderPath,
                            ..
                        } => {
                            let px = if key.px == 0 {
                                SYSTEM_ICON_SIZE
                            } else {
                                key.px
                            };
                            folder_icon(fs.as_ref(), shell.as_ref(), &key.path, px)
                        }
                        MediaKind::WindowsIcon { source, .. } => IconRead::loaded(
                            load_windows_icon(key, source, fs.as_ref(), shell.as_ref(), cancel),
                        ),
                        _ => IconRead::loaded(load_icon(key, fs.as_ref(), shell.as_ref())),
                    };
                let event = if cancel.load(Ordering::Acquire) {
                    MediaEvent::CancelledIcon(key.clone())
                } else {
                    MediaEvent::Icon(key.clone(), generation, icon)
                };
                let _ = tx.send(event);
            })
        };
        let clouds = {
            let shell = Arc::clone(&services.shell);
            let tx = tx.clone();
            Loader::new("cloud-thumbnail", 1, move |key: &MediaKey| {
                let thumb =
                    load_shell_thumbnail(key, |path, px| shell.onedrive_thumbnail(path, px));
                let _ = tx.send(match thumb {
                    Ok(Some(image)) => MediaEvent::Loaded(key.clone(), Some(image)),
                    _ => MediaEvent::CloudMiss(key.clone()),
                });
            })
        };
        let videos = {
            let shell = Arc::clone(&services.shell);
            let fs = Arc::clone(&services.fs);
            let tx = tx.clone();
            // Misses are per file version, shared across sizes. Keep only the newest misses.
            let failed = Mutex::new((HashSet::new(), VecDeque::new()));
            // One at a time: the host makes them one by one anyway.
            Loader::new("shell-thumbnail", 1, move |key: &MediaKey| {
                let mut thumb_key = key.thumb_key();
                thumb_key.px = 0;
                if failed.lock().0.contains(&thumb_key) {
                    let _ = tx.send(MediaEvent::Loaded(key.clone(), None));
                    return;
                }
                let thumb = if key.kind != MediaKind::FolderPreview
                    && is_ts_path(&key.path)
                    && !is_ts_stream(fs.as_ref(), &key.path, key.modified, key.size)
                {
                    // TypeScript, not a recording: Windows isn't asked.
                    None
                } else {
                    let Ok(made) = load_shell_thumbnail(key, |path, px| {
                        if key.kind == MediaKind::FolderPreview {
                            return shell.folder_thumbnail(path, px);
                        }
                        let native = shell.shell_thumbnail(path, px);
                        if matches!(native, Ok(Some(_))) {
                            return native;
                        }
                        if let Some(thumb) = presentation_thumbnail(fs.as_ref(), path, px) {
                            Ok(Some(thumb))
                        } else {
                            native
                        }
                    }) else {
                        let _ = tx.send(MediaEvent::Unavailable(key.clone()));
                        return;
                    };
                    made
                };
                if thumb.is_none() {
                    let (seen, order) = &mut *failed.lock();
                    if order.len() == 8192
                        && let Some(old) = order.pop_front()
                    {
                        seen.remove(&old);
                    }
                    seen.insert(thumb_key.clone());
                    order.push_back(thumb_key);
                }
                let _ = tx.send(MediaEvent::Loaded(key.clone(), thumb));
            })
        };
        let pdfs = {
            let shell = Arc::clone(&services.shell);
            let tx = tx.clone();
            // Rendered in the thumbnail host, like videos: a damaged file can stall or crash the
            // renderer, and the host is ended after a timeout. A failed or unsupported file
            // (encrypted, damaged) stays a type icon: the store remembers the `None`. A host that
            // can't be asked at all says nothing about the file, so nothing is remembered.
            Loader::new("pdf-thumbnail", 2, move |key: &MediaKey| {
                let Ok(thumb) = load_shell_thumbnail(key, |path, px| shell.pdf_thumbnail(path, px))
                else {
                    let _ = tx.send(MediaEvent::Unavailable(key.clone()));
                    return;
                };
                let _ = tx.send(MediaEvent::Loaded(key.clone(), thumb));
            })
        };
        let handler_probe = {
            let shell = Arc::clone(&services.shell);
            let tx = tx.clone();
            Loader::new("thumbnail-associations", 1, move |ext: &String| {
                let _ = tx.send(MediaEvent::ThumbnailHandler(
                    ext.clone(),
                    shell.has_thumbnail_handler(ext),
                ));
            })
        };
        thumb_cache().count_in_background();
        #[cfg(windows)]
        let bin_task = services.shell.supports_stock_warmup().then(|| {
            cx.spawn(async move |this, cx| {
                let mut delay = Duration::from_secs(1);
                loop {
                    cx.background_executor().timer(delay).await;
                    delay = Duration::from_secs(15);
                    let Ok(visible) = this.read_with(cx, |media, _| {
                        media.pins.wanted().iter().any(|key| {
                            matches!(
                                key.kind,
                                MediaKind::WindowsIcon {
                                    source: WindowsIconSource::RecycleBin,
                                    ..
                                }
                            )
                        })
                    }) else {
                        break;
                    };
                    if !visible {
                        continue;
                    }
                    let full = cx
                        .background_executor()
                        .spawn(async { crate::platform::sys::bin_has_items() })
                        .await;
                    if this
                        .update(cx, |media, cx| {
                            if media.bin_full != full {
                                media.bin_full = full;
                                cx.refresh_windows();
                            }
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })
        });
        if services.shell.supports_stock_warmup() {
            let shell = Arc::clone(&services.shell);
            let tx = tx.clone();
            let spawned = std::thread::Builder::new()
                .name("stock-icons-warmup".into())
                .spawn(move || {
                    warm_stock_icons(shell.as_ref());
                    let _ = tx.send(MediaEvent::StockWarmed);
                });
            if let Err(err) = spawned {
                log::warn!("stock icon warmup thread: {err}");
            }
        }
        let task = cx.spawn(async move |this, cx| {
            while let Ok(first) = rx.recv_async().await {
                let mut batch = vec![first];
                while let Ok(more) = rx.try_recv() {
                    batch.push(more);
                    if batch.len() >= 64 {
                        break;
                    }
                }
                if this
                    .update(cx, |this, cx| this.handle_batch(batch, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        // A closed window's views pin nothing anymore.
        let this = cx.weak_entity();
        let window_closed = cx.on_window_closed(move |cx, window| {
            let _ = this.update(cx, |this, cx| {
                this.hide_window(window, cx);
            });
        });
        Self {
            services,
            decoded: Decoded::new(CACHE_BUDGET),
            folders: Decoded::new(FOLDER_BUDGET),
            windows_types: Decoded::new(WINDOWS_TYPE_ICON_BUDGET),
            windows_paths: Decoded::new(WINDOWS_PATH_ICON_BUDGET),
            pins: Pins::default(),
            thumbs,
            icons,
            videos,
            clouds,
            cloud_wait: HashMap::new(),
            pdfs,
            handler_probe,
            thumbnail_handlers: HashMap::new(),
            folder_preview_changes: HashMap::new(),
            network: NetworkTimers::default(),
            decoded_in_frame: false,
            sync_decode_elapsed: Duration::ZERO,
            icon_generation,
            bin_full: false,
            #[cfg(windows)]
            _bin_task: bin_task,
            resend: false,
            local_disk: HashMap::new(),
            local_pending: HashSet::new(),
            tx,
            _task: task,
            _window_closed: window_closed,
        }
    }

    fn handle_batch(&mut self, batch: Vec<MediaEvent>, cx: &mut Context<Self>) {
        let mut notify = false;
        let mut loaded_any = false;
        for event in batch {
            if let MediaEvent::CloudMiss(key) = event {
                // A provider may populate the thumbnail cache asynchronously. Leave the key
                // acknowledged only after the delay, so repainting cannot cause a busy loop.
                if !self.pins.is_pinned(&key) {
                    self.clouds.acknowledge(&key);
                    self.cloud_wait.remove(&key);
                    continue;
                }
                let elapsed = self
                    .cloud_wait
                    .entry(key.clone())
                    .or_insert_with(std::time::Instant::now)
                    .elapsed();
                let retry = if elapsed >= Duration::from_secs(120) {
                    self.cloud_wait.remove(&key);
                    Duration::from_secs(600)
                } else {
                    (elapsed / 2).clamp(Duration::from_millis(400), Duration::from_secs(15))
                };
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(retry).await;
                    let _ = this.update(cx, |this, _| {
                        this.clouds.acknowledge(&key);
                        if this.pins.is_pinned(&key) {
                            this.apply_wanted();
                        } else {
                            this.cloud_wait.remove(&key);
                        }
                    });
                })
                .detach();
                continue;
            }
            match &event {
                MediaEvent::Loaded(..) | MediaEvent::Icon(..) => {
                    loaded_any = true;
                    notify = true;
                }
                MediaEvent::Unavailable(_) => {}
                _ => notify = true,
            }
            self.process_event(event, cx);
        }
        if loaded_any {
            self.evict(cx);
        }
        if notify {
            cx.notify();
        }
    }

    fn process_event(&mut self, event: MediaEvent, cx: &mut Context<Self>) {
        match event {
            MediaEvent::CloudMiss(_) => unreachable!("handled by handle_batch"),
            MediaEvent::Loaded(key, thumb) => {
                // A read over the network ended: the lane may let the next one through.
                if reads_a_file(&key) && self.network_place(&key.path).is_some() {
                    self.net_recheck(NET_SOON, true, cx);
                }
                // Tell the queue the result was taken (it's redone only if evicted and requested
                // again).
                match key.kind {
                    MediaKind::Thumbnail => self.thumbs.acknowledge(&key),
                    MediaKind::SystemIcon
                    | MediaKind::FolderIcon
                    | MediaKind::WindowsIcon { .. } => self.icons.acknowledge(&key),
                    MediaKind::CloudThumbnail => {
                        self.clouds.acknowledge(&key);
                        self.cloud_wait.remove(&key);
                    }
                    MediaKind::ShellThumbnail
                    | MediaKind::RegisteredThumbnail
                    | MediaKind::FolderPreview => self.videos.acknowledge(&key),
                    MediaKind::Pdf => self.pdfs.acknowledge(&key),
                }
                if !matches!(key.kind, MediaKind::WindowsIcon { .. }) || self.pins.is_pinned(&key) {
                    self.insert(key, thumb);
                }
            }
            MediaEvent::Unavailable(key) => {
                match key.kind {
                    MediaKind::Pdf => self.pdfs.acknowledge(&key),
                    _ => self.videos.acknowledge(&key),
                }
                // A changed set of visible items can retry. Avoid issuing the same requests on
                // every frame while the host is in its cooldown.
            }
            MediaEvent::Icon(key, generation, result) => {
                if generation != self.icon_generation.load(Ordering::Relaxed) {
                    self.icons.acknowledge(&key);
                    self.request_icon_refresh(cx);
                    return;
                }
                if matches!(result, IconRead::Unavailable) && self.has_image(&key) {
                    self.icons.acknowledge(&key);
                    return;
                }
                if !self.cache(&key).current(&key, generation)
                    && let Some(old) = self
                        .windows_paths
                        .remove(&key)
                        .or_else(|| self.windows_types.remove(&key))
                        .or_else(|| self.decoded.remove(&key))
                {
                    drop_image_later(old, cx);
                }
                self.process_event(MediaEvent::Loaded(key, result.image()), cx);
            }
            MediaEvent::CancelledIcon(key) => {
                self.icons.acknowledge(&key);
                if self.pins.is_pinned(&key) {
                    self.apply_wanted();
                }
            }
            MediaEvent::ThumbnailHandler(extension, present) => {
                self.handler_probe.acknowledge(&extension);
                if self.thumbnail_handlers.len() >= 2048 {
                    self.thumbnail_handlers.clear();
                }
                self.thumbnail_handlers.insert(extension, present);
                self.resend = true;
            }
            MediaEvent::LocalDisk(root, local) => {
                self.local_pending.remove(&root);
                self.local_disk.insert(root, local);
            }
            MediaEvent::StockWarmed => {}
        }
    }

    fn insert(&mut self, key: MediaKey, thumb: Option<Thumbnail>) {
        let image = thumb.and_then(to_render_image);
        if let (Some(img), MediaKind::WindowsIcon { source, .. }) = (&image, key.kind) {
            let stock = match source {
                WindowsIconSource::Folder => Some(StockIcon::Folder),
                WindowsIconSource::Drive => Some(StockIcon::Drive),
                WindowsIconSource::NetworkDrive => Some(StockIcon::NetworkDrive),
                WindowsIconSource::Home => Some(StockIcon::Home),
                WindowsIconSource::ThisPc => Some(StockIcon::ThisPc),
                WindowsIconSource::RecycleBin if key.size == 0 => Some(StockIcon::RecycleBin),
                _ => None,
            };
            if let Some(stock) = stock {
                STOCK_ICONS
                    .lock()
                    .entry((stock, key.px))
                    .or_insert_with(|| Arc::clone(img));
            }
        }
        self.insert_image(key, image);
    }

    fn insert_image(&mut self, key: MediaKey, image: Option<Arc<RenderImage>>) {
        let pixels = image.as_deref().map_or(0, image_bytes);
        // A copy made while one was already here (decoded in the frame while the loader made it
        // too) was never drawn: dropping it is enough.
        let cache = match key.kind {
            MediaKind::WindowsIcon {
                source:
                    WindowsIconSource::FilePath
                    | WindowsIconSource::FolderPath
                    | WindowsIconSource::DrivePath
                    | WindowsIconSource::PlacePath,
                ..
            } => &mut self.windows_paths,
            MediaKind::WindowsIcon { .. } => &mut self.windows_types,
            MediaKind::FolderPreview => &mut self.folders,
            _ => &mut self.decoded,
        };
        let generation = self.icon_generation.load(Ordering::Relaxed);
        drop(cache.insert_versioned(key, image, pixels, generation));
    }

    #[cfg(feature = "plugins")]
    pub(crate) fn cached_for_plugin(key: &MediaKey, cx: &App) -> PluginCache {
        let Some(global) = cx.try_global::<GlobalMedia>() else {
            return PluginCache::Miss;
        };
        let store = global.0.read(cx);
        if store.decoded.contains(key) {
            store
                .get(key)
                .map_or(PluginCache::Unavailable, PluginCache::Image)
        } else {
            PluginCache::Miss
        }
    }

    #[cfg(feature = "plugins")]
    pub(crate) fn remember_for_plugin(key: MediaKey, image: Arc<RenderImage>, cx: &mut App) {
        if let Some(store) = cx
            .try_global::<GlobalMedia>()
            .map(|global| global.0.clone())
        {
            store.update(cx, |store, cx| {
                if !store.decoded.contains(&key) {
                    store.insert_image(key, Some(image));
                    store.evict(cx);
                    cx.notify();
                }
            });
        }
    }

    /// Frees the least recently used decoded images over the budget, except the ones a view wants
    /// and the other-size pictures standing in for those still loading.
    pub(crate) fn trim_unpinned(cx: &mut App) {
        if let Some(store) = cx.try_global::<GlobalMedia>().map(|g| g.0.clone()) {
            store.update(cx, |store, cx| store.reduce(cx, true));
        }
        thumb_cache().release_memory();
    }
    fn evict(&mut self, cx: &mut App) {
        self.reduce(cx, false);
    }
    fn reduce(&mut self, cx: &mut App, pressure: bool) {
        if !pressure
            && !self.decoded.over_budget()
            && !self.folders.over_budget()
            && !self.windows_types.over_budget()
            && !self.windows_paths.over_budget()
        {
            return;
        }
        let stand_ins: HashSet<MediaKey> = self
            .pins
            .pinned()
            .filter(|key| !self.has_image(key))
            .filter_map(|key| self.stand_in(key))
            .collect();
        let pins = &self.pins;
        let icons = |key: &MediaKey| pins.is_pinned(key) || stand_ins.contains(key);
        let keep = |key: &MediaKey| pins.is_pinned(key) || stand_ins.contains(key);
        let images = if pressure {
            self.decoded.evict_to(0, keep)
        } else {
            self.decoded.evict(keep)
        };
        for image in images
            .into_iter()
            .chain(if pressure {
                self.folders.evict_to(0, keep)
            } else {
                self.folders.evict(keep)
            })
            .chain(if pressure {
                self.windows_types.evict_to(0, icons)
            } else {
                self.windows_types.evict(icons)
            })
            .chain(if pressure {
                self.windows_paths.evict_to(0, icons)
            } else {
                self.windows_paths.evict(icons)
            })
        {
            // Remove from every window's GPU atlas; dropping the reference alone leaves the
            // texture in video memory.
            drop_image_later(image, cx);
        }
    }

    /// Loaded thumbnails and icons (for the benchmark report).
    pub(crate) fn loaded_count(&self) -> usize {
        self.decoded.image_count()
            + self.folders.image_count()
            + self.windows_types.image_count()
            + self.windows_paths.image_count()
    }

    /// Loaded entries (tests).
    #[cfg(test)]
    pub(crate) fn loaded(&self) -> Vec<(PathBuf, MediaKind)> {
        let mut v: Vec<_> = self
            .decoded
            .iter()
            .chain(self.folders.iter())
            .chain(self.windows_types.iter())
            .chain(self.windows_paths.iter())
            .filter(|(_, img)| img.is_some())
            .map(|(k, _)| (k.path.clone(), k.kind))
            .collect();
        v.sort_by(|a, b| a.0.cmp(&b.0));
        v
    }

    /// Frees every decoded image and forgets what was wanted, like scrolling far away and back.
    /// Used when the last window closes, and by tests.
    pub(crate) fn drop_decoded(&mut self, cx: &mut App) {
        for image in self
            .decoded
            .drain()
            .into_iter()
            .chain(self.folders.drain())
            .chain(self.windows_types.drain())
            .chain(self.windows_paths.drain())
        {
            drop_image_later(image, cx);
        }
        self.icon_generation.fetch_add(1, Ordering::Relaxed);
        self.pins.clear();
        self.decoded_in_frame = false;
    }

    /// Decoded bytes held (tests).
    #[cfg(test)]
    pub(crate) const fn decoded_bytes(&self) -> usize {
        self.decoded.bytes() + self.folders.bytes()
    }

    /// With no window open: frees decoded images and the in-memory compressed thumbnails. The
    /// disk cache stays, so the next window gets its thumbnails back without decoding again.
    pub(crate) fn release_all(cx: &mut App) {
        if let Some(store) = cx.try_global::<GlobalMedia>().map(|g| g.0.clone()) {
            store.update(cx, |store, cx| store.drop_decoded(cx));
        }
        thumb_cache().release_memory();
    }

    pub(crate) fn grid_picture(
        &self,
        dir: &Path,
        entry: &Entry,
        px: u32,
        preview_folders: bool,
    ) -> Option<MediaKey> {
        let mut key = MediaKey::grid_picture(dir, entry, px, true)?;
        if key.kind == MediaKind::FolderPreview {
            key.modified = key
                .modified
                .max(self.folder_preview_changes.get(&key.path).copied());
            // A small grid never starts new extractions. Keep previously
            // visible covers through the large/medium transition, though.
            if !preview_folders && self.folders.image(&key).is_none() {
                return None;
            }
        } else if key.kind == MediaKind::RegisteredThumbnail
            && self.thumbnail_handlers.get(entry.extension()) == Some(&false)
        {
            return None;
        }
        Some(key)
    }

    /// Reuse the notification for an already watched directory to version its folder cover.
    pub(crate) fn folder_preview_changed(&mut self, path: &Path, cx: &mut Context<Self>) {
        if self.folder_preview_changes.len() >= 2048
            && !self.folder_preview_changes.contains_key(path)
        {
            self.folder_preview_changes.retain(|_, change| {
                change
                    .elapsed()
                    .is_ok_and(|age| age < Duration::from_mins(15))
            });
            if self.folder_preview_changes.len() >= 2048 {
                self.folder_preview_changes.clear();
            }
        }
        self.folder_preview_changes
            .insert(path.to_path_buf(), SystemTime::now());
        if self
            .pins
            .pinned()
            .any(|key| key.kind == MediaKind::FolderPreview && key.path == path)
        {
            cx.notify();
        }
    }

    pub(crate) fn has_image(&self, key: &MediaKey) -> bool {
        self.cache(key).image(key).is_some()
    }

    /// Loaded image (`None` if failed or not loaded yet).
    pub(crate) fn get(&self, key: &MediaKey) -> Option<Arc<RenderImage>> {
        self.cache(key).image(key).cloned()
    }

    /// Like [`Self::get`], but while a thumbnail isn't loaded at this size yet, the same file's
    /// thumbnail at the closest other size (after an icon size change the grid keeps its pictures
    /// instead of blinking to type icons).
    pub(crate) fn get_or_nearby(&self, key: &MediaKey) -> Option<Arc<RenderImage>> {
        self.get(key)
            .or_else(|| self.stand_in(key).and_then(|other| self.get(&other)))
    }

    /// Pin the actual decoded key, including a lower tier still on screen
    /// during a quality upgrade. Never ask the host for a missing zoom frame.
    pub(crate) fn loaded_key(&self, key: MediaKey) -> Option<MediaKey> {
        if self.has_image(&key) {
            Some(key)
        } else {
            self.stand_in(&key)
        }
    }

    /// For a picture not loaded at its own size: the key of the same file's picture at the closest
    /// other size that is loaded.
    fn stand_in(&self, key: &MediaKey) -> Option<MediaKey> {
        if !key.kind.is_picture() || key.kind == MediaKind::FolderPreview {
            return None;
        }
        let mut others = SOURCE_SIZES;
        others.sort_unstable_by_key(|&s| s.abs_diff(key.px));
        let mut probe = key.clone();
        others
            .into_iter()
            .filter(|&px| px != key.px)
            .find_map(|px| {
                probe.px = px;
                self.has_image(&probe).then(|| probe.clone())
            })
    }

    /// Whether this folder can get thumbnails and system icons. The first time a drive is seen this
    /// returns false, and a redraw follows once the background check finishes (drives are never
    /// probed on the UI thread).
    pub(crate) fn media_allowed(&mut self, dir: &Path) -> bool {
        let Some(root) = drive_root(dir) else {
            return false;
        };
        if let Some(&local) = self.local_disk.get(&root) {
            return local;
        }
        if self.local_pending.insert(root.clone()) {
            let shell = Arc::clone(&self.services.shell);
            let tx = self.tx.clone();
            let spawned = std::thread::Builder::new()
                .name("local-disk".into())
                .spawn(move || {
                    let local = shell.is_local_disk(&root);
                    let _ = tx.send(MediaEvent::LocalDisk(root, local));
                });
            if let Err(err) = spawned {
                log::error!("cannot spawn thread: {err}");
            }
        }
        false
    }

    /// Already probed and known to be a network location (thumbnails there load only with "Show
    /// thumbnails on network locations" on). Still-probing locations count as not remote (redraws
    /// when done).
    pub(crate) fn known_remote(&mut self, dir: &Path) -> bool {
        match drive_root(dir) {
            // Drive letter: probed and not local (mapped network drive)
            Some(root) => self.local_disk.get(&root) == Some(&false),
            // \\server\share is always remote
            None => matches!(
                dir.components().next(),
                Some(Component::Prefix(p))
                    if matches!(p.kind(), std::path::Prefix::UNC(..) | std::path::Prefix::VerbatimUNC(..))
            ),
        }
    }

    /// `view` (an explorer pane) starts drawing in `window`. What it asks for until the frame ends
    /// replaces what it wanted before, so asking for nothing lets its pictures go; views of this
    /// window that don't draw now (a tab switched away) stop holding theirs.
    pub(crate) fn drawing(&mut self, window: WindowId, view: EntityId, cx: &mut Context<Self>) {
        self.open_frame(cx);
        self.pins.drawing(window, view);
    }

    /// Items `view`'s main list needs now (in priority order); it may ask several times per frame
    /// (one list per group). Already cached ones are skipped; ones with a compressed copy in memory
    /// are decoded right away while that stays within a few milliseconds, so scrolling back shows
    /// them in the same frame.
    pub(crate) fn want(&mut self, view: EntityId, keys: Vec<MediaKey>, cx: &mut Context<Self>) {
        self.want_grid(view, keys, true, cx);
    }

    /// During rapid scrolling keep decoded images (including cache hits this frame), but
    /// withdraw work that would contact the Windows thumbnail host.
    pub(crate) fn want_grid(
        &mut self,
        view: EntityId,
        mut keys: Vec<MediaKey>,
        load_shell: bool,
        cx: &mut Context<Self>,
    ) {
        self.open_frame(cx);
        let start = Instant::now();
        for key in &keys {
            if self.sync_decode_elapsed + start.elapsed() > SYNC_DECODE {
                break;
            }
            if !key.kind.is_picture()
                || key.kind == MediaKind::FolderPreview
                || self.decoded.contains(key)
            {
                continue;
            }
            if let Some(thumb) = thumb_cache()
                .in_memory(&key.thumb_key())
                .and_then(|bytes| iris_core::thumb_cache::decode(&bytes))
            {
                self.insert(key.clone(), Some(thumb));
                self.decoded_in_frame = true;
            }
        }
        self.sync_decode_elapsed += start.elapsed();
        if !load_shell {
            keys.retain_mut(|key| {
                if !key.kind.uses_thumbnail_host() || self.cache(key).contains(key) {
                    return true;
                }
                if let Some(loaded) = self.stand_in(key) {
                    *key = loaded;
                    return true;
                }
                false
            });
        }
        self.pins.want(view, false, keys);
    }

    pub(crate) fn hide_window(&mut self, window: WindowId, cx: &mut Context<Self>) {
        if self.pins.forget_window(window) {
            self.apply_wanted();
            self.evict(cx);
        }
    }

    /// Items for `view`'s side column: queued after every main list and never cancel them.
    pub(crate) fn want_side(
        &mut self,
        view: EntityId,
        keys: Vec<MediaKey>,
        cx: &mut Context<Self>,
    ) {
        self.open_frame(cx);
        self.pins.want(view, true, keys);
    }

    /// Ends the frame once the update under way is done. Not now: this runs while a window draws,
    /// and `drop_image` skips the window being updated, so its GPU atlas would keep every freed
    /// thumbnail.
    fn open_frame(&mut self, cx: &mut Context<Self>) {
        if self.pins.frame_open() {
            return;
        }
        let this = cx.entity();
        cx.defer(move |cx| this.update(cx, Self::end_frame));
    }

    /// What the views asked for this frame takes effect: the loaders hear of it (only if it
    /// changed) and what no view holds anymore may be evicted.
    fn end_frame(&mut self, cx: &mut Context<Self>) {
        let changed = self.pins.end_frame();
        let resend = std::mem::take(&mut self.resend);
        let decoded = std::mem::take(&mut self.decoded_in_frame);
        self.sync_decode_elapsed = Duration::ZERO;
        if changed || resend {
            self.apply_wanted();
        }
        if changed || decoded {
            self.evict(cx);
        }
        // Held back for a turn on the network or a copy: looked at again.
        if std::mem::take(&mut self.network.waits) {
            self.net_recheck(NET_POLL, false, cx);
        }
    }

    /// Preserve visible images until the replacement is ready. Icon change notices
    /// have no path. Only requested icons are read again, including cached misses.
    pub(crate) fn reread_icons(cx: &mut App) {
        let Some(store) = Self::existing(cx) else {
            return;
        };
        store.update(cx, |s, cx| {
            s.icon_generation.fetch_add(1, Ordering::Relaxed);
            s.request_icon_refresh(cx);
        });
    }

    fn request_icon_refresh(&mut self, cx: &mut Context<Self>) {
        if !self.resend {
            self.resend = true;
            self.open_frame(cx);
        }
    }

    fn apply_wanted(&mut self) {
        let mut lane = self.net_lane();
        let keys = self.pins.wanted();
        let mut clouds = Vec::new();
        let (mut thumbs, mut icons, mut videos, mut pdfs) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let mut extensions = Vec::new();
        let mut seen = HashSet::new();
        let generation = self.icon_generation.load(Ordering::Relaxed);
        for key in &keys {
            let cached = match key.kind {
                MediaKind::SystemIcon
                | MediaKind::FolderIcon
                | MediaKind::WindowsIcon {
                    source:
                        WindowsIconSource::FilePath
                        | WindowsIconSource::FolderPath
                        | WindowsIconSource::PlacePath
                        | WindowsIconSource::DrivePath
                        | WindowsIconSource::Type,
                    ..
                } => self.cache(key).current(key, generation),
                _ => self.cache(key).contains(key),
            };
            if cached || self.net_holds(key, &mut lane) {
                continue;
            }
            if let MediaKind::WindowsIcon { source, .. } = key.kind
                && let Some(stock) = match source {
                    WindowsIconSource::Folder => Some(StockIcon::Folder),
                    WindowsIconSource::Drive => Some(StockIcon::Drive),
                    WindowsIconSource::NetworkDrive => Some(StockIcon::NetworkDrive),
                    WindowsIconSource::Home => Some(StockIcon::Home),
                    WindowsIconSource::ThisPc => Some(StockIcon::ThisPc),
                    WindowsIconSource::RecycleBin if key.size == 0 => Some(StockIcon::RecycleBin),
                    _ => None,
                }
                && let Some(img) = STOCK_ICONS.lock().get(&(stock, key.px)).cloned()
            {
                self.insert_image(key.clone(), Some(img));
                continue;
            }
            match key.kind {
                MediaKind::Thumbnail => thumbs.push(key.clone()),
                MediaKind::SystemIcon | MediaKind::FolderIcon | MediaKind::WindowsIcon { .. } => {
                    icons.push(key.clone());
                }
                MediaKind::CloudThumbnail => clouds.push(key.clone()),
                MediaKind::ShellThumbnail | MediaKind::FolderPreview => {
                    videos.push(key.clone());
                }
                MediaKind::RegisteredThumbnail => {
                    let Some(extension) = key.path.extension().and_then(|ext| ext.to_str()) else {
                        continue;
                    };
                    let extension = extension.to_ascii_lowercase();
                    match self.thumbnail_handlers.get(&extension) {
                        Some(true) => videos.push(key.clone()),
                        None if seen.insert(extension.clone()) => extensions.push(extension),
                        Some(false) | None => {}
                    }
                }
                MediaKind::Pdf => pdfs.push(key.clone()),
            }
        }
        self.thumbs.set_wanted(thumbs);
        self.icons.set_wanted(icons);
        self.videos.set_wanted(videos);
        self.clouds.set_wanted(clouds);
        self.pdfs.set_wanted(pdfs);
        self.handler_probe.set_wanted(extensions);
        // Wanted ones become the most recently used, the first (on screen) last: once no view
        // holds them, they are the last to go.
        for key in keys.iter().rev() {
            self.decoded.touch(key);
            self.folders.touch(key);
            self.windows_types.touch(key);
            self.windows_paths.touch(key);
        }
    }
}

/// Whether `path` ends in `.ts` (any case): a video only if its content says so.
fn is_ts_path(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("ts"))
}

/// Whether the `.ts` file at `path` (as listed: `modified`, `size`) is a recording, read and
/// remembered by [`sniffed_kind`] so the preview and Quick Look know it too. Background thread.
fn is_ts_stream(
    fs: &dyn iris_core::Fs,
    path: &Path,
    modified: Option<SystemTime>,
    size: u64,
) -> bool {
    let name = path
        .file_name()
        .map_or_default(|n| n.to_string_lossy().into_owned());
    let entry = Entry::new(name, iris_core::EntryKind::File, size, modified, 0);
    sniffed_kind(fs, path, &entry) == FileKind::Video
}

fn image_bytes(image: &RenderImage) -> usize {
    let size = image.size(0);
    (size.width.0 as usize) * (size.height.0 as usize) * 4
}

/// Frees `image` from every window's GPU atlas once the update under way is done. GPUI leaves out
/// the window it is updating, and nearly everything runs inside one (rendering, key and mouse
/// handlers), so dropping it right away kept that window's copy in video memory: the preview pane
/// kept every picture it had shown, about 7 MB each.
pub(crate) fn drop_image_later(image: Arc<RenderImage>, cx: &mut App) {
    cx.defer(move |cx| cx.drop_image(image, None));
}

#[cfg(test)]
mod dark_mono_tests {
    use super::{MenuIcon, is_dark_mono};
    use gpui::RenderImage;
    use std::sync::Arc;

    /// BGRA pixels from (b, g, r, a) tuples.
    fn px(list: &[[u8; 4]]) -> Vec<u8> {
        list.concat()
    }

    #[test]
    fn dark_gray_glyph_is_mono() {
        assert!(is_dark_mono(&px(&[
            [20, 20, 20, 255],
            [30, 30, 30, 255],
            [0, 0, 0, 0]
        ])));
    }

    #[test]
    fn colored_icon_is_not_mono() {
        assert!(!is_dark_mono(&px(&[
            [200, 120, 30, 255],
            [20, 20, 20, 255]
        ])));
        assert!(!is_dark_mono(&px(&[[30, 30, 90, 255]])));
    }

    #[test]
    fn gray_antialiased_edges_stay_mono() {
        assert!(is_dark_mono(&px(&[
            [10, 10, 10, 255],
            [60, 60, 60, 128],
            [90, 90, 90, 40],
            [0, 0, 0, 0],
        ])));
    }

    #[test]
    fn empty_or_transparent_is_not_mono() {
        assert!(!is_dark_mono(&[]));
        assert!(!is_dark_mono(&px(&[[0, 0, 0, 0], [5, 5, 5, 0]])));
    }

    #[test]
    fn light_gray_glyph_is_not_mono() {
        assert!(!is_dark_mono(&px(&[[220, 220, 220, 255]])));
    }

    #[test]
    fn twin_keeps_alpha_and_changes_color() {
        let buffer =
            image::RgbaImage::from_raw(2, 1, px(&[[10, 10, 10, 255], [0, 0, 0, 0]])).unwrap();
        let image = Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]));
        let icon = MenuIcon::new(image);
        let twin = icon.light_on_dark.as_ref().expect("dark glyph gets a twin");
        let bytes = twin.as_bytes(0).unwrap();
        assert_eq!([bytes[3], bytes[7]], [255, 0]);
        assert!(bytes[0] > 100);
        // The original is untouched.
        assert_eq!(icon.original().as_bytes(0).unwrap()[0], 10);
    }
}

#[cfg(test)]
mod icon_fit_tests {
    use super::{MediaKey, MediaKind, fit_icon, icon_request_px, icon_source_px};
    use iris_core::thumbs::Thumbnail;
    use std::path::PathBuf;

    /// `side` x `side`, opaque `ink` in the first `stripe` columns, transparent elsewhere.
    fn left_stripe(side: u32, stripe: u32, ink: [u8; 4]) -> Thumbnail {
        let mut rgba = Vec::new();
        for _ in 0..side {
            for x in 0..side {
                rgba.extend_from_slice(if x < stripe { &ink } else { &[0, 0, 0, 0] });
            }
        }
        Thumbnail {
            width: side,
            height: side,
            rgba,
        }
    }

    #[test]
    fn an_icon_at_its_size_is_untouched() {
        let icon = left_stripe(16, 1, [10, 120, 10, 255]);
        assert_eq!(fit_icon(icon.clone(), 16), Some(icon.clone()));
        assert_eq!(fit_icon(icon.clone(), 0), Some(icon.clone()));
        // Never enlarged.
        assert_eq!(fit_icon(icon.clone(), 64), Some(icon));
    }

    #[test]
    fn an_opaque_left_column_survives_the_shrink() {
        // Content touching the left edge: a stripe 4 px wide in 64 is one column in 16.
        let small = fit_icon(left_stripe(64, 4, [10, 120, 10, 255]), 16).unwrap();
        assert_eq!((small.width, small.height), (16, 16));
        for y in 0..16usize {
            let p = &small.rgba[y * 16 * 4..y * 16 * 4 + 4];
            assert!(p[3] >= 250, "row {y} left column faded: {p:?}");
            assert!(p[0].abs_diff(10) <= 12 && p[1].abs_diff(120) <= 12, "{p:?}");
        }
        // The right half stays empty.
        assert_eq!(small.rgba[15 * 4 + 3], 0);
    }

    #[test]
    fn transparent_pixels_do_not_darken_the_edge() {
        // White on the left half, transparent black on the right.
        let icon = left_stripe(64, 32, [255, 255, 255, 255]);
        let small = fit_icon(icon, 16).unwrap();
        for p in small.rgba.as_chunks::<4>().0 {
            if p[3] >= 128 {
                assert!(p[..3].iter().all(|&c| c >= 240), "dark fringe: {p:?}");
            }
        }
    }

    #[test]
    fn the_longest_side_is_fitted_and_the_ratio_kept() {
        let wide = Thumbnail {
            width: 64,
            height: 32,
            rgba: vec![255; 64 * 32 * 4],
        };
        let small = fit_icon(wide, 16).unwrap();
        assert_eq!((small.width, small.height), (16, 8));
        let broken = Thumbnail {
            width: 64,
            height: 64,
            rgba: vec![0; 10],
        };
        assert!(fit_icon(broken, 16).is_none());
    }

    #[test]
    fn icons_are_asked_at_the_physical_size_they_are_drawn() {
        assert_eq!(icon_source_px(16., 1.), 16);
        assert_eq!(icon_source_px(16., 1.25), 20);
        assert_eq!(icon_source_px(16., 1.5), 24);
        assert_eq!(icon_source_px(16., 2.), 32);
        // Tile icons are asked at their drawn size too, scale included (#748).
        assert_eq!(icon_source_px(48., 2.), 96);
        assert_eq!(icon_source_px(64., 1.5), 96);
        assert_eq!(icon_source_px(128., 1.), 128);
        assert_eq!(icon_source_px(160., 1.5), 240);
        // The largest frame is the limit; a scale below 1 doesn't shrink it.
        assert_eq!(icon_source_px(160., 2.), 256);
        assert_eq!(icon_source_px(16., 0.5), 16);
        assert_eq!(icon_request_px(0), 64);
        assert_eq!(icon_request_px(20), 20);
        assert_eq!(icon_request_px(96), 96);
        assert_eq!(icon_request_px(300), 256);
    }

    #[test]
    fn only_system_icon_keys_take_a_size() {
        let key = |kind| MediaKey {
            path: PathBuf::from(r"C:\a.exe"),
            modified: None,
            size: 1,
            kind,
            px: 0,
        };
        assert_eq!(key(MediaKind::SystemIcon).with_icon_px(20).px, 20);
        assert_eq!(key(MediaKind::Thumbnail).with_icon_px(20).px, 0);
        assert_ne!(
            key(MediaKind::SystemIcon).with_icon_px(16),
            key(MediaKind::SystemIcon).with_icon_px(20),
            "each size is its own picture"
        );
    }

    #[test]
    fn folder_covers_bypass_iris_compressed_and_disk_caches() {
        let mut key = MediaKey::windows_folder(128., 1.);
        key.kind = MediaKind::FolderPreview;
        key.path = PathBuf::from(r"C:\folder-cache-bypass\Photos");
        for color in [40, 90] {
            let fresh = left_stripe(16, 1, [color, 20, 10, 255]);
            let result = super::load_shell_thumbnail(&key, |path, px| {
                assert_eq!(path, key.path);
                assert_eq!(px, 128);
                Ok(Some(fresh.clone()))
            });
            assert_eq!(result.unwrap(), Some(fresh));
        }
        assert!(super::thumb_cache().in_memory(&key.thumb_key()).is_none());
    }

    #[test]
    fn grid_icon_buckets_reuse_sources_without_upscaling_below_the_cap() {
        let folder = |side| MediaKey::windows_folder(side, 1.).grid_icon();
        assert_eq!(folder(100.), folder(124.));
        assert_eq!(folder(48.), folder(256.));
        assert_eq!(folder(192.).px, 256);
        assert_eq!(MediaKey::windows_type("txt", 88., 1.5).grid_icon().px, 192);
        assert_eq!(MediaKey::windows_folder(192., 2.).grid_icon().px, 256);
    }

    #[test]
    fn windows_types_share_keys_and_keep_size_and_dpi_distinct() {
        let entry = iris_core::Entry::new("Notes.TXT", iris_core::EntryKind::File, 5, None, 0);
        let (first, exact) = MediaKey::windows_entry(
            &entry,
            || panic!("ordinary files only need the extension"),
            16.,
            1.25,
        );
        assert!(exact.is_none());
        assert_eq!(first, MediaKey::windows_type("txt", 16., 1.25));
        assert_ne!(first, MediaKey::windows_type("txt", 16., 1.5));
        assert_ne!(first, MediaKey::windows_type("txt", 20., 1.25));
    }

    #[test]
    fn offline_executables_use_their_type_without_building_a_path_key() {
        let offline = iris_core::Entry::new("app.exe", iris_core::EntryKind::File, 5, None, 0x1000);
        let (fallback, exact) = MediaKey::windows_entry(
            &offline,
            || panic!("offline files do not use a path key"),
            16.,
            1.,
        );
        assert_eq!(fallback, MediaKey::windows_type("exe", 16., 1.));
        assert!(exact.is_none());
        let available = iris_core::Entry::new("app.exe", iris_core::EntryKind::File, 5, None, 0);
        let path = PathBuf::from(r"C:\apps\app.exe");
        let (_, exact) = MediaKey::windows_entry(&available, || path.clone(), 16., 1.);
        assert_eq!(exact.unwrap().path, path);
    }

    #[test]
    fn url_shortcuts_and_cloud_thumbnails_select_expected_media_kinds() {
        let dir = std::path::Path::new(r"C:\Games");
        let url_entry =
            iris_core::Entry::new("SteamGame.url", iris_core::EntryKind::File, 128, None, 0);
        let (_, url_exact) =
            MediaKey::windows_entry(&url_entry, || dir.join("SteamGame.url"), 16., 1.);
        assert!(url_exact.is_some());
        assert_eq!(
            MediaKey::at(dir.join("SteamGame.url"), &url_entry, None).map(|k| k.kind),
            Some(MediaKind::SystemIcon)
        );

        let cloud_photo = iris_core::Entry::new(
            "vacation.jpg",
            iris_core::EntryKind::File,
            4096,
            None,
            0x40_0000,
        );
        assert_eq!(
            MediaKey::grid_picture(dir, &cloud_photo, 192, false).map(|k| k.kind),
            Some(MediaKind::CloudThumbnail)
        );
        let cloud_txt = iris_core::Entry::new(
            "notes.txt",
            iris_core::EntryKind::File,
            100,
            None,
            0x40_0000,
        );
        assert_eq!(MediaKey::grid_picture(dir, &cloud_txt, 192, false), None);

        let heic = iris_core::Entry::new("photo.heic", iris_core::EntryKind::File, 2048, None, 0);
        assert_eq!(
            MediaKey::grid_picture(dir, &heic, 192, false).map(|k| k.kind),
            Some(MediaKind::ShellThumbnail)
        );
    }
}

#[cfg(test)]
impl MediaStore {
    pub(crate) fn check_lazy_icon_refresh(cx: &mut App) {
        let store = Self::existing(cx).unwrap();
        for n in [100, 1000, 5000, 20000] {
            store.update(cx, |s, _| {
                for i in 0..n {
                    s.windows_paths.insert(
                        MediaKey::windows_icon(
                            PathBuf::from(format!(
                                r"C:\audit\sample_folder_with_files_2026\folder-{i}"
                            )),
                            WindowsIconSource::FolderPath,
                            24.,
                            1.,
                        ),
                        None,
                        0,
                    );
                }
                assert!(!s.windows_paths.over_budget());
            });
            let probe = MediaKey::windows_icon(
                PathBuf::from(r"C:\audit\sample_folder_with_files_2026\folder-0"),
                WindowsIconSource::FolderPath,
                24.,
                1.,
            );
            Self::reread_icons(cx);
            let s = store.read(cx);
            assert!(s.resend);
            assert!(s.windows_paths.contains(&probe));
            assert!(
                !s.windows_paths
                    .current(&probe, s.icon_generation.load(Ordering::Relaxed))
            );
        }
    }
}
