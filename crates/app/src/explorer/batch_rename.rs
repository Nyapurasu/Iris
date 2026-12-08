//! PowerRename-inspired batch rename dialog and transformation engine.
//!
//! Opens when the user selects multiple items and chooses "Batch rename" from the context menu or
//! clicks the toolbar Rename button. Supports plain-text and regular-expression find/replace,
//! capture groups (`$0`, `$1`..`$9`), case sensitivity, first vs. all matches, target scope
//! (filename + extension, filename only, extension only), text case formatting, and item
//! enumeration (`${}`, `${001}`, `${start=10}`). Executes via `FileOp::RenameMany` for single-step
//! undo.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use crate::settings::SettingsStore;
use gpui::{
    AnyElement, ClickEvent, Context, Entity, FocusHandle, Focusable as _, KeyDownEvent,
    MouseButton, ScrollStrategy, SharedString, Subscription, Task, UniformListScrollHandle, Window,
    anchored, deferred, div, point, prelude::*, px, svg, uniform_list,
};
use iris_core::filetype::{FileKind, file_kind};
use iris_core::regex::{CompiledRegex, RegexMatch, parse_regex};
use rust_i18n::t;
use serde::{Deserialize, Serialize};

use super::ops::OpFollowUp;
use super::{Explorer, kind_icon};
use crate::a11y::A11yExt as _;
use crate::assets::Icon;
use crate::components::dialog::{DialogNext, DialogPrev};
use crate::keynav::KeyStop as _;
use crate::scrollbar::ScrollbarDrag;
use crate::shell::FileOp;
use crate::text_input::{InputEvent, TextInput};
use crate::theme::{self, UiFont as _};

const MAX_SEQ_START: usize = 999_999_999;

/// High-level renaming workflow: search/replace within existing names or sequential rename
/// independent of original filename text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum BatchMode {
    #[default]
    Replace,
    Sequential,
}

/// Which timestamp feeds date/time tokens and prefix/suffix formatting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum DateSource {
    #[default]
    Modified,
    Created,
    Taken,
    Now,
}

/// Date/time format presets (all filename-safe on Windows).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum DateFormat {
    #[default]
    IsoDate,
    CompactDate,
    IsoDateTime,
    IsoExtended,
    CompactDateTime,
    IsoWeekDate,
    IsoOrdinalDate,
    YearMonth,
    TimeOnly,
}

impl DateFormat {
    const ALL: [Self; 9] = [
        Self::IsoDate,
        Self::CompactDate,
        Self::IsoDateTime,
        Self::IsoExtended,
        Self::CompactDateTime,
        Self::IsoWeekDate,
        Self::IsoOrdinalDate,
        Self::YearMonth,
        Self::TimeOnly,
    ];

    const fn id(self) -> &'static str {
        match self {
            Self::IsoDate => "br-df-iso",
            Self::CompactDate => "br-df-compact",
            Self::IsoDateTime => "br-df-isodt",
            Self::IsoExtended => "br-df-isoext",
            Self::CompactDateTime => "br-df-compactdt",
            Self::IsoWeekDate => "br-df-isoweek",
            Self::IsoOrdinalDate => "br-df-isoord",
            Self::YearMonth => "br-df-ym",
            Self::TimeOnly => "br-df-time",
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::IsoDate => "YYYY-MM-DD",
            Self::CompactDate => "YYYYMMDD",
            Self::IsoDateTime => "YYYY-MM-DD_HH-MM-SS",
            Self::IsoExtended => "YYYY-MM-DDTHH-MM-SS",
            Self::CompactDateTime => "YYYYMMDD_HHMMSS",
            Self::IsoWeekDate => "YYYY-Www-D",
            Self::IsoOrdinalDate => "YYYY-DDD",
            Self::YearMonth => "YYYY-MM",
            Self::TimeOnly => "HH-MM-SS",
        }
    }
}

/// Automatic date/time attachment position.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum DatePlacement {
    #[default]
    Off,
    Prefix,
    Suffix,
}

/// Separator used between sequential base name, date prefix/suffix, and counter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Separator {
    #[default]
    Underscore,
    Dash,
    Space,
    None,
}

impl Separator {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Underscore => "_",
            Self::Dash => "-",
            Self::Space => " ",
            Self::None => "",
        }
    }
}

/// Calendar date/time broken down in local time (filename-safe formatting).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct DateParts {
    pub(super) year: u16,
    pub(super) month: u8,
    pub(super) day: u8,
    pub(super) hour: u8,
    pub(super) minute: u8,
    pub(super) second: u8,
}

impl DateParts {
    fn from_system_time(time: SystemTime) -> Option<Self> {
        #[cfg(windows)]
        {
            use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
            use windows::Win32::System::Time::{
                FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime,
            };
            let ticks = iris_core::time::filetime_from_system_time(time)?;
            let ft = FILETIME {
                dwLowDateTime: ticks as u32,
                dwHighDateTime: (ticks >> 32) as u32,
            };
            let mut utc = SYSTEMTIME::default();
            let mut local = SYSTEMTIME::default();
            // SAFETY: pure conversion on valid stack structs.
            unsafe { FileTimeToSystemTime(&raw const ft, &raw mut utc) }.ok()?;
            // SAFETY: pure timezone conversion using OS timezone data.
            unsafe { SystemTimeToTzSpecificLocalTime(None, &raw const utc, &raw mut local) }
                .ok()?;
            Some(Self {
                year: local.wYear,
                month: u8::try_from(local.wMonth).ok()?,
                day: u8::try_from(local.wDay).ok()?,
                hour: u8::try_from(local.wHour).ok()?,
                minute: u8::try_from(local.wMinute).ok()?,
                second: u8::try_from(local.wSecond).ok()?,
            })
        }
        #[cfg(not(windows))]
        {
            let secs = time
                .duration_since(SystemTime::UNIX_EPOCH)
                .ok()?
                .as_secs()
                .cast_signed();
            let days = secs.div_euclid(86_400);
            let rem = secs.rem_euclid(86_400);
            let (y, m, d) = iris_core::time::civil_from_days(days);
            Some(Self {
                year: u16::try_from(y).ok()?,
                month: u8::try_from(m).ok()?,
                day: u8::try_from(d).ok()?,
                hour: u8::try_from(rem / 3600).ok()?,
                minute: u8::try_from((rem % 3600) / 60).ok()?,
                second: u8::try_from(rem % 60).ok()?,
            })
        }
    }

    fn parse_taken(raw: &str) -> Option<Self> {
        let mut parts = raw
            .split(|c: char| !c.is_ascii_digit())
            .filter(|s| !s.is_empty());
        let year: u16 = parts.next()?.parse().ok()?;
        let month: u8 = parts.next()?.parse().ok()?;
        let day: u8 = parts.next()?.parse().ok()?;
        let hour: u8 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        let minute: u8 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        let second: u8 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        (1..=12).contains(&month).then_some(Self {
            year,
            month,
            day: day.clamp(1, 31),
            hour: hour.min(23),
            minute: minute.min(59),
            second: second.min(59),
        })
    }

    fn format(self, fmt: DateFormat) -> String {
        let Self {
            year,
            month,
            day,
            hour,
            minute,
            second,
        } = self;
        match fmt {
            DateFormat::IsoDate => format!("{year:04}-{month:02}-{day:02}"),
            DateFormat::CompactDate => format!("{year:04}{month:02}{day:02}"),
            DateFormat::IsoDateTime => {
                format!("{year:04}-{month:02}-{day:02}_{hour:02}-{minute:02}-{second:02}")
            }
            DateFormat::IsoExtended => {
                format!("{year:04}-{month:02}-{day:02}T{hour:02}-{minute:02}-{second:02}")
            }
            DateFormat::CompactDateTime => {
                format!("{year:04}{month:02}{day:02}_{hour:02}{minute:02}{second:02}")
            }
            DateFormat::IsoWeekDate => {
                let (wy, wk, wd) = iris_core::format::iso_week_date(i32::from(year), month, day);
                format!("{wy:04}-W{wk:02}-{wd}")
            }
            DateFormat::IsoOrdinalDate => {
                let ord = iris_core::format::ordinal_day(i32::from(year), month, day);
                format!("{year:04}-{ord:03}")
            }
            DateFormat::YearMonth => format!("{year:04}-{month:02}"),
            DateFormat::TimeOnly => format!("{hour:02}-{minute:02}-{second:02}"),
        }
    }
}

/// Per-item date and photo EXIF metadata loaded asynchronously without blocking the UI.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct ItemMeta {
    pub(super) modified: Option<DateParts>,
    pub(super) created: Option<DateParts>,
    pub(super) taken: Option<DateParts>,
    pub(super) camera: Option<String>,
    pub(super) lens: Option<String>,
    pub(super) dimensions: Option<(u32, u32)>,
}

/// Which part of each filename the search/replace and text formatting apply to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum ApplyTarget {
    #[default]
    FilenameAndExt,
    FilenameOnly,
    ExtensionOnly,
}

/// Optional case transformation applied after search/replace.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum TextCase {
    #[default]
    Keep,
    Lower,
    Upper,
    Title,
    CapitalizeWords,
}

/// Options controlling how each item name is transformed.
#[expect(
    clippy::struct_excessive_bools,
    reason = "Independent PowerRename option checkboxes"
)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct BatchOptions {
    pub(super) mode: BatchMode,
    pub(super) search: String,
    pub(super) replace: String,
    pub(super) template: String,
    pub(super) prefix: String,
    pub(super) suffix: String,
    pub(super) seq_start: usize,
    pub(super) seq_padding: usize,
    pub(super) separator: Separator,
    pub(super) date_placement: DatePlacement,
    pub(super) date_source: DateSource,
    pub(super) date_format: DateFormat,
    #[serde(skip, default = "Option::default")]
    pub(super) now: Option<DateParts>,
    pub(super) use_regex: bool,
    pub(super) case_sensitive: bool,
    pub(super) match_all: bool,
    pub(super) enumerate: bool,
    pub(super) apply_to: ApplyTarget,
    pub(super) text_case: TextCase,
}

impl Default for BatchOptions {
    fn default() -> Self {
        Self {
            mode: BatchMode::Replace,
            search: String::new(),
            replace: String::new(),
            template: String::new(),
            prefix: String::new(),
            suffix: String::new(),
            seq_start: 1,
            seq_padding: 3,
            separator: Separator::Underscore,
            date_placement: DatePlacement::Off,
            date_source: DateSource::Modified,
            date_format: DateFormat::IsoDate,
            now: DateParts::from_system_time(SystemTime::now()),
            use_regex: false,
            case_sensitive: false,
            match_all: true,
            enumerate: false,
            apply_to: ApplyTarget::FilenameAndExt,
            text_case: TextCase::Keep,
        }
    }
}

