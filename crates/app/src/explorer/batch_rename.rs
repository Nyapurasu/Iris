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
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use gpui::{
    AnyElement, ClickEvent, Context, Entity, FocusHandle, Focusable as _, KeyDownEvent,
    MouseButton, ScrollHandle, SharedString, Subscription, Task, Window, anchored, deferred, div,
    point, prelude::*, px, svg,
};
use iris_core::filetype::{FileKind, file_kind};
use iris_core::regex::{CompiledRegex, RegexMatch, parse_regex};
use rust_i18n::t;

use super::ops::OpFollowUp;
use super::{Explorer, kind_icon};
use crate::assets::Icon;
use crate::scrollbar::ScrollbarDrag;
use crate::shell::FileOp;
use crate::text_input::{InputEvent, TextInput};
use crate::theme::{self, UiFont as _};

/// High-level renaming workflow: search/replace within existing names or sequential rename
/// independent of original filename text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum BatchMode {
    #[default]
    Replace,
    Sequential,
}

/// Which timestamp feeds date/time tokens and prefix/suffix formatting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum DateSource {
    #[default]
    Modified,
    Created,
    Taken,
    Now,
}

/// Date/time format presets (all filename-safe on Windows).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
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
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum DatePlacement {
    #[default]
    Off,
    Prefix,
    Suffix,
}

/// Separator used between sequential base name, date prefix/suffix, and counter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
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
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum ApplyTarget {
    #[default]
    FilenameAndExt,
    FilenameOnly,
    ExtensionOnly,
}