/// One selected item participating in a batch rename.
#[derive(Clone, Debug)]
pub(super) struct BatchItem {
    /// Entry name in the view (may be a nested tree relative path).
    pub(super) entry_name: Arc<str>,
    /// Leaf filename shown in the preview.
    pub(super) original: String,
    /// Full path on disk.
    pub(super) path: PathBuf,
    pub(super) is_dir: bool,
    pub(super) kind: FileKind,
    pub(super) meta: ItemMeta,
    included: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum PreviewStatus {
    Skipped,
    Unchanged,
    Changed,
    Invalid(String),
    Duplicate,
    Occupied,
}

impl PreviewStatus {
    fn problem(&self) -> bool {
        matches!(self, Self::Invalid(_) | Self::Duplicate | Self::Occupied)
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum PreviewFilter {
    #[default]
    All,
    Changed,
    Problems,
}

impl PreviewFilter {
    fn includes(self, status: &PreviewStatus) -> bool {
        match self {
            Self::All => true,
            Self::Changed => *status == PreviewStatus::Changed,
            Self::Problems => status.problem(),
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct PreviewRow {
    pub(super) new_name: String,
    pub(super) status: PreviewStatus,
}

#[derive(Clone, Debug, Default)]
pub(super) struct BatchPlan {
    pub(super) rows: Vec<PreviewRow>,
    pub(super) regex_error: Option<String>,
    pub(super) changed_count: usize,
    pub(super) problem_count: usize,
}

type VisiblePreview = (
    PreviewFilter,
    std::rc::Rc<BatchPlan>,
    Arc<Vec<usize>>,
    usize,
);

/// Live state of the Batch Rename dialog on an [`Explorer`].
pub(crate) struct BatchRenameDialog {
    dir: PathBuf,
    items: Arc<Vec<BatchItem>>,
    /// Lowercased sibling leaf names per parent folder (for external collision checks).
    siblings: Arc<HashMap<PathBuf, HashSet<String>>>,
    search_input: Entity<TextInput>,
    replace_input: Entity<TextInput>,
    template_input: Entity<TextInput>,
    prefix_input: Entity<TextInput>,
    suffix_input: Entity<TextInput>,
    start_input: Entity<TextInput>,
    preset_name: Entity<TextInput>,
    surface: PanelMotion,
    presets: PanelMotion,
    preset_height: std::rc::Rc<std::cell::Cell<PresetHeight>>,
    preset_flip: std::rc::Rc<crate::motion::Flip<String>>,
    mode_slide: Option<PanelMotion>,
    mode_heights: std::rc::Rc<std::cell::Cell<[gpui::Pixels; 2]>>,
    preview_cue: crate::motion::Cue,
    valid_start: bool,
    options: BatchOptions,
    other_mode_target: ApplyTarget,
    preview_filter: PreviewFilter,
    /// Reuse name transformations across animation frames. Item edits and metadata arrivals invalidate it.
    preview_plan: Option<(BatchOptions, std::rc::Rc<BatchPlan>)>,
    rules_scroll: gpui::ScrollHandle,
    rules_scrollbar: ScrollbarDrag,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    scrollbar: ScrollbarDrag,
    pending: Option<(BatchOptions, Task<()>, CancelPreview)>,
    loaded: MetaNeed,
    visible: Option<VisiblePreview>,
    _subscriptions: Vec<Subscription>,
}

struct CancelPreview(Arc<std::sync::atomic::AtomicBool>);
impl Drop for CancelPreview {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

#[derive(Clone, Copy, Default)]
struct MetaNeed {
    dates: bool,
    photo: bool,
}

impl BatchOptions {
    fn metadata_needed(&self) -> MetaNeed {
        let template = match self.mode {
            BatchMode::Replace => &self.replace,
            BatchMode::Sequential => &self.template,
        };
        let mut date = self.date_placement != DatePlacement::Off
            || ["$YYYY", "$YY", "$MM", "$DD", "$hh", "$mm", "$ss"]
                .iter()
                .any(|code| template.contains(code));
        let mut photo = false;
        for part in template.split("${").skip(1) {
            if let Some((token, _)) = part.split_once('}') {
                match token.trim().to_ascii_lowercase().as_str() {
                    "date" => date = true,
                    "width" | "height" | "res" | "camera" | "lens" => photo = true,
                    _ => {}
                }
            }
        }
        MetaNeed {
            dates: date && self.date_source != DateSource::Now,
            photo: photo || (date && self.date_source == DateSource::Taken),
        }
    }
}
/// The drawer's natural height changes when saved templates fill or empty a row.
#[derive(Clone, Copy, Default)]
struct PresetHeight {
    target: gpui::Pixels,
    slide: Option<crate::motion::Slide<f32>>,
}

impl PresetHeight {
    fn at(self, now: std::time::Instant) -> gpui::Pixels {
        self.target + px(self.slide.map_or(0., |slide| slide.left(now)))
    }

    fn resize(self, target: gpui::Pixels, now: std::time::Instant) -> Self {
        let animate = self.target > px(0.) && crate::motion::enabled();
        Self {
            target,
            slide: animate.then(|| crate::motion::Slide {
                from: (self.at(now) - target).into(),
                started: now,
            }),
        }
    }
}

/// A short ease-in-out for large surfaces. Start the entrance on its first layout so
/// building an expensive rename preview cannot use up the opening animation.
#[derive(Default)]
struct PanelMotion {
    open: bool,
    from: f32,
    started: Option<std::time::Instant>,
}

impl PanelMotion {
    fn opening() -> Self {
        Self {
            open: true,
            ..Self::default()
        }
    }

    fn is_open(&self) -> bool {
        self.open
    }

    fn sample(&mut self, now: std::time::Instant) -> f32 {
        let to = f32::from(self.open);
        if self.from.total_cmp(&to).is_eq() || !crate::motion::enabled() {
            self.from = to;
            return to;
        }
        let duration = if self.open {
            std::time::Duration::from_millis(240)
        } else {
            crate::motion::EXIT
        };
        let t = crate::motion::progress(
            now.saturating_duration_since(*self.started.get_or_insert(now)),
            duration,
        );
        if t >= 1. {
            self.from = to;
            return to;
        }
        let eased = t * t * (3. - 2. * t);
        self.from + (to - self.from) * eased
    }

    fn set(&mut self, open: bool, now: std::time::Instant) {
        if self.open != open {
            self.from = self.sample(now);
            self.open = open;
            self.started = Some(now);
        }
    }
}

impl BatchRenameDialog {
    fn set_presets_open(&mut self, open: bool, now: std::time::Instant) {
        if open && !self.presets.is_open() && crate::motion::enabled() {
            self.preset_flip.start();
        }
        self.presets.set(open, now);
    }
}

// ───────────────────────── Transformation Logic ─────────────────────────

/// Splits a filename into `(stem, ext)` where `ext` does not include the leading dot.
/// Folders and leading-dot names without another dot keep the whole name as stem.
fn split_stem_ext(name: &str, is_dir: bool) -> (&str, Option<&str>) {
    if is_dir {
        return (name, None);
    }
    let Some(dot) = name.rfind('.') else {
        return (name, None);
    };
    if dot == 0 || dot + 1 >= name.len() {
        return (name, None);
    }
    (&name[..dot], Some(&name[dot + 1..]))
}

fn parse_counter_spec(spec: &str) -> Option<(usize, usize)> {
    if spec.is_empty() {
        return Some((1, 1));
    }
    if spec.chars().all(|c| c.is_ascii_digit()) {
        let start = spec.parse::<usize>().ok()?;
        return Some((start, spec.len().min(12)));
    }
    let mut start = 1usize;
    let mut width = 1usize;
    let mut matched = false;
    for part in spec.split(',') {
        let (k, v) = part.split_once('=')?;
        let val = v.trim().parse::<usize>().ok()?;
        match k.trim().to_ascii_lowercase().as_str() {
            "start" => {
                start = val;
                matched = true;
            }
            "padding" => {
                width = val.clamp(1, 12);
                matched = true;
            }
            _ => return None,
        }
    }
    matched.then_some((start, width))
}

fn expand_regex_replacement(template: &str, text: &str, m: &RegexMatch) -> String {
    let mut out = String::with_capacity(template.len());
    let mut chars = template.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '$' {
            out.push(c);
            continue;
        }
        match chars.peek().copied() {
            Some('$') => {
                chars.next();
                out.push('$');
            }
            Some('&') => {
                chars.next();
                out.push_str(&text[m.start..m.end]);
            }
            Some(d) if d.is_ascii_digit() => {
                chars.next();
                let group = (d as u8 - b'0') as usize;
                if let Some(Some((s, e))) = m.captures.get(group) {
                    out.push_str(&text[*s..*e]);
                }
            }
            _ => out.push('$'),
        }
    }
    out
}

fn replace_plain(
    input: &str,
    search: &str,
    replace: &str,
    case_sensitive: bool,
    match_all: bool,
) -> String {
    if search.is_empty() {
        return input.to_owned();
    }
    if case_sensitive {
        return if match_all {
            input.replace(search, replace)
        } else {
            input.replacen(search, replace, 1)
        };
    }
    let haystack: Vec<(usize, char)> = input.char_indices().collect();
    let needle: Vec<char> = search.chars().collect();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    let mut replaced = 0usize;
    while i < haystack.len() {
        if (match_all || replaced == 0)
            && i + needle.len() <= haystack.len()
            && needle
                .iter()
                .enumerate()
                .all(|(j, &nc)| haystack[i + j].1.to_lowercase().eq(nc.to_lowercase()))
        {
            out.push_str(replace);
            i += needle.len();
            replaced += 1;
        } else {
            out.push(haystack[i].1);
            i += 1;
        }
    }
    out
}

fn apply_case(text: &str, mode: TextCase) -> String {
    match mode {
        TextCase::Keep => text.to_owned(),
        TextCase::Lower => text.to_lowercase(),
        TextCase::Upper => text.to_uppercase(),
        TextCase::Title => {
            let mut chars = text.chars();
            let Some(first) = chars.next() else {
                return String::new();
            };
            let mut out = first.to_uppercase().to_string();
            out.push_str(&chars.as_str().to_lowercase());
            out
        }
        TextCase::CapitalizeWords => {
            let mut out = String::with_capacity(text.len());
            let mut start_word = true;
            for c in text.chars() {
                if c.is_alphanumeric() {
                    if start_word {
                        out.extend(c.to_uppercase());
                        start_word = false;
                    } else {
                        out.extend(c.to_lowercase());
                    }
                } else {
                    out.push(c);
                    start_word = true;
                }
            }
            out
        }
    }
}

fn sanitize_token_value(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() {
                '-'
            } else {
                c
            }
        })
        .collect();
    cleaned.trim().trim_matches('.').to_owned()
}

fn resolve_date(item: &BatchItem, options: &BatchOptions) -> Option<DateParts> {
    match options.date_source {
        DateSource::Modified => item.meta.modified.or(item.meta.created).or(options.now),
        DateSource::Created => item.meta.created.or(item.meta.modified).or(options.now),
        DateSource::Taken => item
            .meta
            .taken
            .or(item.meta.modified)
            .or(item.meta.created)
            .or(options.now),
        DateSource::Now => options.now,
    }
}

/// Expands `${...}` tokens (counters, `${date}`, `${name}`, `${camera}`, `${lens}`, `${width}`,
/// `${height}`, `${res}`) and PowerRename-style `$YYYY`/`$YY`/`$MM`/`$DD`/`$hh`/`$mm`/`$ss`
/// date variables. Returns `(expanded, used_counter, used_date)`.
fn expand_variables(
    template: &str,
    item: &BatchItem,
    index: usize,
    options: &BatchOptions,
) -> (String, bool, bool) {
    let date = resolve_date(item, options);
    let (stem, _) = split_stem_ext(&item.original, item.is_dir);
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    let mut used_counter = false;
    let mut used_date = false;
    while let Some(pos) = rest.find("${") {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + 2..];
        let Some(end) = after.find('}') else {
            out.push_str(&rest[pos..]);
            rest = "";
            break;
        };
        let spec = after[..end].trim();
        let lower = spec.to_ascii_lowercase();
        match lower.as_str() {
            "n" if options.mode == BatchMode::Sequential => {
                let value = options.seq_start.saturating_add(index);
                let width = options.seq_padding.clamp(1, 8);
                let _ = write!(out, "{value:0>width$}");
                used_counter = true;
            }
            "date" => {
                if let Some(d) = date {
                    out.push_str(&d.format(options.date_format));
                }
                used_date = true;
            }
            "name" => out.push_str(stem),
            "camera" => {
                if let Some(cam) = &item.meta.camera {
                    out.push_str(cam);
                }
            }
            "lens" => {
                if let Some(lens) = &item.meta.lens {
                    out.push_str(lens);
                }
            }
            "width" => {
                if let Some((w, _)) = item.meta.dimensions {
                    let _ = write!(out, "{w}");
                }
            }
            "height" => {
                if let Some((_, h)) = item.meta.dimensions {
                    let _ = write!(out, "{h}");
                }
            }
            "res" => {
                if let Some((w, h)) = item.meta.dimensions {
                    let _ = write!(out, "{w}x{h}");
                }
            }
            _ => {
                if let Some((start, width)) = parse_counter_spec(spec) {
                    let value = start.saturating_add(index);
                    let _ = write!(out, "{value:0>width$}");
                    used_counter = true;
                } else {
                    out.push_str(&rest[pos..=(pos + 2 + end)]);
                }
            }
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    let (final_out, used_short_date) = expand_date_codes(&out, date);
    (final_out, used_counter, used_date || used_short_date)
}

fn expand_date_codes(input: &str, date: Option<DateParts>) -> (String, bool) {
    let Some(d) = date.filter(|_| input.contains('$')) else {
        return (input.to_owned(), false);
    };
    let codes: [(&str, String); 7] = [
        ("$YYYY", format!("{:04}", d.year)),
        ("$YY", format!("{:02}", d.year % 100)),
        ("$MM", format!("{:02}", d.month)),
        ("$DD", format!("{:02}", d.day)),
        ("$hh", format!("{:02}", d.hour)),
        ("$mm", format!("{:02}", d.minute)),
        ("$ss", format!("{:02}", d.second)),
    ];
    let mut out = input.to_owned();
    let mut used = false;
    for (code, value) in codes {
        if out.contains(code) {
            out = out.replace(code, &value);
            used = true;
        }
    }
    (out, used)
}

fn attach_date(name: String, item: &BatchItem, options: &BatchOptions) -> String {
    if options.date_placement == DatePlacement::Off {
        return name;
    }
    let Some(date) = resolve_date(item, options) else {
        return name;
    };
    let stamp = date.format(options.date_format);
    let sep = options.separator.as_str();
    let (stem, ext) = split_stem_ext(&name, item.is_dir);
    let combined_stem = if stem.is_empty() {
        stamp
    } else {
        match options.date_placement {
            DatePlacement::Prefix => format!("{stamp}{sep}{stem}"),
            DatePlacement::Suffix => format!("{stem}{sep}{stamp}"),
            DatePlacement::Off => stem.to_owned(),
        }
    };
    match ext {
        Some(ext) => format!("{combined_stem}.{ext}"),
        None => combined_stem,
    }
}

fn load_item_meta(path: &Path, is_dir: bool, mut meta: ItemMeta, need: MetaNeed) -> ItemMeta {
    if need.dates
        && (meta.created.is_none() || meta.modified.is_none())
        && let Ok(md) = std::fs::metadata(path)
    {
        meta.created = meta
            .created
            .or_else(|| md.created().ok().and_then(DateParts::from_system_time));
        meta.modified = meta
            .modified
            .or_else(|| md.modified().ok().and_then(DateParts::from_system_time));
    }
    if !need.photo || is_dir || !is_photo_metadata_ext(path) {
        return meta;
    }
    if let Ok(reader) = image::ImageReader::open(path)
        && let Ok(guessed) = reader.with_guessed_format()
        && let Ok(mut decoder) = guessed.into_decoder()
    {
        use image::ImageDecoder as _;
        let (w, h) = decoder.dimensions();
        if w > 0 && h > 0 {
            meta.dimensions = Some((w, h));
        }
        if let Ok(Some(raw)) = decoder.exif_metadata()
            && let Some(info) = iris_core::exif::parse(&raw)
        {
            meta.taken = info.taken.as_deref().and_then(DateParts::parse_taken);
            meta.camera = info
                .camera
                .as_deref()
                .map(sanitize_token_value)
                .filter(|s| !s.is_empty());
            meta.lens = info
                .lens
                .as_deref()
                .map(sanitize_token_value)
                .filter(|s| !s.is_empty());
        }
    }
    meta
}

fn is_photo_metadata_ext(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            [
                "jpg", "jpeg", "png", "webp", "tif", "tiff", "gif", "bmp", "avif",
            ]
            .iter()
            .any(|known| ext.eq_ignore_ascii_case(known))
        })
}

fn transform_segment(
    segment: &str,
    item: &BatchItem,
    options: &BatchOptions,
    compiled: Option<&CompiledRegex>,
    index: usize,
) -> (String, bool, bool) {
    let (expanded_replace, used_counter, used_date) =
        expand_variables(&options.replace, item, index, options);
    let replaced = if options.search.is_empty() {
        segment.to_owned()
    } else if let Some(regex) = compiled {
        let matches = regex.find_all(segment, options.match_all);
        if matches.is_empty() {
            segment.to_owned()
        } else {
            let mut out = String::with_capacity(segment.len());
            let mut last = 0;
            for m in &matches {
                out.push_str(&segment[last..m.start]);
                out.push_str(&expand_regex_replacement(&expanded_replace, segment, m));
                last = m.end;
            }
            out.push_str(&segment[last..]);
            out
        }
    } else {
        replace_plain(
            segment,
            &options.search,
            &expanded_replace,
            options.case_sensitive,
            options.match_all,
        )
    };
    (
        apply_case(&replaced, options.text_case),
        used_counter,
        used_date,
    )
}

fn transform_sequential(item: &BatchItem, options: &BatchOptions, index: usize) -> String {
    let (mut base, used_counter, used_date) =
        expand_variables(&options.template, item, index, options);
    let width = options.seq_padding.clamp(1, 8);
    let num = options.seq_start.saturating_add(index);
    if !used_counter {
        let counter = format!("{num:0>width$}");
        let sep = options.separator.as_str();
        if base.is_empty() {
            base = counter;
        } else {
            let _ = write!(base, "{sep}{counter}");
        }
    }
    let formatted = apply_case(&base, options.text_case);
    let (stem, ext) = split_stem_ext(&item.original, item.is_dir);
    let assembled = match options.apply_to {
        ApplyTarget::FilenameAndExt => formatted,
        ApplyTarget::FilenameOnly => match ext {
            Some(ext) => format!("{formatted}.{ext}"),
            None => formatted,
        },
        ApplyTarget::ExtensionOnly => {
            if formatted.is_empty() {
                stem.to_owned()
            } else {
                format!("{stem}.{formatted}")
            }
        }
    };
    if used_date {
        assembled
    } else {
        attach_date(assembled, item, options)
    }
}

/// Computes the preview plan for all selected `items` under `options`, validating filenames and
/// checking collisions against both the batch itself and unselected `siblings`.
#[expect(
    clippy::expect_used,
    reason = "a locally owned false cancellation flag cannot cancel the plan"
)]
pub(super) fn build_plan(
    items: &[BatchItem],
    siblings: &HashMap<PathBuf, HashSet<String>>,
    options: &BatchOptions,
) -> BatchPlan {
    build_plan_until(
        items,
        siblings,
        options,
        &std::sync::atomic::AtomicBool::new(false),
    )
    .expect("uncancelled plan")
}

fn build_plan_until(
    items: &[BatchItem],
    siblings: &HashMap<PathBuf, HashSet<String>>,
    options: &BatchOptions,
    cancel: &std::sync::atomic::AtomicBool,
) -> Option<BatchPlan> {
    let compiled =
        if options.mode == BatchMode::Replace && options.use_regex && !options.search.is_empty() {
            match parse_regex(&options.search, options.case_sensitive) {
                Ok(re) => Some(re),
                Err(err) => {
                    let rows = items
                        .iter()
                        .map(|item| PreviewRow {
                            new_name: item.original.clone(),
                            status: if item.included {
                                PreviewStatus::Unchanged
                            } else {
                                PreviewStatus::Skipped
                            },
                        })
                        .collect();
                    return Some(BatchPlan {
                        rows,
                        regex_error: Some(err),
                        changed_count: 0,
                        problem_count: 0,
                    });
                }
            }
        } else {
            None
        };

    let mut index = 0;
    let raw_names = items
        .iter()
        .map(|item| {
            if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                return None;
            }
            if !item.included {
                return Some(item.original.clone());
            }
            let mut name = transform_item(item, options, compiled.as_ref(), index);
            if !options.prefix.is_empty() || !options.suffix.is_empty() {
                let (stem, ext) = split_stem_ext(&name, item.is_dir);
                let mut result = format!("{}{stem}{}", options.prefix, options.suffix);
                if let Some(ext) = ext {
                    result.push('.');
                    result.push_str(ext);
                }
                name = result;
            }
            index += 1;
            Some(name)
        })
        .collect::<Option<Vec<_>>>()?;
    Some(resolve_plan_rows(items, &raw_names, siblings))
}

fn transform_item(
    item: &BatchItem,
    options: &BatchOptions,
    compiled: Option<&CompiledRegex>,
    index: usize,
) -> String {
    if options.mode == BatchMode::Sequential {
        return transform_sequential(item, options, index);
    }
    let (mut new_name, used_counter, used_date) = match options.apply_to {
        ApplyTarget::FilenameAndExt => {
            transform_segment(&item.original, item, options, compiled, index)
        }
        ApplyTarget::FilenameOnly => {
            let (stem, ext) = split_stem_ext(&item.original, item.is_dir);
            let (new_stem, used_c, used_d) =
                transform_segment(stem, item, options, compiled, index);
            let full = match ext {
                Some(ext) => format!("{new_stem}.{ext}"),
                None => new_stem,
            };
            (full, used_c, used_d)
        }
        ApplyTarget::ExtensionOnly => {
            let (stem, ext) = split_stem_ext(&item.original, item.is_dir);
            match ext {
                Some(ext) => {
                    let (new_ext, used_c, used_d) =
                        transform_segment(ext, item, options, compiled, index);
                    let full = if new_ext.is_empty() {
                        stem.to_owned()
                    } else {
                        format!("{stem}.{new_ext}")
                    };
                    (full, used_c, used_d)
                }
                None => (item.original.clone(), false, false),
            }
        }
    };
    if !used_date {
        new_name = attach_date(new_name, item, options);
    }
    // If Enumerate is checked without a `${...}` token, append PowerRename-style ` (1)` to the stem.
    if options.enumerate && !used_counter {
        let (stem, ext) = split_stem_ext(&new_name, item.is_dir);
        new_name = match ext {
            Some(ext) => format!("{stem} ({}).{ext}", index + 1),
            None => format!("{stem} ({})", index + 1),
        };
    }
    new_name
}

fn resolve_plan_rows(
    items: &[BatchItem],
    raw_names: &[String],
    siblings: &HashMap<PathBuf, HashSet<String>>,
) -> BatchPlan {
    // Track target name frequency per parent directory (case-insensitive on Windows).
    let mut target_counts: HashMap<(PathBuf, String), usize> = HashMap::new();
    let mut source_keys: HashSet<(PathBuf, String)> = HashSet::new();
    for (item, new_name) in items.iter().zip(raw_names) {
        let parent = item.path.parent().map_or_default(Path::to_path_buf);
        source_keys.insert((parent.clone(), item.original.to_lowercase()));
        if new_name != &item.original {
            *target_counts
                .entry((parent, new_name.to_lowercase()))
                .or_default() += 1;
        }
    }

    let mut rows = Vec::with_capacity(items.len());
    let mut changed_count = 0usize;
    let mut problem_count = 0usize;
    for (item, new_name) in items.iter().zip(raw_names) {
        let status = if !item.included {
            PreviewStatus::Skipped
        } else if new_name == &item.original {
            PreviewStatus::Unchanged
        } else if let Err(err) = iris_core::path::validate_file_name(new_name) {
            problem_count += 1;
            PreviewStatus::Invalid(err.to_string())
        } else {
            let parent = item.path.parent().map_or_default(Path::to_path_buf);
            let key = new_name.to_lowercase();
            let dup_in_batch = target_counts
                .get(&(parent.clone(), key.clone()))
                .copied()
                .unwrap_or(0)
                > 1;
            // The shell may perform renames one by one. A path is occupied until it moves,
            // including paths that also appear in this batch. A change of case owns its path.
            let occupied = key != item.original.to_lowercase()
                && (source_keys.contains(&(parent.clone(), key.clone()))
                    || siblings.get(&parent).is_some_and(|set| set.contains(&key)));
            if occupied {
                problem_count += 1;
                PreviewStatus::Occupied
            } else if dup_in_batch {
                problem_count += 1;
                PreviewStatus::Duplicate
            } else {
                changed_count += 1;
                PreviewStatus::Changed
            }
        };
        rows.push(PreviewRow {
            new_name: new_name.clone(),
            status,
        });
    }

    BatchPlan {
        rows,
        regex_error: None,
        changed_count,
        problem_count,
    }
}

// ───────────────────────── Explorer Integration & UI ─────────────────────────