/// Optional case transformation applied after search/replace.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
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
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct BatchOptions {
    pub(super) mode: BatchMode,
    pub(super) search: String,
    pub(super) replace: String,
    pub(super) template: String,
    pub(super) seq_start: usize,
    pub(super) seq_padding: usize,
    pub(super) separator: Separator,
    pub(super) date_placement: DatePlacement,
    pub(super) date_source: DateSource,
    pub(super) date_format: DateFormat,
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
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum PreviewStatus {
    Unchanged,
    Changed,
    Invalid(String),
    Conflict,
}

#[derive(Clone, Debug)]
pub(super) struct PreviewRow {
    pub(super) new_name: String,
    pub(super) status: PreviewStatus,
}

#[derive(Clone, Debug)]
pub(super) struct BatchPlan {
    pub(super) rows: Vec<PreviewRow>,
    pub(super) regex_error: Option<String>,
    pub(super) changed_count: usize,
    pub(super) problem_count: usize,
}

/// Live state of the Batch Rename dialog on an [`Explorer`].
pub(crate) struct BatchRenameDialog {
    dir: PathBuf,
    items: Vec<BatchItem>,
    /// Lowercased sibling leaf names per parent folder (for external collision checks).
    siblings: HashMap<PathBuf, HashSet<String>>,
    search_input: Entity<TextInput>,
    replace_input: Entity<TextInput>,
    template_input: Entity<TextInput>,
    options: BatchOptions,
    focus: FocusHandle,
    scroll: ScrollHandle,
    scrollbar: ScrollbarDrag,
    _meta_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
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
        return Some((start, spec.len()));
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
                    let value = start + index;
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
    let Some(d) = date else {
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

fn load_item_meta(path: &Path, is_dir: bool, existing_created: Option<SystemTime>) -> ItemMeta {
    let mut meta = ItemMeta::default();
    if let Some(created) = existing_created {
        meta.created = DateParts::from_system_time(created);
    } else if let Ok(md) = std::fs::metadata(path) {
        meta.created = md.created().ok().and_then(DateParts::from_system_time);
        meta.modified = md.modified().ok().and_then(DateParts::from_system_time);
    }
    if is_dir || !is_photo_metadata_ext(path) {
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
    let num = options.seq_start + index;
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
pub(super) fn build_plan(
    items: &[BatchItem],
    siblings: &HashMap<PathBuf, HashSet<String>>,
    options: &BatchOptions,
) -> BatchPlan {
    let compiled =
        if options.mode == BatchMode::Replace && options.use_regex && !options.search.is_empty() {
            match parse_regex(&options.search, options.case_sensitive) {
                Ok(re) => Some(re),
                Err(err) => {
                    let rows = items
                        .iter()
                        .map(|item| PreviewRow {
                            new_name: item.original.clone(),
                            status: PreviewStatus::Unchanged,
                        })
                        .collect();
                    return BatchPlan {
                        rows,
                        regex_error: Some(err),
                        changed_count: 0,
                        problem_count: 0,
                    };
                }
            }
        } else {
            None
        };

    let mut raw_names = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        raw_names.push(transform_item(item, options, compiled.as_ref(), index));
    }
    resolve_plan_rows(items, &raw_names, siblings)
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
        *target_counts
            .entry((parent, new_name.to_lowercase()))
            .or_default() += 1;
    }

    let mut rows = Vec::with_capacity(items.len());
    let mut changed_count = 0usize;
    let mut problem_count = 0usize;
    for (item, new_name) in items.iter().zip(raw_names) {
        let status = if new_name == &item.original {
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
            let hits_unselected = !source_keys.contains(&(parent.clone(), key.clone()))
                && siblings.get(&parent).is_some_and(|set| set.contains(&key));
            if dup_in_batch || hits_unselected {
                problem_count += 1;
                PreviewStatus::Conflict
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
    /// Opens the PowerRename-style batch rename dialog for the currently selected items.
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
        let search_input =
            cx.new(|cx| TextInput::new(t!("batch_rename.search_placeholder").into_owned(), cx));
        let replace_input =
            cx.new(|cx| TextInput::new(t!("batch_rename.replace_placeholder").into_owned(), cx));
        let template_input =
            cx.new(|cx| TextInput::new(t!("batch_rename.template_placeholder").into_owned(), cx));
        let subscriptions = vec![
            cx.subscribe_in(&search_input, window, Self::on_batch_input),
            cx.subscribe_in(&replace_input, window, Self::on_batch_input),
            cx.subscribe_in(&template_input, window, Self::on_batch_input),
        ];
        // Load created timestamps and photo EXIF metadata asynchronously off the UI thread.
        let probe: Vec<(PathBuf, bool, Option<SystemTime>)> = view
            .iter()
            .filter(|e| self.selection.contains(&e.name))
            .map(|e| (dir.join(&*e.name), e.is_dir_like(), e.created))
            .collect();
        let meta_task = cx.spawn(async move |this, cx| {
            let loaded: Vec<ItemMeta> = cx
                .background_executor()
                .spawn(async move {
                    probe
                        .into_iter()
                        .map(|(path, is_dir, created)| load_item_meta(&path, is_dir, created))
                        .collect()
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(dialog) = this.batch_rename.as_mut() {
                    for (item, extra) in dialog.items.iter_mut().zip(loaded) {
                        if item.meta.modified.is_none() {
                            item.meta.modified = extra.modified;
                        }
                        if item.meta.created.is_none() {
                            item.meta.created = extra.created;
                        }
                        item.meta.taken = extra.taken;
                        item.meta.camera = extra.camera;
                        item.meta.lens = extra.lens;
                        item.meta.dimensions = extra.dimensions;
                    }
                    cx.notify();
                }
            });
        });
        window.focus(&search_input.read(cx).focus_handle(cx), cx);
        self.batch_rename = Some(BatchRenameDialog {
            dir,
            items,
            siblings,
            search_input,
            replace_input,
            template_input,
            options: BatchOptions::default(),
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            scrollbar: ScrollbarDrag::default(),
            _meta_task: Some(meta_task),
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
                    dialog.options.search = dialog.search_input.read(cx).text().to_owned();
                    dialog.options.replace = dialog.replace_input.read(cx).text().to_owned();
                    dialog.options.template = dialog.template_input.read(cx).text().to_owned();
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

    pub(super) fn close_batch_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.batch_rename.take().is_some() {
            window.focus(&self.list_focus, cx);
            cx.notify();
        }
    }

    fn apply_batch_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.batch_rename.as_ref() else {
            return;
        };
        let plan = build_plan(&dialog.items, &dialog.siblings, &dialog.options);
        if plan.regex_error.is_some() || plan.problem_count > 0 || plan.changed_count == 0 {
            return;
        }
        let dir = dialog.dir.clone();
        let mut items = Vec::with_capacity(plan.changed_count);
        let mut select = Vec::with_capacity(plan.changed_count);
        for (item, row) in dialog.items.iter().zip(plan.rows) {
            if row.status == PreviewStatus::Changed {
                let parent = iris_core::tree::parent(&item.entry_name);
                select.push(iris_core::tree::join(parent, &row.new_name));
                items.push((item.path.clone(), row.new_name));
            }
        }
        self.batch_rename = None;
        window.focus(&self.list_focus, cx);
        self.selection.select_names(select.clone());
        let follow = OpFollowUp::for_rename_many(dir, select);
        self.run_op(FileOp::RenameMany { items }, follow, cx);
        cx.notify();
    }

    pub(super) fn render_batch_rename(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let dialog = self.batch_rename.as_ref()?;
        let plan = build_plan(&dialog.items, &dialog.siblings, &dialog.options);
        let can_apply =
            plan.regex_error.is_none() && plan.problem_count == 0 && plan.changed_count > 0;
        let viewport = window.viewport_size();
        let panel = div()
            .id("batch-rename-dialog")
            .debug_selector(|| "batch-rename-dialog".to_owned())
            .track_focus(&dialog.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, w, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close_batch_rename(w, cx);
                }
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .w(theme::scaled_px(740.).min(viewport.width - theme::s_32()))
            .max_h((viewport.height - theme::s_32()).max(theme::scaled_px(360.)))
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
            .child(Self::render_batch_header(
                dialog.items.len(),
                dialog.options.mode,
                cx,
            ))
            .child(Self::render_batch_inputs(dialog, &plan, window, cx))
            .child(Self::render_batch_token_bar(cx))
            .child(Self::render_batch_date_bar(&dialog.options, cx))
            .child(Self::render_batch_options(&dialog.options, cx))
            .child(Self::render_batch_preview(dialog, &plan))
            .child(Self::render_batch_footer(&plan, can_apply, cx));
        Some(
            deferred(
                anchored().position(point(px(0.), px(0.))).child(
                    div()
                        .id("batch-rename-veil")
                        .w(viewport.width)
                        .h(viewport.height)
                        .occlude()
                        .bg(theme::veil())
                        .flex()
                        .items_center()
                        .justify_center()
                        .on_scroll(|_, _, cx| cx.stop_propagation())
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, w, cx| this.close_batch_rename(w, cx)),
                        )
                        .child(crate::motion::appear(
                            panel,
                            "batch-rename-appear",
                            0.,
                            -crate::motion::NUDGE,
                        )),
                ),
            )
            .with_priority(3)
            .into_any_element(),
        )
    }

    fn render_batch_header(count: usize, mode: BatchMode, cx: &mut Context<Self>) -> AnyElement {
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
                .cursor_pointer()
                .text_size(theme::fs_12())
                .map(|d| crate::components::segment(d, active, theme::text_muted()))
                .child(label)
                .on_click(cx.listener(move |this, _: &ClickEvent, w, cx| {
                    if let Some(dialog) = this.batch_rename.as_mut() {
                        dialog.options.mode = target;
                        if target == BatchMode::Sequential
                            && dialog.options.apply_to == ApplyTarget::FilenameAndExt
                        {
                            dialog.options.apply_to = ApplyTarget::FilenameOnly;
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
                crate::components::Segmented::new()
                    .into_div()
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

    fn render_batch_inputs(
        dialog: &BatchRenameDialog,
        plan: &BatchPlan,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if dialog.options.mode == BatchMode::Sequential {
            return Self::render_sequential_inputs(dialog, window, cx);
        }
        let search_focused = dialog.search_input.focus_handle(cx).is_focused(window);
        let replace_focused = dialog.replace_input.focus_handle(cx).is_focused(window);
        let field = |label: SharedString, input: Entity<TextInput>, focused: bool| {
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
                        .w_full()
                        .child(input),
                )
        };
        div()
            .flex()
            .flex_col()
            .gap(theme::s_6())
            .child(
                div()
                    .flex()
                    .gap(theme::s_12())
                    .child(field(
                        t!("batch_rename.search").into_owned().into(),
                        dialog.search_input.clone(),
                        search_focused,
                    ))
                    .child(field(
                        t!("batch_rename.replace").into_owned().into(),
                        dialog.replace_input.clone(),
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
                            .child(t!("batch_rename.template").into_owned()),
                    )
                    .child(
                        crate::components::field_frame(focused)
                            .w_full()
                            .child(dialog.template_input.clone()),
                    ),
            )
            .child(Self::render_sequential_numbering(&dialog.options, cx))
            .into_any_element()
    }

    fn render_sequential_numbering(opts: &BatchOptions, cx: &mut Context<Self>) -> AnyElement {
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
                        d.options.seq_start = d.options.seq_start.saturating_add_signed(delta);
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
                        crate::components::Segmented::new()
                            .into_div()
                            .child(step_btn("br-start-dec", "-", -1))
                            .child(
                                div()
                                    .px(theme::s_8())
                                    .text_size(theme::fs_12())
                                    .text_color(theme::text())
                                    .child(opts.seq_start.to_string()),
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
            .child(Self::render_separator_group(opts.separator, cx))
            .into_any_element()
    }

    fn render_separator_group(current: Separator, cx: &mut Context<Self>) -> AnyElement {
        let delimiter_btn = |id: &'static str, sep: Separator, label: String| {
            let active = current == sep;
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

    fn render_batch_token_bar(cx: &mut Context<Self>) -> AnyElement {
        let chip = |id: &'static str, label: String, token: &'static str| {
            div()
                .id(id)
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
            .child(
                div()
                    .text_size(theme::fs_12())
                    .text_color(theme::text_subtle())
                    .child(t!("batch_rename.insert_var").into_owned()),
            )
            .child(chip(
                "br-tok-date",
                format!("{} ${{date}}", t!("batch_rename.var_date")),
                "${date}",
            ))
            .child(chip("br-tok-ymd", "$YYYY-$MM-$DD".into(), "$YYYY-$MM-$DD"))
            .child(chip(
                "br-tok-num",
                format!("{} ${{001}}", t!("batch_rename.var_num")),
                "${001}",
            ))
            .child(chip(
                "br-tok-cam",
                format!("{} ${{camera}}", t!("batch_rename.var_camera")),
                "${camera}",
            ))
            .child(chip(
                "br-tok-lens",
                format!("{} ${{lens}}", t!("batch_rename.var_lens")),
                "${lens}",
            ))
            .child(chip(
                "br-tok-res",
                format!("{} ${{res}}", t!("batch_rename.var_res")),
                "${res}",
            ))
            .child(chip(
                "br-tok-name",
                format!("{} ${{name}}", t!("batch_rename.var_name")),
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
                    .child(t!("batch_rename.add_date").into_owned()),
            )
            .child(
                crate::components::Segmented::new()
                    .into_div()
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

    fn render_batch_options(opts: &BatchOptions, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .gap(theme::s_8())
            .when(opts.mode == BatchMode::Replace, |d| {
                d.child(Self::render_batch_flags(opts, cx))
            })
            .child(Self::render_batch_segments(opts, cx))
            .into_any_element()
    }

    fn render_batch_flags(opts: &BatchOptions, cx: &mut Context<Self>) -> AnyElement {
        let flag =
            |id: &'static str, label: String, active: bool, toggle: fn(&mut BatchOptions)| {
                div()
                    .id(id)
                    .debug_selector(move || id.to_owned())
                    .h(theme::h_ctl_sm())
                    .px(theme::s_8())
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

    fn render_batch_segments(opts: &BatchOptions, cx: &mut Context<Self>) -> AnyElement {
        let scope_btn = |id: &'static str, target: ApplyTarget, label: String| {
            let active = opts.apply_to == target;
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
                    .child(case_btn(
                        "br-case-keep",
                        TextCase::Keep,
                        t!("batch_rename.case_keep").into_owned(),
                    ))
                    .child(case_btn("br-case-lower", TextCase::Lower, "aa".to_owned()))
                    .child(case_btn("br-case-upper", TextCase::Upper, "AA".to_owned()))
                    .child(case_btn("br-case-title", TextCase::Title, "Aa".to_owned()))
                    .child(case_btn(
                        "br-case-words",
                        TextCase::CapitalizeWords,
                        "Aa Bb".to_owned(),
                    )),
            )
            .into_any_element()
    }

    fn render_batch_preview(dialog: &BatchRenameDialog, plan: &BatchPlan) -> AnyElement {
        let rows = dialog
            .items
            .iter()
            .zip(&plan.rows)
            .enumerate()
            .map(|(ix, (item, row))| {
                let (new_color, badge) = match &row.status {
                    PreviewStatus::Changed => (theme::signal(), None),
                    PreviewStatus::Unchanged => (theme::text_subtle(), None),
                    PreviewStatus::Conflict => (
                        theme::danger(),
                        Some(t!("batch_rename.conflict").into_owned()),
                    ),
                    PreviewStatus::Invalid(_) => (
                        theme::danger(),
                        Some(t!("batch_rename.invalid_name").into_owned()),
                    ),
                };
                div()
                    .id(("br-row", ix))
                    .px(theme::s_12())
                    .h(theme::h_row_compact())
                    .flex()
                    .items_center()
                    .gap(theme::s_8())
                    .when(ix > 0, |d| d.border_t_1().border_color(theme::line()))
                    .child(kind_icon(item.kind, theme::icon()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(theme::text_muted())
                            .child(item.original.clone()),
                    )
                    .child(
                        svg()
                            .path(Icon::ArrowRight.path())
                            .size(theme::icon_sm())
                            .flex_none()
                            .text_color(if row.status == PreviewStatus::Changed {
                                theme::signal()
                            } else {
                                theme::text_subtle()
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(new_color)
                            .when(row.status == PreviewStatus::Changed, |d| {
                                d.font_weight(theme::FW_STRONG)
                            })
                            .child(row.new_name.clone()),
                    )
                    .when_some(badge, |d, text| {
                        d.child(
                            div()
                                .flex_none()
                                .px(theme::s_6())
                                .py(theme::s_2())
                                .rounded(theme::r_4())
                                .bg(theme::wash())
                                .text_size(theme::fs_11())
                                .text_color(theme::danger())
                                .child(text),
                        )
                    })
            });
        let list = div()
            .id("batch-rename-preview")
            .w_full()
            .max_h(theme::scaled_px(240.))
            .overflow_y_scroll()
            .track_scroll(&dialog.scroll)
            .flex()
            .flex_col()
            .children(rows);
        div()
            .relative()
            .rounded(theme::r_8())
            .border_1()
            .border_color(theme::line())
            .bg(theme::card())
            .overflow_hidden()
            .child(list)
            .child(crate::scrollbar::scrollbar(
                dialog.scroll.clone(),
                std::rc::Rc::clone(&dialog.scrollbar),
            ))
            .into_any_element()
    }

    fn render_batch_footer(
        plan: &BatchPlan,
        can_apply: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let summary = if plan.problem_count > 0 {
            t!(
                "batch_rename.problems",
                count = iris_core::format::format_count(plan.problem_count)
            )
            .into_owned()
        } else {
            t!(
                "batch_rename.summary",
                changed = iris_core::format::format_count(plan.changed_count),
                total = iris_core::format::format_count(plan.rows.len())
            )
            .into_owned()
        };
        let cancel = crate::components::Button::new(
            "batch-rename-cancel",
            t!("confirm.cancel").into_owned(),
        )
        .on_click(cx.listener(|this, _: &ClickEvent, w, cx| {
            this.close_batch_rename(w, cx);
        }));
        let apply = crate::components::Button::new(
            "batch-rename-apply",
            t!("batch_rename.apply").into_owned(),
        )
        .variant(crate::components::ButtonVariant::Primary)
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
                    .text_color(if plan.problem_count > 0 {
                        theme::danger()
                    } else {
                        theme::text_subtle()
                    })
                    .child(summary),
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
            kind: if is_dir {
                FileKind::Folder
            } else {
                FileKind::Other
            },
            meta: ItemMeta::default(),
        }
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
        assert!(dup.rows.iter().all(|r| r.status == PreviewStatus::Conflict));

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
        assert_eq!(hit.rows[0].status, PreviewStatus::Conflict);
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