impl Explorer {
    /// The full editor is also reachable while typing a quick numbered rename with F2.
    pub(super) fn batch_rules_link(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.renaming.as_ref().filter(|r| r.batch.len() > 1)?;
        let label = t!("batch_rename.more_rules");
        Some(
            div()
                .flex()
                .flex_none()
                .px(theme::list_inset())
                .child(
                    div()
                        .id("br-open-rules")
                        .debug_selector(|| "br-open-rules".into())
                        .a11y(gpui::Role::Button, label.clone())
                        .cursor_pointer()
                        .p(theme::s_4())
                        .text_color(theme::signal())
                        .child(label.into_owned())
                        .on_mouse_down(MouseButton::Left, |_, window, cx| {
                            window.prevent_default();
                            cx.stop_propagation();
                        })
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                            let Some(rename) = this.renaming.take() else {
                                return;
                            };
                            let draft = rename.input.read(cx).text().to_owned();
                            let source = this.view().and_then(|entries| {
                                entries.iter().find(|e| e.name == rename.name).cloned()
                            });
                            let template = source.and_then(|entry| {
                                let original = entry
                                    .shown
                                    .as_deref()
                                    .unwrap_or_else(|| iris_core::tree::leaf(&entry.name));
                                (draft != original).then(|| {
                                    split_stem_ext(&draft, entry.is_dir_like()).0.to_owned()
                                })
                            });
                            this.selection.select_names(rename.batch);
                            this.open_batch_rename(window, cx);
                            if let (Some(dialog), Some(template)) =
                                (&mut this.batch_rename, template)
                            {
                                dialog.options.mode = BatchMode::Sequential;
                                std::mem::swap(
                                    &mut dialog.options.apply_to,
                                    &mut dialog.other_mode_target,
                                );
                                dialog
                                    .template_input
                                    .update(cx, |input, cx| input.set_text(template.clone(), cx));
                                dialog.options.template = template;
                                window.focus(&dialog.template_input.focus_handle(cx), cx);
                            }
                        })),
                )
                .into_any_element(),
        )
    }

    /// Opens the PowerRename-style batch rename dialog for the currently selected items.
    #[expect(
        clippy::too_many_lines,
        reason = "keeps initialization and its callbacks together"
    )]
    pub(super) fn open_batch_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.mode || self.selection.len() < 2 {
            return;
        }
        let Some(dir) = self.current_path().map(Path::to_path_buf) else {
            return;
        };
        let Some(view) = self.view() else { return };
        let items: Vec<BatchItem> = view
            .iter()
            .filter(|e| self.selection.contains(&e.name))
            .map(|e| BatchItem {
                entry_name: Arc::clone(&e.name),
                original: iris_core::tree::leaf(&e.name).to_owned(),
                path: dir.join(&*e.name),
                is_dir: e.is_dir_like(),
                kind: file_kind(e),
                included: true,
                meta: ItemMeta {
                    modified: e.modified.and_then(DateParts::from_system_time),
                    created: e.created.and_then(DateParts::from_system_time),
                    ..ItemMeta::default()
                },
            })
            .collect();
        if items.len() < 2 {
            return;
        }
        let mut siblings: HashMap<PathBuf, HashSet<String>> = HashMap::new();
        for entry in view.iter() {
            let full = dir.join(&*entry.name);
            let parent = full.parent().map_or_else(|| dir.clone(), Path::to_path_buf);
            siblings
                .entry(parent)
                .or_default()
                .insert(iris_core::tree::leaf(&entry.name).to_lowercase());
        }
        if self.is_filtering()
            && let Some(model) = &self.model
        {
            siblings
                .entry(dir.clone())
                .or_default()
                .extend(model.entries.iter().map(|entry| entry.name.to_lowercase()));
        }
        let search_input = cx.new(|cx| {
            TextInput::new(t!("batch_rename.search_placeholder").into_owned(), cx).key_stop()
        });
        let replace_input = cx.new(|cx| {
            TextInput::new(t!("batch_rename.replace_placeholder").into_owned(), cx).key_stop()
        });
        let template_input = cx.new(|cx| {
            TextInput::new(t!("batch_rename.template_placeholder").into_owned(), cx).key_stop()
        });
        let prefix_input = cx.new(|cx| TextInput::new("", cx).key_stop());
        let suffix_input = cx.new(|cx| TextInput::new("", cx).key_stop());
        let options = BatchOptions::default();
        let start_input = cx.new(|cx| {
            let mut input = TextInput::new("1", cx).key_stop();
            input.set_max_len(9);
            input.set_text(options.seq_start.to_string(), cx);
            input
        });
        let preset_name =
            cx.new(|cx| TextInput::new(t!("batch_rename.preset_name").into_owned(), cx).key_stop());
        let subscriptions = vec![
            cx.subscribe_in(
                &preset_name,
                window,
                |this, _, event: &InputEvent, w, cx| match event {
                    InputEvent::Changed => cx.notify(),
                    InputEvent::Confirm => this.save_batch_preset(cx),
                    InputEvent::Cancel => {
                        if let Some(dialog) = &mut this.batch_rename {
                            dialog.set_presets_open(false, cx.background_executor().now());
                            w.focus(&dialog.focus, cx);
                            cx.notify();
                        }
                    }
                },
            ),
            cx.subscribe_in(&search_input, window, Self::on_batch_input),
            cx.subscribe_in(&replace_input, window, Self::on_batch_input),
            cx.subscribe_in(&template_input, window, Self::on_batch_input),
            cx.subscribe_in(&prefix_input, window, Self::on_batch_input),
            cx.subscribe_in(&suffix_input, window, Self::on_batch_input),
            cx.subscribe_in(&start_input, window, Self::on_batch_input),
        ];
        window.focus(&search_input.read(cx).focus_handle(cx), cx);
        self.batch_rename_closing = None;
        self.batch_rename = Some(BatchRenameDialog {
            dir,
            items: Arc::new(items),
            siblings: Arc::new(siblings),
            search_input,
            replace_input,
            template_input,
            prefix_input,
            suffix_input,
            start_input,
            preset_name,
            surface: PanelMotion::opening(),
            presets: PanelMotion::default(),
            preset_height: std::rc::Rc::default(),
            preset_flip: std::rc::Rc::default(),
            mode_slide: None,
            mode_heights: std::rc::Rc::default(),
            preview_cue: crate::motion::Cue::default(),
            valid_start: true,
            options,
            other_mode_target: ApplyTarget::FilenameOnly,
            preview_filter: PreviewFilter::default(),
            preview_plan: None,
            rules_scroll: gpui::ScrollHandle::new(),
            rules_scrollbar: ScrollbarDrag::default(),
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            scrollbar: ScrollbarDrag::default(),
            pending: None,
            visible: None,
            loaded: MetaNeed::default(),
            _subscriptions: subscriptions,
        });
        cx.notify();
    }

    fn on_batch_input(
        &mut self,
        _: &Entity<TextInput>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Changed => {
                if let Some(dialog) = self.batch_rename.as_mut() {
                    dialog.options.prefix = dialog.prefix_input.read(cx).text().to_owned();
                    dialog.options.suffix = dialog.suffix_input.read(cx).text().to_owned();
                    dialog.options.search = dialog.search_input.read(cx).text().to_owned();
                    dialog.options.replace = dialog.replace_input.read(cx).text().to_owned();
                    dialog.options.template = dialog.template_input.read(cx).text().to_owned();
                    let start = dialog
                        .start_input
                        .read(cx)
                        .text()
                        .parse::<usize>()
                        .ok()
                        .filter(|n| *n <= MAX_SEQ_START);
                    dialog.valid_start = start.is_some();
                    if let Some(start) = start {
                        dialog.options.seq_start = start;
                    }
                    cx.notify();
                }
            }
            InputEvent::Cancel => self.close_batch_rename(window, cx),
            InputEvent::Confirm => self.apply_batch_rename(window, cx),
        }
    }

    fn insert_batch_token(
        &mut self,
        token: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dialog) = self.batch_rename.as_ref() else {
            return;
        };
        let target = match dialog.options.mode {
            BatchMode::Replace => dialog.replace_input.clone(),
            BatchMode::Sequential => dialog.template_input.clone(),
        };
        let focus = target.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        target.update(cx, |input, cx| input.insert_text(token, window, cx));
        if let Some(dialog) = self.batch_rename.as_mut() {
            dialog.options.replace = dialog.replace_input.read(cx).text().to_owned();
            dialog.options.template = dialog.template_input.read(cx).text().to_owned();
            cx.notify();
        }
    }

    fn save_batch_preset(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = &mut self.batch_rename else {
            return;
        };
        let name = dialog.preset_name.read(cx).text().trim().to_owned();
        if name.is_empty() || (dialog.options.mode == BatchMode::Sequential && !dialog.valid_start)
        {
            return;
        }
        dialog.preset_flip.moved();
        let mut options = dialog.options.clone();
        options.now = None;
        SettingsStore::global(cx).update(cx, |store, cx| {
            store.update(
                |settings| {
                    settings.batch_rename_templates.insert(name, options);
                },
                cx,
            );
        });
        cx.notify();
    }

    fn ask_delete_batch_preset(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = &self.batch_rename else {
            return;
        };
        if !dialog.presets.is_open() || self.confirm_dialog.is_open() {
            return;
        }
        let return_focus = dialog.preset_name.focus_handle(cx);
        self.ask(
            t!("batch_rename.delete_template", name = name).into_owned(),
            t!("batch_rename.confirm_delete_template").into_owned(),
            t!("menu.delete").into_owned(),
            true,
            super::confirm::ConfirmAction::DeleteBatchPreset {
                name: name.to_owned(),
                return_focus,
            },
            window,
            cx,
        );
    }

    pub(super) fn delete_batch_preset(
        &mut self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dialog) = &mut self.batch_rename else {
            return;
        };
        dialog.preset_flip.moved();
        SettingsStore::global(cx).update(cx, |store, cx| {
            store.update(
                |settings| {
                    settings.batch_rename_templates.remove(name);
                },
                cx,
            );
        });
        if dialog.preset_name.read(cx).text().trim() == name {
            dialog
                .preset_name
                .update(cx, |input, cx| input.set_text(String::new(), cx));
        }
        window.focus(&dialog.preset_name.focus_handle(cx), cx);
        cx.notify();
    }

    fn load_batch_preset(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = &mut self.batch_rename else {
            return;
        };
        let Some(mut options) = SettingsStore::global(cx)
            .read(cx)
            .settings
            .batch_rename_templates
            .get(name)
            .cloned()
        else {
            return;
        };
        options.now = dialog.options.now;
        for (input, text) in [
            (&dialog.search_input, options.search.as_str()),
            (&dialog.replace_input, options.replace.as_str()),
            (&dialog.template_input, options.template.as_str()),
            (&dialog.prefix_input, options.prefix.as_str()),
            (&dialog.suffix_input, options.suffix.as_str()),
            (&dialog.preset_name, name),
        ] {
            input.update(cx, |input, cx| input.set_text(text.to_owned(), cx));
        }
        dialog.start_input.update(cx, |input, cx| {
            input.set_text(options.seq_start.to_string(), cx);
        });
        dialog.valid_start = options.seq_start <= MAX_SEQ_START;
        dialog.other_mode_target = match options.mode {
            BatchMode::Sequential => ApplyTarget::FilenameAndExt,
            BatchMode::Replace => ApplyTarget::FilenameOnly,
        };
        dialog.options = options;
        dialog.set_presets_open(false, cx.background_executor().now());
        let field = if dialog.options.mode == BatchMode::Sequential {
            &dialog.template_input
        } else {
            &dialog.search_input
        };
        window.focus(&field.focus_handle(cx), cx);
        cx.notify();
    }

    #[expect(
        clippy::too_many_lines,
        reason = "keeps the layout and its interaction handlers together"
    )]
    fn render_batch_presets(
        dialog: &BatchRenameDialog,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let store = SettingsStore::global(cx);
        let presets = &store.read(cx).settings.batch_rename_templates;
        let name = dialog.preset_name.read(cx).text().trim();
        let exists = presets.contains_key(name);
        let invalid = name.is_empty()
            || (dialog.options.mode == BatchMode::Sequential && !dialog.valid_start);
        let names: Vec<_> = presets.keys().cloned().collect();
        dialog.preset_flip.frame();
        let save = if exists {
            t!("batch_rename.update_template")
        } else {
            t!("plugins.save")
        };
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(theme::s_4())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::s_8())
                    .child(
                        crate::components::field_frame(
                            dialog.preset_name.focus_handle(cx).is_focused(window),
                        )
                        .debug_selector(|| "br-preset-name".into())
                        .flex_1()
                        .min_w_0()
                        .map(|d| {
                            if dialog.presets.is_open() {
                                d.child(dialog.preset_name.clone())
                            } else {
                                d.child(dialog.preset_name.read(cx).text().to_owned())
                            }
                        }),
                    )
                    .child(
                        crate::components::Button::new("br-save-preset", save.into_owned())
                            .when(
                                dialog.presets.is_open(),
                                iris_ui::components::Button::key_stop,
                            )
                            .disabled(invalid)
                            .on_click(cx.listener(|this, _, _, cx| this.save_batch_preset(cx))),
                    ),
            )
            .when(!names.is_empty(), |d| {
                d.child(
                    div()
                        .id("br-preset-list")
                        .overflow_y_scroll()
                        .max_h(theme::scaled_px(80.))
                        .child(div().flex().flex_wrap().gap(theme::s_4()).children(
                            names.into_iter().enumerate().map(|(ix, name)| {
                                let load = name.clone();
                                let delete = name.clone();
                                let label =
                                    t!("batch_rename.delete_template", name = name.as_str())
                                        .into_owned();
                                let chip = div()
                                    .relative()
                                    .pt(theme::s_6())
                                    .pr(theme::s_6())
                                    .id(SharedString::from(name.clone()))
                                    .max_w_full()
                                    .flex()
                                    .items_center()
                                    .child(
                                        crate::components::Button::new(
                                            "br-load-preset",
                                            name.clone(),
                                        )
                                        .selector(format!("br-load-preset-{ix}"))
                                        .px(theme::s_16())
                                        .min_w_0()
                                        .flex_shrink(1.)
                                        .tooltip(crate::workspace::tooltip(name.clone()))
                                        .when(
                                            dialog.presets.is_open(),
                                            iris_ui::components::Button::key_stop,
                                        )
                                        .on_click(
                                            cx.listener(move |this, _, w, cx| {
                                                this.load_batch_preset(&load, w, cx);
                                            }),
                                        ),
                                    )
                                    .child(
                                        crate::components::IconButton::new(
                                            "br-delete-preset",
                                            Icon::Close,
                                            label.clone(),
                                        )
                                        .selector(format!("br-delete-preset-{ix}"))
                                        .size(crate::components::IconButtonSize::Small)
                                        .absolute()
                                        .right_0()
                                        .top_0()
                                        .rounded(theme::R_FULL)
                                        .border_1()
                                        .border_color(theme::line())
                                        .bg(theme::overlay())
                                        .when(
                                            dialog.presets.is_open(),
                                            iris_ui::components::IconButton::key_stop,
                                        )
                                        .tooltip(crate::workspace::tooltip(label))
                                        .on_click(cx.listener(move |this, _, w, cx| {
                                            cx.stop_propagation();
                                            this.ask_delete_batch_preset(&delete, w, cx);
                                        }))
                                        .into_div()
                                        .occlude(),
                                    );
                                dialog.preset_flip.row(name, chip.into_any_element())
                            }),
                        )),
                )
            })
            .into_any_element()
    }

    pub(super) fn close_batch_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(mut dialog) = self.batch_rename.take() {
            dialog.pending = None;
            dialog.surface.set(false, cx.background_executor().now());
            crate::motion::Leaving::start(self, dialog, |this| &mut this.batch_rename_closing, cx);
            window.focus(&self.list_focus, cx);
            cx.notify();
        }
    }

    fn apply_batch_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.batch_rename.as_ref() else {
            return;
        };
        if dialog.options.mode == BatchMode::Sequential && !dialog.valid_start {
            return;
        }
        let Some((_, plan)) = dialog
            .preview_plan
            .as_ref()
            .filter(|(opts, _)| opts == &dialog.options)
        else {
            return;
        };
        if plan.regex_error.is_some() || plan.problem_count > 0 || plan.changed_count == 0 {
            return;
        }
        let dir = dialog.dir.clone();
        let mut items = Vec::with_capacity(plan.changed_count);
        let mut select = Vec::with_capacity(plan.changed_count);
        for (item, row) in dialog.items.iter().zip(&plan.rows) {
            if row.status == PreviewStatus::Changed {
                let parent = iris_core::tree::parent(&item.entry_name);
                select.push(iris_core::tree::join(parent, &row.new_name));
                items.push((item.path.clone(), row.new_name.clone()));
            }
        }
        self.close_batch_rename(window, cx);
        self.selection.select_names(select.clone());
        let follow = OpFollowUp::for_rename_many(dir, select);
        self.run_op(FileOp::RenameMany { items }, follow, cx);
        cx.notify();
    }

    fn batch_preview_plan(
        dialog: &mut BatchRenameDialog,
        cx: &mut Context<Self>,
    ) -> std::rc::Rc<BatchPlan> {
        if dialog
            .pending
            .as_ref()
            .is_some_and(|(opts, _, _)| opts != &dialog.options)
        {
            dialog.pending = None;
        }
        if let Some((opts, plan)) = &dialog.preview_plan
            && opts == &dialog.options
        {
            return std::rc::Rc::clone(plan);
        }
        if dialog.pending.is_none() {
            let mut snapshot = Arc::clone(&dialog.items);
            let siblings = Arc::clone(&dialog.siblings);
            let opts = dialog.options.clone();
            let need = opts.metadata_needed();
            let missing = MetaNeed {
                dates: need.dates && !dialog.loaded.dates,
                photo: need.photo && !dialog.loaded.photo,
            };
            if !missing.photo && !missing.dates && snapshot.len() < 512 {
                let plan = std::rc::Rc::new(build_plan(&snapshot, &siblings, &opts));
                dialog.preview_plan = Some((opts, std::rc::Rc::clone(&plan)));
                return plan;
            }
            let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let guard = CancelPreview(Arc::clone(&stop));
            let request = Arc::clone(&stop);
            let task = cx.spawn(async move |view, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(60))
                    .await;
                let key = opts.clone();
                let result = cx
                    .background_executor()
                    .spawn(async move {
                        if missing.dates || missing.photo {
                            for item in Arc::make_mut(&mut snapshot) {
                                if stop.load(std::sync::atomic::Ordering::Relaxed) {
                                    return None;
                                }
                                item.meta = load_item_meta(
                                    &item.path,
                                    item.is_dir,
                                    std::mem::take(&mut item.meta),
                                    missing,
                                );
                            }
                        }
                        let plan = build_plan_until(&snapshot, &siblings, &opts, &stop)?;
                        Some((snapshot, plan))
                    })
                    .await;
                if let Some((snapshot, plan)) = result {
                    let _ = view.update(cx, |view, cx| {
                        if let Some(dialog) = &mut view.batch_rename
                            && dialog.options == key
                            && dialog
                                .pending
                                .as_ref()
                                .is_some_and(|(_, _, current)| Arc::ptr_eq(&current.0, &request))
                        {
                            dialog.items = snapshot;
                            dialog.loaded.dates |= missing.dates;
                            dialog.loaded.photo |= missing.photo;
                            dialog.preview_plan = Some((key, std::rc::Rc::new(plan)));
                            dialog.pending = None;
                            cx.notify();
                        }
                    });
                }
            });
            dialog.pending = Some((dialog.options.clone(), task, guard));
        }
        dialog
            .preview_plan
            .as_ref()
            .map_or_default(|(_, plan)| std::rc::Rc::clone(plan))
    }

    #[expect(
        clippy::too_many_lines,
        reason = "keeps the layout and its interaction handlers together"
    )]
    pub(super) fn render_batch_rename(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let closing = self.batch_rename.is_none();
        let dialog = match &mut self.batch_rename {
            Some(dialog) => dialog,
            None => &mut self.batch_rename_closing.as_mut()?.value,
        };
        let plan = if closing {
            dialog
                .preview_plan
                .as_ref()
                .map_or_default(|(_, plan)| std::rc::Rc::clone(plan))
        } else {
            Self::batch_preview_plan(dialog, cx)
        };
        let can_apply = dialog.pending.is_none()
            && plan.regex_error.is_none()
            && plan.problem_count == 0
            && plan.changed_count > 0
            && (dialog.options.mode != BatchMode::Sequential || dialog.valid_start);
        let viewport = window.viewport_size();
        let wide = viewport.width >= theme::scaled_px(1024.);
        let now = cx.background_executor().now();
        let sequential = dialog.options.mode == BatchMode::Sequential;
        let mode_slide = dialog.mode_slide.get_or_insert_with(|| PanelMotion {
            open: sequential,
            from: f32::from(sequential),
            started: None,
        });
        mode_slide.set(sequential, now);
        let mode_position = mode_slide.sample(now);
        if mode_position.total_cmp(&f32::from(sequential)).is_ne() {
            window.request_animation_frame();
        }
        let inputs = Self::render_mode_pages(dialog, &plan, mode_position, window, cx);
        let filters = Self::render_preview_filters(dialog, &plan, cx);
        let footer = Self::render_batch_footer(&plan, can_apply, cx);
        let preview = Self::render_batch_preview(dialog, plan, cx);
        let surface = dialog.surface.sample(now);
        let fraction = dialog.presets.sample(now);
        let moving = fraction
            .total_cmp(&f32::from(dialog.presets.is_open()))
            .is_ne();
        if moving || surface.total_cmp(&f32::from(!closing)).is_ne() {
            window.request_animation_frame();
        }
        let header = div()
            .flex_none()
            .flex()
            .flex_col()
            .child(Self::render_batch_header(
                dialog.items.len(),
                dialog.options.mode,
                mode_position,
                dialog.presets.is_open(),
                fraction,
                cx,
            ))
            .when(dialog.presets.is_open() || moving, |d| {
                let height = std::rc::Rc::clone(&dialog.preset_height);
                let layout = height.get();
                let measured = layout.at(now);
                if measured != layout.target {
                    window.request_animation_frame();
                }
                let content = Self::render_batch_presets(dialog, window, cx);
                let content = if dialog.presets.is_open() {
                    content
                } else {
                    crate::motion::inert(content)
                };
                d.child(
                    div()
                        .flex_none()
                        .flex()
                        .flex_col()
                        .overflow_hidden()
                        .when(
                            crate::motion::enabled() && (moving || layout.target > px(0.)),
                            |d| {
                                let full_height = if measured > px(0.) {
                                    measured
                                } else {
                                    theme::scaled_px(128.)
                                };
                                d.h(full_height * fraction).opacity(fraction)
                            },
                        )
                        .on_children_prepainted(move |bounds, window, cx| {
                            if let Some(child) = bounds.first()
                                && child.size.height != height.get().target
                            {
                                height.set(
                                    height
                                        .get()
                                        .resize(child.size.height, cx.background_executor().now()),
                                );
                                if crate::motion::enabled() {
                                    window.request_animation_frame();
                                }
                            }
                        })
                        .child(
                            div().flex_none().pt(theme::s_12()).child(
                                div()
                                    .relative()
                                    .top(theme::s_8() * (fraction - 1.))
                                    .p(theme::s_8())
                                    .rounded(theme::r_8())
                                    .border_1()
                                    .border_color(theme::line())
                                    .bg(theme::card())
                                    .child(content),
                            ),
                        ),
                )
            });
        let panel = div()
            .id("batch-rename-dialog")
            .debug_selector(|| "batch-rename-dialog".to_owned())
            .track_focus(&dialog.focus)
            .key_context("ArkeDialog")
            .a11y(gpui::Role::Dialog, t!("batch_rename.title"))
            .on_action(cx.listener(|this, _: &DialogNext, window, cx| {
                if let Some(dialog) = &this.batch_rename {
                    crate::keynav::next_within(&dialog.focus, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &DialogPrev, window, cx| {
                if let Some(dialog) = &this.batch_rename {
                    crate::keynav::prev_within(&dialog.focus, window, cx);
                }
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, w, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close_batch_rename(w, cx);
                }
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .w(theme::scaled_px(1216.).min(viewport.width - theme::s_32()))
            .h(theme::scaled_px(760.).min(viewport.height - theme::s_32()))
            .p(theme::s_20())
            .flex()
            .flex_col()
            .gap(theme::s_12())
            .rounded(theme::r_12())
            .bg(theme::overlay())
            .border_1()
            .border_color(theme::line_strong())
            .shadow(theme::elev_3())
            .ui_font()
            .text_size(theme::fs_13())
            .text_color(theme::text())
            .child(header)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .gap(theme::s_12())
                    .when(!wide, gpui::Styled::flex_col)
                    .child(
                        div()
                            .relative()
                            .min_h_0()
                            .flex_none()
                            .when(wide, |d| d.w(theme::scaled_px(460.)).h_full())
                            .when(!wide, |d| d.w_full().h(viewport.height * 0.40))
                            .child(Self::render_rule_groups(dialog, inputs, window, cx))
                            .child(crate::scrollbar::scrollbar(
                                dialog.rules_scroll.clone(),
                                std::rc::Rc::clone(&dialog.rules_scrollbar),
                            )),
                    )
                    .child(
                        div()
                            .debug_selector(|| "br-preview-pane".into())
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .gap(theme::s_8())
                            .child(filters)
                            .child(dialog.preview_cue.brighten(
                                div().flex().flex_col().flex_1().min_h_0().child(preview),
                                window,
                            )),
                    ),
            )
            .child(footer);
        let panel = panel
            .relative()
            .top(theme::scaled_px(20.) * (1. - surface))
            .opacity(surface);
        let veil = theme::veil();
        let overlay = div()
            .id("batch-rename-veil")
            .w(viewport.width)
            .h(viewport.height)
            .occlude()
            .bg(gpui::Rgba {
                a: veil.a * surface,
                ..veil
            })
            .flex()
            .items_center()
            .justify_center()
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, w, cx| this.close_batch_rename(w, cx)),
            )
            .child(panel);
        let overlay = if closing {
            crate::motion::inert(overlay)
        } else {
            overlay.into_any_element()
        };
        Some(
            deferred(anchored().position(point(px(0.), px(0.))).child(overlay))
                .with_priority(3)
                .into_any_element(),
        )
    }

    fn render_rule_groups(
        dialog: &BatchRenameDialog,
        inputs: AnyElement,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let group = |label: SharedString, content: AnyElement| {
            div()
                .flex_none()
                .flex()
                .flex_col()
                .gap(theme::s_6())
                .pb(theme::s_8())
                .border_b_1()
                .border_color(theme::line())
                .child(
                    div()
                        .font_weight(theme::FW_STRONG)
                        .text_size(theme::fs_12())
                        .child(label),
                )
                .child(content)
        };
        let affixes = div()
            .flex()
            .gap(theme::s_8())
            .child(Self::batch_field(
                "br-prefix",
                t!("batch_rename.prefix").into_owned().into(),
                dialog.prefix_input.clone(),
                dialog.prefix_input.focus_handle(cx).is_focused(window),
            ))
            .child(Self::batch_field(
                "br-suffix",
                t!("batch_rename.suffix").into_owned().into(),
                dialog.suffix_input.clone(),
                dialog.suffix_input.focus_handle(cx).is_focused(window),
            ));
        div()
            .id("batch-rename-rules")
            .debug_selector(|| "batch-rename-rules".into())
            .size_full()
            .track_scroll(&dialog.rules_scroll)
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(theme::s_8())
                    .pr(theme::s_12())
                    .child(inputs)
                    .child(group(
                        t!("batch_rename.scope_case").into_owned().into(),
                        Self::render_batch_segments(&dialog.options, cx),
                    ))
                    .child(affixes)
                    .child(group(
                        t!("batch_rename.insert_var").into_owned().into(),
                        Self::render_batch_token_bar(dialog.options.mode, cx),
                    ))
                    .child(group(
                        t!("batch_rename.add_date").into_owned().into(),
                        Self::render_batch_date_bar(&dialog.options, cx),
                    )),
            )
            .into_any_element()
    }

    #[expect(
        clippy::too_many_lines,
        reason = "keeps the layout and its interaction handlers together"
    )]
    fn render_batch_header(
        count: usize,
        mode: BatchMode,
        mode_position: f32,
        presets_open: bool,
        fraction: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mode_btn = |id: &'static str, target: BatchMode, label: String| {
            let active = mode == target;
            div()
                .id(id)
                .debug_selector(move || id.to_owned())
                .h(theme::h_ctl_xs())
                .px(theme::s_8())
                .rounded(crate::components::segment_radius())
                .flex()
                .items_center()
                .justify_center()
                .key_stop()
                .cursor_pointer()
                .text_size(theme::fs_12())
                .text_color(if active {
                    theme::text()
                } else {
                    theme::text_muted()
                })
                .when(!active, |d| {
                    d.interaction_ink(crate::components::button_ink(
                        theme::wash(),
                        theme::wash_strong(),
                        None,
                    ))
                })
                .a11y_button(label.clone())
                .aria_toggled(if active {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .child(label)
                .on_click(cx.listener(move |this, _: &ClickEvent, w, cx| {
                    if let Some(dialog) = this.batch_rename.as_mut() {
                        if dialog.options.mode != target {
                            dialog.options.mode = target;
                            std::mem::swap(
                                &mut dialog.options.apply_to,
                                &mut dialog.other_mode_target,
                            );
                        }
                        let focus = match target {
                            BatchMode::Replace => dialog.search_input.read(cx).focus_handle(cx),
                            BatchMode::Sequential => {
                                dialog.template_input.read(cx).focus_handle(cx)
                            }
                        };
                        w.focus(&focus, cx);
                        cx.notify();
                    }
                }))
        };
        div()
            .flex()
            .items_center()
            .gap(theme::s_8())
            .child(
                svg()
                    .path(Icon::Rename.path())
                    .size(theme::icon())
                    .text_color(theme::signal()),
            )
            .child(
                div()
                    .text_size(theme::fs_15())
                    .font_weight(theme::FW_STRONG)
                    .child(t!("batch_rename.title").into_owned()),
            )
            .child(
                div()
                    .px(theme::s_8())
                    .py(theme::s_2())
                    .rounded(theme::r_4())
                    .bg(theme::wash())
                    .text_size(theme::fs_12())
                    .text_color(theme::text_muted())
                    .child(
                        t!("sel.count", count = iris_core::format::format_count(count))
                            .into_owned(),
                    ),
            )
            .child(div().flex_1())
            .child(
                crate::components::Button::new(
                    "br-presets",
                    t!("batch_rename.presets").into_owned(),
                )
                .key_stop()
                .on_click(cx.listener(|this, _, window, cx| {
                    if let Some(dialog) = &mut this.batch_rename {
                        dialog.set_presets_open(
                            !dialog.presets.is_open(),
                            cx.background_executor().now(),
                        );
                        if dialog.presets.is_open() {
                            window.focus(&dialog.preset_name.focus_handle(cx), cx);
                        }
                        cx.notify();
                    }
                }))
                .into_div()
                .aria_expanded(presets_open)
                .relative()
                .px(theme::s_24())
                .child(
                    svg()
                        .absolute()
                        .right(theme::s_6())
                        .path(Icon::ChevronRight.path())
                        .flex_none()
                        .size(theme::icon_sm())
                        .with_transformation(gpui::Transformation::rotate(gpui::radians(
                            std::f32::consts::FRAC_PI_2 * fraction,
                        ))),
                ),
            )
            .child(
                div()
                    .p(theme::s_2())
                    .rounded(theme::r_8())
                    .bg(theme::segment_track())
                    .child(
                        div()
                            .relative()
                            .grid()
                            .grid_cols(2)
                            .items_center()
                            .child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .h_full()
                                    .w(gpui::relative(0.5))
                                    .left(gpui::relative(mode_position * 0.5))
                                    .rounded(crate::components::segment_radius())
                                    .bg(theme::segment_thumb())
                                    .shadow(theme::elev_thumb())
                                    .debug_selector(|| "br-mode-indicator".into()),
                            )
                            .child(mode_btn(
                                "br-mode-replace",
                                BatchMode::Replace,
                                t!("batch_rename.mode_replace").into_owned(),
                            ))
                            .child(mode_btn(
                                "br-mode-seq",
                                BatchMode::Sequential,
                                t!("batch_rename.mode_sequential").into_owned(),
                            )),
                    ),
            )
            .child(
                crate::components::IconButton::new(
                    "batch-rename-close",
                    Icon::Close,
                    t!("confirm.cancel"),
                )
                .size(crate::components::IconButtonSize::Compact)
                .quiet()
                .on_click(cx.listener(|this, _: &ClickEvent, w, cx| {
                    this.close_batch_rename(w, cx);
                })),
            )
            .into_any_element()
    }

    fn batch_field(
        id: &'static str,
        label: SharedString,
        input: impl IntoElement,
        focused: bool,
    ) -> gpui::Div {
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(theme::s_4())
            .child(
                div()
                    .text_size(theme::fs_12())
                    .text_color(theme::text_muted())
                    .child(label),
            )
            .child(
                crate::components::field_frame(focused)
                    .debug_selector(move || id.into())
                    .w_full()
                    .child(input),
            )
    }

    // Use text while a field slides out so only the current page owns input and Tab stops.
    fn mode_field(
        input: &Entity<TextInput>,
        live: bool,
        placeholder: &str,
        cx: &Context<Self>,
    ) -> AnyElement {
        if live {
            return input.clone().into_any_element();
        }
        let value = input.read(cx).text();
        div()
            .truncate()
            .child(if value.is_empty() { placeholder } else { value }.to_owned())
            .when(value.is_empty(), |d| d.text_color(theme::text_muted()))
            .into_any_element()
    }

    fn render_mode_pages(
        dialog: &BatchRenameDialog,
        plan: &BatchPlan,
        position: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let sequential = dialog.options.mode == BatchMode::Sequential;
        let moving = position.total_cmp(&f32::from(sequential)).is_ne();
        let heights = std::rc::Rc::clone(&dialog.mode_heights);
        let [replace_h, seq_h] = heights.get();
        let height = if replace_h == px(0.) || seq_h == px(0.) {
            replace_h.max(seq_h)
        } else {
            replace_h + (seq_h - replace_h) * position
        };
        let mut track = div()
            .relative()
            .flex()
            .items_start()
            .overflow_hidden()
            .when(moving && height > px(0.), |d| d.h(height));
        for seq in [false, true] {
            let live = seq == sequential;
            if !moving && !live {
                continue;
            }
            let content = if seq {
                Self::render_sequential_inputs(dialog, live, window, cx)
            } else {
                div()
                    .flex()
                    .flex_col()
                    .gap(theme::s_8())
                    .child(Self::render_replace_inputs(dialog, plan, live, window, cx))
                    .child(Self::render_batch_flags(&dialog.options, live, cx))
                    .into_any_element()
            };
            let sizes = std::rc::Rc::clone(&heights);
            let page = div()
                .relative()
                .w_full()
                .min_w_0()
                .flex_none()
                .debug_selector(move || {
                    if seq {
                        "br-page-seq".into()
                    } else {
                        "br-page-replace".into()
                    }
                })
                .when(moving, |d| d.left(gpui::relative(-position)))
                .on_children_prepainted(move |bounds, window, _| {
                    if let Some(child) = bounds.first() {
                        let mut values = sizes.get();
                        let slot = &mut values[usize::from(seq)];
                        if *slot != child.size.height {
                            *slot = child.size.height;
                            sizes.set(values);
                            if moving {
                                window.request_animation_frame();
                            }
                        }
                    }
                })
                .id(if seq {
                    "br-seq-page"
                } else {
                    "br-replace-page"
                })
                .when(!live, |d| d.a11y_node(gpui::accesskit::Node::set_hidden))
                .child(if live {
                    content
                } else {
                    crate::motion::inert(content)
                });
            track = track.child(page);
        }
        track.into_any_element()
    }

    fn render_replace_inputs(
        dialog: &BatchRenameDialog,
        plan: &BatchPlan,
        live: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let search_focused = dialog.search_input.focus_handle(cx).is_focused(window);
        let replace_focused = dialog.replace_input.focus_handle(cx).is_focused(window);
        div()
            .flex()
            .flex_col()
            .gap(theme::s_6())
            .child(
                div()
                    .flex()
                    .gap(theme::s_12())
                    .child(Self::batch_field(
                        "br-search-input",
                        t!("batch_rename.search").into_owned().into(),
                        Self::mode_field(
                            &dialog.search_input,
                            live,
                            &t!("batch_rename.search_placeholder"),
                            cx,
                        ),
                        search_focused,
                    ))
                    .child(Self::batch_field(
                        "br-replace-input",
                        t!("batch_rename.replace").into_owned().into(),
                        Self::mode_field(
                            &dialog.replace_input,
                            live,
                            &t!("batch_rename.replace_placeholder"),
                            cx,
                        ),
                        replace_focused,
                    )),
            )
            .when_some(plan.regex_error.as_ref(), |d, err| {
                d.child(
                    div()
                        .text_size(theme::fs_12())
                        .text_color(theme::danger())
                        .child(t!("batch_rename.invalid_regex", error = err).into_owned()),
                )
            })
            .into_any_element()
    }

    fn render_sequential_inputs(
        dialog: &BatchRenameDialog,
        live: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let focused = dialog.template_input.focus_handle(cx).is_focused(window);
        div()
            .flex()
            .flex_col()
            .gap(theme::s_8())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(theme::s_4())
                    .child(
                        div()
                            .text_size(theme::fs_12())
                            .text_color(theme::text_muted())
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(t!("batch_rename.template").into_owned())
                            .child(
                                crate::components::Button::new(
                                    "br-insert-sequence",
                                    t!("batch_rename.insert_number").into_owned(),
                                )
                                .when(live, iris_ui::components::Button::key_stop)
                                .on_click(cx.listener(
                                    |this, _, w, cx| this.insert_batch_token("${n}", w, cx),
                                )),
                            ),
                    )
                    .child(
                        crate::components::field_frame(focused)
                            .debug_selector(|| "br-template-input".into())
                            .w_full()
                            .child(Self::mode_field(
                                &dialog.template_input,
                                live,
                                &t!("batch_rename.template_placeholder"),
                                cx,
                            )),
                    ),
            )
            .child(Self::render_sequential_numbering(dialog, live, window, cx))
            .when(!dialog.valid_start, |d| {
                d.child(
                    div()
                        .text_size(theme::fs_12())
                        .text_color(theme::danger())
                        .child(t!("batch_rename.invalid_start").into_owned()),
                )
            })
            .into_any_element()
    }

    #[expect(
        clippy::too_many_lines,
        reason = "keeps the layout and its interaction handlers together"
    )]
    fn render_sequential_numbering(
        dialog: &BatchRenameDialog,
        live: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let opts = &dialog.options;
        let start_focused = dialog.start_input.focus_handle(cx).is_focused(window);
        let step_btn = |id: &'static str, label: &'static str, delta: isize| {
            div()
                .id(id)
                .h(theme::h_ctl_xs())
                .px(theme::s_8())
                .rounded(crate::components::segment_radius())
                .flex()
                .items_center()
                .cursor_pointer()
                .text_size(theme::fs_12())
                .text_color(theme::text_muted())
                .hover(|d| d.bg(theme::wash_strong()))
                .child(label)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if let Some(d) = this.batch_rename.as_mut() {
                        let start = d
                            .options
                            .seq_start
                            .saturating_add_signed(delta)
                            .min(MAX_SEQ_START);
                        d.options.seq_start = start;
                        d.valid_start = true;
                        d.start_input
                            .update(cx, |input, cx| input.set_text(start.to_string(), cx));
                        cx.notify();
                    }
                }))
        };
        let pad_btn = |id: &'static str, width: usize, label: &'static str| {
            let active = opts.seq_padding == width;
            div()
                .id(id)
                .h(theme::h_ctl_xs())
                .px(theme::s_8())
                .rounded(crate::components::segment_radius())
                .flex()
                .items_center()
                .cursor_pointer()
                .text_size(theme::fs_12())
                .map(|d| crate::components::segment(d, active, theme::text_muted()))
                .child(label)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if let Some(d) = this.batch_rename.as_mut() {
                        d.options.seq_padding = width;
                        cx.notify();
                    }
                }))
        };
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(theme::s_12())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::s_6())
                    .child(
                        div()
                            .text_size(theme::fs_12())
                            .text_color(theme::text_muted())
                            .child(t!("batch_rename.seq_start").into_owned()),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(theme::s_2())
                            .child(step_btn("br-start-dec", "-", -1))
                            .child(
                                crate::components::field_frame(start_focused)
                                    .debug_selector(|| "br-start-input".into())
                                    .w(theme::scaled_px(102.))
                                    .child(Self::mode_field(&dialog.start_input, live, "", cx)),
                            )
                            .child(step_btn("br-start-inc", "+", 1)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::s_6())
                    .child(
                        div()
                            .text_size(theme::fs_12())
                            .text_color(theme::text_muted())
                            .child(t!("batch_rename.seq_digits").into_owned()),
                    )
                    .child(
                        crate::components::Segmented::new()
                            .into_div()
                            .child(pad_btn("br-pad-1", 1, "1"))
                            .child(pad_btn("br-pad-2", 2, "01"))
                            .child(pad_btn("br-pad-3", 3, "001"))
                            .child(pad_btn("br-pad-4", 4, "0001")),
                    ),
            )
            .child(Self::render_separator_group(opts.separator, live, cx))
            .into_any_element()
    }

    fn render_separator_group(
        current: Separator,
        live: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let delimiter_btn = |id: &'static str, sep: Separator, label: String| {
            let active = current == sep;
            div()
                .id(id)
                .debug_selector(move || id.into())
                .when(live, iris_ui::keynav::KeyStop::key_stop)
                .flex_none()
                .h(theme::h_ctl_xs())
                .px(theme::s_8())
                .rounded(crate::components::segment_radius())
                .flex()
                .items_center()
                .cursor_pointer()
                .text_size(theme::fs_12())
                .map(|d| crate::components::segment(d, active, theme::text_muted()))
                .child(label)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if let Some(d) = this.batch_rename.as_mut() {
                        d.options.separator = sep;
                        cx.notify();
                    }
                }))
        };
        div()
            .flex()
            .items_center()
            .gap(theme::s_6())
            .child(
                div()
                    .text_size(theme::fs_12())
                    .text_color(theme::text_muted())
                    .child(t!("batch_rename.separator").into_owned()),
            )
            .child(
                crate::components::Segmented::new()
                    .into_div()
                    .flex_wrap()
                    .min_w_0()
                    .child(delimiter_btn("br-sep-u", Separator::Underscore, "_".into()))
                    .child(delimiter_btn("br-sep-d", Separator::Dash, "-".into()))
                    .child(delimiter_btn(
                        "br-sep-s",
                        Separator::Space,
                        t!("batch_rename.sep_space").into_owned(),
                    ))
                    .child(delimiter_btn(
                        "br-sep-n",
                        Separator::None,
                        t!("batch_rename.sep_none").into_owned(),
                    )),
            )
            .into_any_element()
    }

    fn render_batch_token_bar(mode: BatchMode, cx: &mut Context<Self>) -> AnyElement {
        let chip = |id: &'static str, label: String, token: &'static str| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .key_stop()
                .flex_none()
                .h(theme::h_ctl_xs())
                .px(theme::s_8())
                .rounded(theme::r_4())
                .border_1()
                .border_color(theme::line())
                .bg(theme::wash())
                .text_size(theme::fs_11())
                .text_color(theme::text_muted())
                .flex()
                .items_center()
                .cursor_pointer()
                .hover(|d| d.bg(theme::wash_strong()).text_color(theme::text()))
                .tooltip(crate::workspace::tooltip(token))
                .child(label)
                .on_click(cx.listener(move |this, _: &ClickEvent, w, cx| {
                    this.insert_batch_token(token, w, cx);
                }))
        };
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(theme::s_6())
            .child(chip(
                "br-tok-date",
                t!("batch_rename.var_date").into_owned(),
                "${date}",
            ))
            .child(chip("br-tok-ymd", "$YYYY-$MM-$DD".into(), "$YYYY-$MM-$DD"))
            .child(chip(
                "br-tok-num",
                t!("batch_rename.var_num").into_owned(),
                if mode == BatchMode::Sequential {
                    "${n}"
                } else {
                    "${001}"
                },
            ))
            .child(chip(
                "br-tok-cam",
                t!("batch_rename.var_camera").into_owned(),
                "${camera}",
            ))
            .child(chip(
                "br-tok-lens",
                t!("batch_rename.var_lens").into_owned(),
                "${lens}",
            ))
            .child(chip(
                "br-tok-res",
                t!("batch_rename.var_res").into_owned(),
                "${res}",
            ))
            .child(chip(
                "br-tok-name",
                t!("batch_rename.var_name").into_owned(),
                "${name}",
            ))
            .into_any_element()
    }

    fn render_batch_date_bar(opts: &BatchOptions, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .gap(theme::s_6())
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(theme::s_8())
                    .child(Self::render_date_placement(opts.date_placement, cx))
                    .child(Self::render_date_source(opts.date_source, cx)),
            )
            .child(Self::render_date_formats(opts.date_format, cx))
            .into_any_element()
    }

    fn render_date_placement(current: DatePlacement, cx: &mut Context<Self>) -> AnyElement {
        let place_btn = |id: &'static str, place: DatePlacement, label: String| {
            let active = current == place;
            div()
                .id(id)
                .debug_selector(move || id.into())
                .key_stop()
                .flex_none()
                .h(theme::h_ctl_xs())
                .px(theme::s_8())
                .rounded(crate::components::segment_radius())
                .flex()
                .items_center()
                .cursor_pointer()
                .text_size(theme::fs_12())
                .map(|d| crate::components::segment(d, active, theme::text_muted()))
                .child(label)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if let Some(d) = this.batch_rename.as_mut() {
                        d.options.date_placement = place;
                        cx.notify();
                    }
                }))
        };
        div()
            .flex()
            .items_center()
            .gap(theme::s_6())
            .child(
                div()
                    .text_size(theme::fs_12())
                    .text_color(theme::text_muted())
                    .child(t!("batch_rename.date_position").into_owned()),
            )
            .child(
                crate::components::Segmented::new()
                    .into_div()
                    .flex_wrap()
                    .min_w_0()
                    .child(place_btn(
                        "br-date-off",
                        DatePlacement::Off,
                        t!("batch_rename.date_off").into_owned(),
                    ))
                    .child(place_btn(
                        "br-date-pre",
                        DatePlacement::Prefix,
                        t!("batch_rename.date_prefix").into_owned(),
                    ))
                    .child(place_btn(
                        "br-date-suf",
                        DatePlacement::Suffix,
                        t!("batch_rename.date_suffix").into_owned(),
                    )),
            )
            .into_any_element()
    }

    fn render_date_source(current: DateSource, cx: &mut Context<Self>) -> AnyElement {
        let src_btn = |id: &'static str, src: DateSource, label: String| {
            let active = current == src;
            div()
                .id(id)
                .debug_selector(move || id.into())
                .key_stop()
                .flex_none()
                .h(theme::h_ctl_xs())
                .px(theme::s_8())
                .rounded(crate::components::segment_radius())
                .flex()
                .items_center()
                .cursor_pointer()
                .text_size(theme::fs_12())
                .map(|d| crate::components::segment(d, active, theme::text_muted()))
                .child(label)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if let Some(d) = this.batch_rename.as_mut() {
                        d.options.date_source = src;
                        cx.notify();
                    }
                }))
        };
        div()
            .flex()
            .items_center()
            .gap(theme::s_6())
            .child(
                div()
                    .text_size(theme::fs_12())
                    .text_color(theme::text_muted())
                    .child(t!("batch_rename.date_source").into_owned()),
            )
            .child(
                crate::components::Segmented::new()
                    .into_div()
                    .flex_wrap()
                    .min_w_0()
                    .child(src_btn(
                        "br-src-mod",
                        DateSource::Modified,
                        t!("batch_rename.src_modified").into_owned(),
                    ))
                    .child(src_btn(
                        "br-src-cre",
                        DateSource::Created,
                        t!("batch_rename.src_created").into_owned(),
                    ))
                    .child(src_btn(
                        "br-src-exif",
                        DateSource::Taken,
                        t!("batch_rename.src_taken").into_owned(),
                    ))
                    .child(src_btn(
                        "br-src-now",
                        DateSource::Now,
                        t!("batch_rename.src_now").into_owned(),
                    )),
            )
            .into_any_element()
    }

    fn render_date_formats(current: DateFormat, cx: &mut Context<Self>) -> AnyElement {
        let fmt_buttons = DateFormat::ALL.into_iter().map(|fmt| {
            let active = current == fmt;
            div()
                .id(fmt.id())
                .debug_selector(move || fmt.id().into())
                .key_stop()
                .h(theme::h_ctl_xs())
                .px(theme::s_6())
                .rounded(theme::r_4())
                .border_1()
                .border_color(if active {
                    theme::signal_line()
                } else {
                    theme::line()
                })
                .bg(if active {
                    theme::list_selection(true)
                } else {
                    theme::wash()
                })
                .text_size(theme::fs_11())
                .text_color(if active {
                    theme::signal()
                } else {
                    theme::text_muted()
                })
                .flex()
                .items_center()
                .cursor_pointer()
                .hover(|d| d.bg(theme::wash_strong()))
                .child(fmt.label())
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if let Some(d) = this.batch_rename.as_mut() {
                        d.options.date_format = fmt;
                        cx.notify();
                    }
                }))
        });
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(theme::s_6())
            .child(
                div()
                    .text_size(theme::fs_12())
                    .text_color(theme::text_muted())
                    .child(t!("batch_rename.date_format").into_owned()),
            )
            .children(fmt_buttons)
            .into_any_element()
    }

    fn render_batch_flags(opts: &BatchOptions, live: bool, cx: &mut Context<Self>) -> AnyElement {
        let flag =
            |id: &'static str, label: String, active: bool, toggle: fn(&mut BatchOptions)| {
                div()
                    .id(id)
                    .when(live, iris_ui::keynav::KeyStop::key_stop)
                    .flex_none()
                    .debug_selector(move || id.to_owned())
                    .h(theme::h_ctl_sm())
                    .px(theme::s_8())
                    .rounded(theme::r_4())
                    .border_1()
                    .relative()
                    .border_color(theme::line())
                    .bg(theme::wash())
                    .child(crate::motion::selection_mark(
                        active,
                        div()
                            .rounded(theme::r_4())
                            .border_1()
                            .border_color(theme::signal_line())
                            .bg(theme::list_selection(true)),
                    ))
                    .text_size(theme::fs_12())
                    .text_color(if active {
                        theme::signal()
                    } else {
                        theme::text_muted()
                    })
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .hover(|d| d.bg(theme::wash_strong()))
                    .child(label)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if let Some(dialog) = this.batch_rename.as_mut() {
                            toggle(&mut dialog.options);
                            cx.notify();
                        }
                    }))
            };
        div()
            .flex()
            .flex_wrap()
            .gap(theme::s_6())
            .child(flag(
                "br-regex",
                t!("batch_rename.regex").into_owned(),
                opts.use_regex,
                |o| o.use_regex = !o.use_regex,
            ))
            .child(flag(
                "br-case",
                t!("batch_rename.case_sensitive").into_owned(),
                opts.case_sensitive,
                |o| o.case_sensitive = !o.case_sensitive,
            ))
            .child(flag(
                "br-all",
                t!("batch_rename.match_all").into_owned(),
                opts.match_all,
                |o| o.match_all = !o.match_all,
            ))
            .child(flag(
                "br-enum",
                t!("batch_rename.enumerate").into_owned(),
                opts.enumerate,
                |o| o.enumerate = !o.enumerate,
            ))
            .into_any_element()
    }

    #[expect(
        clippy::too_many_lines,
        reason = "keeps the layout and its interaction handlers together"
    )]
    fn render_batch_segments(opts: &BatchOptions, cx: &mut Context<Self>) -> AnyElement {
        let scope_btn = |id: &'static str, target: ApplyTarget, label: String| {
            let active = opts.apply_to == target;
            div()
                .id(id)
                .debug_selector(move || id.into())
                .key_stop()
                .flex_none()
                .h(theme::h_ctl_xs())
                .px(theme::s_8())
                .rounded(crate::components::segment_radius())
                .flex()
                .items_center()
                .cursor_pointer()
                .text_size(theme::fs_12())
                .map(|d| crate::components::segment(d, active, theme::text_muted()))
                .child(label)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if let Some(dialog) = this.batch_rename.as_mut() {
                        dialog.options.apply_to = target;
                        cx.notify();
                    }
                }))
        };
        let case_btn = |id: &'static str, mode: TextCase, label: String| {
            let active = opts.text_case == mode;
            div()
                .id(id)
                .debug_selector(move || id.into())
                .key_stop()
                .flex_none()
                .h(theme::h_ctl_xs())
                .px(theme::s_8())
                .rounded(crate::components::segment_radius())
                .flex()
                .items_center()
                .cursor_pointer()
                .text_size(theme::fs_12())
                .map(|d| crate::components::segment(d, active, theme::text_muted()))
                .child(label)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if let Some(dialog) = this.batch_rename.as_mut() {
                        dialog.options.text_case = mode;
                        cx.notify();
                    }
                }))
        };
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(theme::s_8())
            .child(
                crate::components::Segmented::new()
                    .into_div()
                    .flex_wrap()
                    .min_w_0()
                    .child(scope_btn(
                        "br-scope-both",
                        ApplyTarget::FilenameAndExt,
                        t!("batch_rename.scope_all").into_owned(),
                    ))
                    .child(scope_btn(
                        "br-scope-name",
                        ApplyTarget::FilenameOnly,
                        t!("batch_rename.scope_name").into_owned(),
                    ))
                    .child(scope_btn(
                        "br-scope-ext",
                        ApplyTarget::ExtensionOnly,
                        t!("batch_rename.scope_ext").into_owned(),
                    )),
            )
            .child(
                crate::components::Segmented::new()
                    .into_div()
                    .flex_wrap()
                    .min_w_0()
                    .child(case_btn(
                        "br-case-keep",
                        TextCase::Keep,
                        t!("batch_rename.case_keep").into_owned(),
                    ))
                    .child(case_btn(
                        "br-case-lower",
                        TextCase::Lower,
                        t!("batch_rename.lower").into_owned(),
                    ))
                    .child(case_btn(
                        "br-case-upper",
                        TextCase::Upper,
                        t!("batch_rename.upper").into_owned(),
                    ))
                    .child(case_btn(
                        "br-case-title",
                        TextCase::Title,
                        t!("batch_rename.sentence").into_owned(),
                    ))
                    .child(case_btn(
                        "br-case-words",
                        TextCase::CapitalizeWords,
                        t!("batch_rename.words").into_owned(),
                    )),
            )
            .into_any_element()
    }

    fn render_preview_filters(
        dialog: &BatchRenameDialog,
        plan: &BatchPlan,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let choices = [
            (
                "br-preview-all",
                PreviewFilter::All,
                t!("batch_rename.preview_all"),
                plan.rows.len(),
            ),
            (
                "br-preview-changes",
                PreviewFilter::Changed,
                t!("batch_rename.preview_changes"),
                plan.changed_count,
            ),
            (
                "br-preview-problems",
                PreviewFilter::Problems,
                t!("batch_rename.preview_problems"),
                plan.problem_count,
            ),
        ];
        div()
            .flex()
            .items_center()
            .child(crate::components::Segmented::new().into_div().children(
                choices.into_iter().map(|(id, filter, label, count)| {
                    let text = format!("{label} ({})", iris_core::format::format_count(count));
                    let active = dialog.preview_filter == filter;
                    div()
                        .id(id)
                        .debug_selector(move || id.into())
                        .a11y(gpui::Role::Button, text.clone())
                        .aria_toggled(crate::a11y::toggled(active))
                        .key_stop()
                        .h(theme::h_ctl_xs())
                        .px(theme::s_8())
                        .rounded(crate::components::segment_radius())
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .text_size(theme::fs_12())
                        .map(|d| crate::components::segment(d, active, theme::text_muted()))
                        .child(text)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(dialog) = &mut this.batch_rename {
                                if dialog.preview_filter == filter {
                                    return;
                                }
                                dialog.preview_cue.fire();
                                dialog.preview_filter = filter;
                                dialog.scroll.scroll_to_item(0, ScrollStrategy::Top);
                                cx.notify();
                            }
                        }))
                }),
            ))
            .into_any_element()
    }

    /// Both the table heading and virtual rows lay out the same six tracks.
    fn preview_line(row: Option<usize>, cells: [AnyElement; 6]) -> gpui::Div {
        div()
            .w_full()
            .min_w_0()
            .h(theme::h_row_compact())
            .flex_none()
            .px(theme::s_12())
            .flex()
            .items_center()
            .gap(theme::s_8())
            .border_b_1()
            .border_color(theme::line())
            .children(cells.into_iter().enumerate().map(|(column, content)| {
                let cell =
                    div()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .debug_selector(move || match row {
                            Some(ix) => format!("br-cell-{ix}-{column}"),
                            None => format!("br-heading-{column}"),
                        });
                let cell = match column {
                    0 => cell.w(theme::s_24()).flex_none(),
                    1 => cell.w(theme::icon()).flex_none(),
                    3 => cell.w(theme::icon_sm()).flex_none(),
                    5 => cell.w(theme::scaled_px(112.)).flex_none(),
                    _ => cell.flex_1(),
                };
                cell.child(content)
            }))
    }

    #[expect(
        clippy::too_many_lines,
        reason = "keeps the layout and its interaction handlers together"
    )]
    fn render_batch_preview(
        dialog: &mut BatchRenameDialog,
        plan: std::rc::Rc<BatchPlan>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::components::{CheckState, Checkbox};

        let view = cx.entity().downgrade();
        let check_width = theme::s_24();
        if dialog
            .visible
            .as_ref()
            .is_none_or(|(filter, cached, _, _)| {
                *filter != dialog.preview_filter || !std::rc::Rc::ptr_eq(cached, &plan)
            })
        {
            let mut included = 0;
            let visible = plan
                .rows
                .iter()
                .enumerate()
                .filter_map(|(ix, row)| {
                    included += usize::from(row.status != PreviewStatus::Skipped);
                    dialog.preview_filter.includes(&row.status).then_some(ix)
                })
                .collect();
            dialog.visible = Some((
                dialog.preview_filter,
                std::rc::Rc::clone(&plan),
                Arc::new(visible),
                included,
            ));
        }
        let Some((_, _, visible, included)) = dialog.visible.as_ref() else {
            return div().into_any_element();
        };
        let visible = Arc::clone(visible);
        let included = *included;
        let check_state = if included == 0 {
            CheckState::Unchecked
        } else if included == dialog.items.len() {
            CheckState::Checked
        } else {
            CheckState::Mixed
        };
        let toggle_all = {
            let view = view;
            Checkbox::new(
                "br-include-all",
                t!("batch_rename.include_all"),
                check_state,
            )
            .w(check_width)
            .flex_none()
            .key_stop()
            .child(div())
            .on_toggle(move |included, _, cx| {
                let _ = view.update(cx, |this, cx| {
                    if let Some(dialog) = &mut this.batch_rename {
                        dialog.preview_plan = None;
                        dialog.pending = None;
                        for item in Arc::make_mut(&mut dialog.items) {
                            item.included = included;
                        }
                        if included {
                            dialog.preview_filter = PreviewFilter::All;
                            dialog.scroll.scroll_to_item(0, ScrollStrategy::Top);
                        }
                        cx.notify();
                    }
                });
            })
        };
        let title_cell = |key| {
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(t!(key).into_owned())
        };
        let header = Self::preview_line(
            None,
            [
                toggle_all.into_any_element(),
                div().into_any_element(),
                title_cell("batch_rename.original_name").into_any_element(),
                div().into_any_element(),
                title_cell("batch_rename.new_name").into_any_element(),
                title_cell("batch_rename.status").into_any_element(),
            ],
        )
        .text_size(theme::fs_12())
        .text_color(theme::text_muted())
        .font_weight(theme::FW_STRONG);

        let count = visible.len();
        let list = uniform_list(
            "batch-rename-preview",
            count,
            cx.processor(move |this, range: Range<usize>, _, cx| {
                let Some(dialog) = this
                    .batch_rename
                    .as_ref()
                    .or_else(|| this.batch_rename_closing.as_ref().map(|ghost| &ghost.value))
                else {
                    return Vec::new();
                };
                range
                    .filter_map(|pos| {
                        let ix = *visible.get(pos)?;
                        Some(Self::render_batch_preview_row(
                            &dialog.items[ix],
                            &plan.rows[ix],
                            ix,
                            cx,
                        ))
                    })
                    .collect()
            }),
        )
        .track_scroll(&dialog.scroll)
        .size_full();
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .rounded(theme::r_8())
            .border_1()
            .border_color(theme::line())
            .bg(theme::card())
            .overflow_hidden()
            .child(header)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .when(count == 0, |d| {
                        d.child(
                            div()
                                .p(theme::s_12())
                                .text_color(theme::text_subtle())
                                .child(t!("batch_rename.preview_empty").into_owned()),
                        )
                    })
                    .when(count > 0, |d| {
                        d.child(list).child(crate::scrollbar::scrollbar(
                            dialog.scroll.0.borrow().base_handle.clone(),
                            std::rc::Rc::clone(&dialog.scrollbar),
                        ))
                    }),
            )
            .into_any_element()
    }

    fn render_batch_preview_row(
        item: &BatchItem,
        row: &PreviewRow,
        ix: usize,
        cx: &Context<Self>,
    ) -> AnyElement {
        use crate::components::Checkbox;
        let check_width = theme::s_24();
        let (label, detail) = match &row.status {
            PreviewStatus::Changed => (t!("batch_rename.preview_changes"), None),
            PreviewStatus::Unchanged => (t!("batch_rename.unchanged"), None),
            PreviewStatus::Skipped => (t!("batch_rename.skipped"), None),
            PreviewStatus::Duplicate => (
                t!("batch_rename.duplicate"),
                Some(t!("batch_rename.duplicate_detail").into_owned()),
            ),
            PreviewStatus::Occupied => (
                t!("batch_rename.occupied"),
                Some(t!("batch_rename.occupied_detail").into_owned()),
            ),
            PreviewStatus::Invalid(err) => (t!("batch_rename.invalid_name"), Some(err.clone())),
        };
        let color = if row.status.problem() {
            theme::danger()
        } else if row.status == PreviewStatus::Changed {
            theme::signal()
        } else {
            theme::text_subtle()
        };
        let view = cx.entity().downgrade();
        let check = Checkbox::new(
            ("br-include", ix),
            t!("batch_rename.include_item", name = item.original),
            item.included,
        )
        .w(check_width)
        .flex_none()
        .key_stop()
        .child(div())
        .on_toggle(move |included, _, cx| {
            let _ = view.update(cx, |this, cx| {
                if let Some(dialog) = &mut this.batch_rename
                    && let Some(item) = Arc::make_mut(&mut dialog.items).get_mut(ix)
                {
                    item.included = included;
                    dialog.preview_plan = None;
                    dialog.pending = None;
                    cx.notify();
                }
            });
        });
        Self::preview_line(
            Some(ix),
            [
                check.into_any_element(),
                kind_icon(item.kind, theme::icon()),
                div()
                    .id("original")
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(theme::text_muted())
                    .tooltip(crate::workspace::tooltip(item.entry_name.to_string()))
                    .child(item.original.clone())
                    .into_any_element(),
                svg()
                    .path(Icon::ArrowRight.path())
                    .size(theme::icon_sm())
                    .flex_none()
                    .text_color(if row.status == PreviewStatus::Changed {
                        theme::signal()
                    } else {
                        theme::text_subtle()
                    })
                    .into_any_element(),
                div()
                    .id("new")
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(color)
                    .when(row.status == PreviewStatus::Changed, |d| {
                        d.font_weight(theme::FW_STRONG)
                    })
                    .when(row.status != PreviewStatus::Skipped, |d| {
                        d.child(row.new_name.clone())
                            .tooltip(crate::workspace::tooltip(row.new_name.clone()))
                    })
                    .into_any_element(),
                div()
                    .id("status")
                    .w_full()
                    .flex_none()
                    .truncate()
                    .text_size(theme::fs_11())
                    .text_color(color)
                    .tooltip(crate::workspace::tooltip(
                        detail.unwrap_or_else(|| label.to_string()),
                    ))
                    .child(label.into_owned())
                    .into_any_element(),
            ],
        )
        .id(("br-row", ix))
        .debug_selector(move || format!("br-preview-row-{ix}"))
        .into_any_element()
    }

    fn render_batch_footer(
        plan: &BatchPlan,
        can_apply: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let summary = t!(
            "batch_rename.summary",
            changed = iris_core::format::format_count(plan.changed_count),
            total = iris_core::format::format_count(plan.rows.len()),
        )
        .into_owned();
        let cancel = crate::components::Button::new(
            "batch-rename-cancel",
            t!("confirm.cancel").into_owned(),
        )
        .key_stop()
        .on_click(cx.listener(|this, _: &ClickEvent, w, cx| {
            this.close_batch_rename(w, cx);
        }));
        let apply = crate::components::Button::new(
            "batch-rename-apply",
            t!("batch_rename.apply").into_owned(),
        )
        .variant(crate::components::ButtonVariant::Primary)
        .key_stop()
        .disabled(!can_apply)
        .on_click(cx.listener(|this, _: &ClickEvent, w, cx| {
            this.apply_batch_rename(w, cx);
        }));
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(theme::s_12())
            .pt(theme::s_4())
            .child(
                div()
                    .text_size(theme::fs_12())
                    .text_color(theme::text_subtle())
                    .child(summary)
                    .when(plan.problem_count > 0, |d| {
                        d.child(
                            div().text_color(theme::danger()).child(
                                t!(
                                    "batch_rename.problems",
                                    count = iris_core::format::format_count(plan.problem_count)
                                )
                                .into_owned(),
                            ),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::s_8())
                    .child(cancel)
                    .child(apply),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str, is_dir: bool) -> BatchItem {
        BatchItem {
            entry_name: Arc::from(name),
            original: name.to_owned(),
            path: PathBuf::from(r"C:\test").join(name),
            is_dir,
            included: true,
            kind: if is_dir {
                FileKind::Folder
            } else {
                FileKind::Other
            },
            meta: ItemMeta::default(),
        }
    }

    #[test]
    fn numbering_needs_no_io_and_photo_fields_are_loaded_on_demand() {
        let mut opts = BatchOptions {
            mode: BatchMode::Sequential,
            template: "Trip-${n}".into(),
            ..Default::default()
        };
        assert!(!opts.metadata_needed().photo && !opts.metadata_needed().dates);
        opts.replace = "${camera}".into();
        assert!(!opts.metadata_needed().photo);
        opts.template = "${ WiDtH }".into();
        assert!(opts.metadata_needed().photo && !opts.metadata_needed().dates);
        opts.template = "$YYYY".into();
        opts.date_source = DateSource::Taken;
        assert!(opts.metadata_needed().photo && opts.metadata_needed().dates);
    }

    #[test]
    fn plain_replace_respects_scope_and_case() {
        let items = vec![item("Photo_01.JPG", false), item("photo_02.jpg", false)];
        let siblings = HashMap::new();
        let opts = BatchOptions {
            search: "photo".into(),
            replace: "trip".into(),
            case_sensitive: false,
            apply_to: ApplyTarget::FilenameOnly,
            text_case: TextCase::Keep,
            ..Default::default()
        };
        let plan = build_plan(&items, &siblings, &opts);
        assert_eq!(plan.changed_count, 2);
        assert_eq!(plan.rows[0].new_name, "trip_01.JPG");
        assert_eq!(plan.rows[1].new_name, "trip_02.jpg");
    }

    #[test]
    fn regex_captures_and_counter_tokens_work() {
        let items = vec![item("IMG_2025_a.png", false), item("IMG_2026_b.png", false)];
        let siblings = HashMap::new();
        let opts = BatchOptions {
            search: r"^IMG_(\d{4})_(\w+)$".into(),
            replace: "pic_${001}_$1_$2".into(),
            use_regex: true,
            enumerate: true,
            apply_to: ApplyTarget::FilenameOnly,
            ..Default::default()
        };
        let plan = build_plan(&items, &siblings, &opts);
        assert!(plan.regex_error.is_none());
        assert_eq!(plan.problem_count, 0);
        assert_eq!(plan.rows[0].new_name, "pic_001_2025_a.png");
        assert_eq!(plan.rows[1].new_name, "pic_002_2026_b.png");
    }

    #[test]
    fn detects_batch_and_sibling_conflicts() {
        let items = vec![item("a.txt", false), item("b.txt", false)];
        let mut siblings = HashMap::new();
        siblings.insert(
            PathBuf::from(r"C:\test"),
            HashSet::from(["a.txt".into(), "b.txt".into(), "taken.txt".into()]),
        );
        // Both rename to the same name -> duplicate conflict.
        let dup = build_plan(
            &items,
            &siblings,
            &BatchOptions {
                search: "[ab]".into(),
                replace: "same".into(),
                use_regex: true,
                apply_to: ApplyTarget::FilenameOnly,
                ..Default::default()
            },
        );
        assert_eq!(dup.problem_count, 2);
        assert!(
            dup.rows
                .iter()
                .all(|r| r.status == PreviewStatus::Duplicate)
        );

        // Renaming `a.txt` onto unselected `taken.txt` -> conflict.
        let hit = build_plan(
            &items,
            &siblings,
            &BatchOptions {
                search: "a".into(),
                replace: "taken".into(),
                apply_to: ApplyTarget::FilenameOnly,
                ..Default::default()
            },
        );
        assert_eq!(hit.rows[0].status, PreviewStatus::Occupied);
        assert_eq!(hit.rows[1].status, PreviewStatus::Unchanged);
    }

    #[test]
    fn text_case_and_enumeration_without_search() {
        let items = vec![item("hello_world.TXT", false), item("foo-bar.TXT", false)];
        let opts = BatchOptions {
            apply_to: ApplyTarget::FilenameOnly,
            text_case: TextCase::CapitalizeWords,
            enumerate: true,
            ..Default::default()
        };
        let plan = build_plan(&items, &HashMap::new(), &opts);
        assert_eq!(plan.rows[0].new_name, "Hello_World (1).TXT");
        assert_eq!(plan.rows[1].new_name, "Foo-Bar (2).TXT");
    }

    #[test]
    fn sequential_mode_renames_without_original_text() {
        let items = vec![
            item("IMG_8391.JPG", false),
            item("DSC0021.PNG", false),
            item("screenshot.webp", false),
        ];
        let opts = BatchOptions {
            mode: BatchMode::Sequential,
            template: "Trip".into(),
            seq_start: 10,
            seq_padding: 3,
            separator: Separator::Dash,
            apply_to: ApplyTarget::FilenameOnly,
            ..Default::default()
        };
        let plan = build_plan(&items, &HashMap::new(), &opts);
        assert_eq!(plan.changed_count, 3);
        assert_eq!(plan.problem_count, 0);
        assert_eq!(plan.rows[0].new_name, "Trip-010.JPG");
        assert_eq!(plan.rows[1].new_name, "Trip-011.PNG");
        assert_eq!(plan.rows[2].new_name, "Trip-012.webp");
    }

    #[test]
    fn date_formats_and_exif_metadata_expand_cleanly() {
        let mut a = item("IMG_001.jpg", false);
        a.meta = ItemMeta {
            modified: Some(DateParts {
                year: 2026,
                month: 5,
                day: 1,
                hour: 9,
                minute: 4,
                second: 7,
            }),
            taken: Some(DateParts {
                year: 2025,
                month: 12,
                day: 24,
                hour: 18,
                minute: 30,
                second: 5,
            }),
            camera: Some("Sony A7IV".into()),
            lens: Some("FE 35mm".into()),
            dimensions: Some((6000, 4000)),
            ..ItemMeta::default()
        };
        let mut b = item("IMG_002.jpg", false);
        b.meta = a.meta.clone();

        // Sequential mode with EXIF taken date + camera + resolution tokens.
        let opts = BatchOptions {
            mode: BatchMode::Sequential,
            template: "${date}_${camera}_${res}".into(),
            date_source: DateSource::Taken,
            date_format: DateFormat::CompactDateTime,
            seq_start: 1,
            seq_padding: 2,
            separator: Separator::Underscore,
            apply_to: ApplyTarget::FilenameOnly,
            ..Default::default()
        };
        let plan = build_plan(&[a.clone(), b.clone()], &HashMap::new(), &opts);
        assert_eq!(
            plan.rows[0].new_name,
            "20251224_183005_Sony A7IV_6000x4000_01.jpg"
        );
        assert_eq!(
            plan.rows[1].new_name,
            "20251224_183005_Sony A7IV_6000x4000_02.jpg"
        );

        // Replace mode with automatic Prefix date attachment.
        let pref = BatchOptions {
            mode: BatchMode::Replace,
            date_placement: DatePlacement::Prefix,
            date_source: DateSource::Modified,
            date_format: DateFormat::IsoDate,
            separator: Separator::Underscore,
            ..Default::default()
        };
        let plan_pref = build_plan(&[a, b], &HashMap::new(), &pref);
        assert_eq!(plan_pref.rows[0].new_name, "2026-05-01_IMG_001.jpg");
        assert_eq!(plan_pref.rows[1].new_name, "2026-05-01_IMG_002.jpg");
    }
}
