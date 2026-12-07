//! Display formatting: file sizes, counts, type labels and hex.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};
use std::sync::{Arc, LazyLock, OnceLock};

use crate::entry::{Entry, EntryKind};
use parking_lot::Mutex;
use rust_i18n::t;

/// How file sizes are formatted across lists, status bar, previews, and dialogs.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum SizeFormat {
    /// Base-1024 auto-scaled (`B`, `KB`, `MB`, `GB`, `TB`, `PB`).
    #[default]
    Binary,
    /// Base-1000 auto-scaled (`B`, `KB`, `MB`, `GB`, `TB`, `PB`).
    Decimal,
    /// Always shown in KB with thousands separators (like Windows File Explorer).
    AlwaysKb,
}

impl SizeFormat {
    const fn to_u8(self) -> u8 {
        match self {
            Self::Binary => 0,
            Self::Decimal => 1,
            Self::AlwaysKb => 2,
        }
    }

    const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Decimal,
            2 => Self::AlwaysKb,
            _ => Self::Binary,
        }
    }
}

/// Process-wide file size display mode.
static SIZE_FORMAT: AtomicU8 = AtomicU8::new(0);

/// Switches the size format; returns whether it changed.
pub fn set_size_format(format: SizeFormat) -> bool {
    SIZE_FORMAT.swap(format.to_u8(), Ordering::Relaxed) != format.to_u8()
}

/// Returns the active process-wide size format.
pub fn size_format() -> SizeFormat {
    SizeFormat::from_u8(SIZE_FORMAT.load(Ordering::Relaxed))
}

/// Switches between binary (1024) and decimal (1000) base; returns whether it changed.
pub fn set_decimal_sizes(decimal: bool) -> bool {
    set_size_format(if decimal {
        SizeFormat::Decimal
    } else {
        SizeFormat::Binary
    })
}

/// File size formatted according to the active [`SizeFormat`] setting.
pub fn format_size(bytes: u64) -> String {
    format_size_with(bytes, size_format())
}

/// File size formatted using an explicit [`SizeFormat`].
pub fn format_size_with(bytes: u64, format: SizeFormat) -> String {
    match format {
        SizeFormat::Binary => format_size_base(bytes, false),
        SizeFormat::Decimal => format_size_base(bytes, true),
        SizeFormat::AlwaysKb => {
            let kb = if bytes == 0 { 0 } else { bytes.div_ceil(1024) };
            let kb_str = format_u64_count(kb);
            format!("{kb_str} KB")
        }
    }
}

/// Date and time display format across file lists, preview pane, and Recycle Bin.
/// Non-short formats display the corresponding long time format (including seconds).
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum DateTimeFormat {
    /// Follows the user's Windows regional date and long time settings.
    #[default]
    Auto,
    /// Relative short form ("Today 07:49", "Yesterday 07:49", "12/6").
    Short,
    /// Windows regional long date and long time.
    WindowsLong,
    /// ISO 8601 local date and long time: `YYYY-MM-DD HH:MM:SS`.
    IsoLocal,
    /// ISO 8601 extended date-time with `T`: `YYYY-MM-DDTHH:MM:SS`.
    IsoExtended,
    /// ISO 8601 extended date-time with UTC offset: `YYYY-MM-DDTHH:MM:SS+HH:MM`.
    IsoOffset,
    /// ISO 8601 UTC date-time: `YYYY-MM-DDTHH:MM:SSZ`.
    IsoUtc,
    /// ISO 8601 week date and long time: `YYYY-Www-D HH:MM:SS`.
    IsoWeek,
    /// ISO 8601 ordinal date and long time: `YYYY-DDD HH:MM:SS`.
    IsoOrdinal,
}

impl DateTimeFormat {
    /// Encodes this format as a compact `u8` for atomic preference storage.
    pub const fn to_u8(self) -> u8 {
        match self {
            Self::Auto => 0,
            Self::Short => 1,
            Self::WindowsLong => 2,
            Self::IsoLocal => 3,
            Self::IsoExtended => 4,
            Self::IsoOffset => 5,
            Self::IsoUtc => 6,
            Self::IsoWeek => 7,
            Self::IsoOrdinal => 8,
        }
    }

    /// Decodes a `u8` previously returned by [`Self::to_u8`].
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Short,
            2 => Self::WindowsLong,
            3 => Self::IsoLocal,
            4 => Self::IsoExtended,
            5 => Self::IsoOffset,
            6 => Self::IsoUtc,
            7 => Self::IsoWeek,
            8 => Self::IsoOrdinal,
            _ => Self::Auto,
        }
    }

    /// Whether this format is the compact relative/short style (as opposed to a full long-time format).
    pub const fn is_short(self) -> bool {
        matches!(self, Self::Short)
    }
}

/// Broken-down calendar date/time used for ISO 8601 formatting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DateTimeParts {
    /// Four-digit calendar year.
    pub year: i32,
    /// Month of the year (`1..=12`).
    pub month: u8,
    /// Day of the month (`1..=31`).
    pub day: u8,
    /// Hour of the day (`0..=23`).
    pub hour: u8,
    /// Minute of the hour (`0..=59`).
    pub minute: u8,
    /// Second of the minute (`0..=59`).
    pub second: u8,
}

/// Day of year (`1..=366`) for a Gregorian civil date.
#[must_use]
pub const fn ordinal_day(year: i32, month: u8, day: u8) -> u16 {
    let d = crate::time::days_from_civil(year as i64, month as i64, day as i64);
    let jan1 = crate::time::days_from_civil(year as i64, 1, 1);
    (d - jan1 + 1) as u16
}

/// ISO 8601 week date `(iso_year, iso_week 1..=53, iso_weekday 1=Mon..=7=Sun)`.
#[must_use]
pub const fn iso_week_date(year: i32, month: u8, day: u8) -> (i32, u8, u8) {
    let days = crate::time::days_from_civil(year as i64, month as i64, day as i64);
    // 1970-01-01 was Thursday (ISO weekday 4).
    let weekday = ((days + 3).rem_euclid(7) + 1) as u8;
    // Thursday of the same ISO week determines the ISO week-numbering year.
    let thursday = days + (4 - weekday as i64);
    let (iso_year, _, _) = crate::time::civil_from_days(thursday);
    let jan1 = crate::time::days_from_civil(iso_year, 1, 1);
    let week = ((thursday - jan1) / 7 + 1) as u8;
    (iso_year as i32, week, weekday)
}

/// Formats `local` / `utc` using any ISO 8601 [`DateTimeFormat`] (with long time `HH:MM:SS`).
#[must_use]
pub fn format_iso_time(
    local: DateTimeParts,
    utc: DateTimeParts,
    offset_secs: i64,
    format: DateTimeFormat,
) -> String {
    let DateTimeParts {
        year,
        month,
        day,
        hour,
        minute,
        second,
    } = local;
    match format {
        DateTimeFormat::IsoExtended => {
            format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}")
        }
        DateTimeFormat::IsoOffset => {
            let sign = if offset_secs < 0 { '-' } else { '+' };
            let abs_mins = offset_secs.unsigned_abs() / 60;
            let oh = abs_mins / 60;
            let om = abs_mins % 60;
            format!(
                "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}{sign}{oh:02}:{om:02}"
            )
        }
        DateTimeFormat::IsoUtc => {
            format!(
                "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
                utc.year, utc.month, utc.day, utc.hour, utc.minute, utc.second
            )
        }
        DateTimeFormat::IsoWeek => {
            let (wy, week, wd) = iso_week_date(year, month, day);
            format!("{wy:04}-W{week:02}-{wd} {hour:02}:{minute:02}:{second:02}")
        }
        DateTimeFormat::IsoOrdinal => {
            let doy = ordinal_day(year, month, day);
            format!("{year:04}-{doy:03} {hour:02}:{minute:02}:{second:02}")
        }
        _ => format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}"),
    }
}

fn format_u64_count(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// File size in base 1000 if `decimal`, otherwise 1024.
pub fn format_size_base(bytes: u64, decimal: bool) -> String {
    const UNITS: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];
    let step = if decimal { 1000.0 } else { 1024.0 };
    if (bytes as f64) < step {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= step && unit < UNITS.len() - 1 {
        value /= step;
        unit += 1;
    }
    if value < 10.0 {
        format!("{value:.1} {}", UNITS[unit])
    } else {
        format!("{value:.0} {}", UNITS[unit])
    }
}

/// Integer with thousands separators, for the item count in the status bar.
pub fn format_count(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// `bytes` as lowercase hex, two digits per byte (`[0x0f, 0xa0]` is `"0fa0"`).
///
/// Hashes and raw data are written this way in files Iris keeps (cache folder names, device keys,
/// backups) and compared with `.sha256` files, so the form must not change.
pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(char::from(DIGITS[usize::from(b >> 4)]));
        out.push(char::from(DIGITS[usize::from(b & 0x0f)]));
    }
    out
}

/// The bytes [`hex`] wrote (either case is read), or `None` for an odd length or anything that
/// is not a hex digit.
pub fn from_hex(text: &str) -> Option<Vec<u8>> {
    fn digit(c: u8) -> Option<u8> {
        char::from(c)
            .to_digit(16)
            .and_then(|d| u8::try_from(d).ok())
    }
    // A digit left over: an odd length.
    let (pairs, []) = text.as_bytes().as_chunks::<2>() else {
        return None;
    };
    pairs
        .iter()
        .map(|&[high, low]| Some((digit(high)? << 4) | digit(low)?))
        .collect()
}

/// Text for the Type column: the name Windows has for the type (as File Explorer shows it, so
/// sorting agrees with it and names the user customised appear), once the background lookup
/// ([`start_type_names`]) has answered. Until then, and for extensions Windows has no name for,
/// the built-in name. When Iris's language is not Windows' display language ([`set_windows_language`])
/// extensions in the built-in table keep the built-in, translated name.
pub fn type_label(entry: &Entry) -> String {
    match entry.kind {
        EntryKind::Dir => return t!("type.folder").into_owned(),
        EntryKind::Link { is_dir: true } => return t!("type.folder_link").into_owned(),
        _ => {}
    }
    let ext = entry.extension();
    if ext.is_empty() {
        return t!("type.file").into_owned();
    }
    let known = known_type(ext);
    let allow_system = if known.is_some() {
        windows_names_apply()
    } else {
        // When Windows' display language is known and differs from Iris's UI language, skip
        // OS-localized registry type names (e.g. Chinese names while Iris is in English) so the
        // Type column stays in the chosen UI language.
        WINDOWS_LANGUAGE
            .lock()
            .as_deref()
            .is_none_or(|win| win == &*rust_i18n::locale())
    };
    if allow_system && let Some(name) = system_type_name(ext) {
        return name.to_string();
    }
    if let Some(key) = known {
        return t!(key).into_owned();
    }
    t!("type.ext_file", ext = ext.to_uppercase()).into_owned()
}

/// Type names Windows gave, per extension (`None`: it has no usable one), for one UI language.
#[derive(Default)]
struct SystemNames {
    locale: String,
    names: HashMap<String, Option<Arc<str>>>,
    /// Extensions already sent to the lookup thread.
    asked: HashSet<String>,
}

impl SystemNames {
    /// Forgets the names when the UI language changed since they were stored.
    fn follow_language(&mut self) {
        let locale = rust_i18n::locale();
        if *locale != *self.locale {
            self.locale = locale.to_string();
            self.names.clear();
            self.asked.clear();
            NAMES_VERSION.fetch_add(1, Ordering::Relaxed);
            self.ask_known();
        }
    }

    /// Asks the lookup thread for every extension of the built-in table, so the names are there
    /// before the first list needs them. Only when Windows' names are used for them.
    fn ask_known(&mut self) {
        let Some(ask) = ASK.get() else { return };
        let windows = WINDOWS_LANGUAGE.lock().clone();
        self.ask_known_to(ask, windows.as_deref());
    }

    /// [`Self::ask_known`] with the channel and Windows' language given.
    fn ask_known_to(&mut self, ask: &flume::Sender<String>, windows: Option<&str>) {
        if !names_apply(&self.locale, windows) {
            return;
        }
        for ext in KNOWN_EXTENSIONS {
            if self.asked.insert((*ext).to_owned()) {
                let _ = ask.send((*ext).to_owned());
            }
        }
    }
}

/// The language Windows shows its names in, as one of Iris's locales; `None` when it is none of
/// them (Iris then keeps its own names for the built-in table).
static WINDOWS_LANGUAGE: Mutex<Option<String>> = Mutex::new(None);

/// Tells the type names which language Windows' own names are in. Windows' names replace the
/// built-in ones only when Iris's UI language is the same, so a Traditional Chinese UI on an
/// English Windows keeps reading Chinese.
pub fn set_windows_language(language: Option<&str>) {
    *WINDOWS_LANGUAGE.lock() = language.map(str::to_owned);
    let mut state = SYSTEM_NAMES.lock();
    state.follow_language();
    state.ask_known();
    drop(state);
    NAMES_VERSION.fetch_add(1, Ordering::Relaxed);
}

/// Whether Windows' names are used for the built-in table: the UI language is Windows' language.
fn names_apply(ui: &str, windows: Option<&str>) -> bool {
    windows == Some(ui)
}

fn windows_names_apply() -> bool {
    names_apply(&rust_i18n::locale(), WINDOWS_LANGUAGE.lock().as_deref())
}

static SYSTEM_NAMES: LazyLock<Mutex<SystemNames>> = LazyLock::new(Mutex::default);
/// Requests to the lookup thread; unset until [`start_type_names`].
static ASK: OnceLock<flume::Sender<String>> = OnceLock::new();
/// Bumped whenever a name arrives or the language changes; texts cached under an older one are
/// stale.
static NAMES_VERSION: AtomicU32 = AtomicU32::new(0);

/// Version of the known system type names (see [`type_label`]).
pub fn type_names_version() -> u32 {
    NAMES_VERSION.load(Ordering::Relaxed)
}

/// Tells the type names the UI language changed, so [`type_names_version`] moves now and views
/// sorted by type are ordered again at once, not when a type text is next asked for.
pub fn language_changed() {
    SYSTEM_NAMES.lock().follow_language();
}

/// The name for `ext` if Windows gave one; otherwise asks the lookup thread (once) and `None`.
fn system_type_name(ext: &str) -> Option<Arc<str>> {
    let mut state = SYSTEM_NAMES.lock();
    state.follow_language();
    if let Some(known) = state.names.get(ext) {
        return known.clone();
    }
    if let Some(ask) = ASK.get()
        && state.asked.insert(ext.to_owned())
    {
        let _ = ask.send(ext.to_owned());
    }
    drop(state);
    None
}

/// Records what Windows said the type name of `ext` is (`raw`, `None`: nothing). Names that are
/// not friendly (see [`friendly_type_name`]) count as none. Public for the tests of other crates.
pub fn set_type_name(ext: &str, raw: Option<&str>) {
    let name = raw.and_then(|raw| friendly_type_name(ext, raw));
    let mut state = SYSTEM_NAMES.lock();
    state.follow_language();
    state.names.insert(ext.to_owned(), name.map(Arc::from));
    drop(state);
    NAMES_VERSION.fetch_add(1, Ordering::Relaxed);
}

/// `raw` as a type name, unless it is no name: Windows answers with the registered ProgID
/// ("Word.Document.12", no spaces and a dot) when the program is not installed, or with the
/// extension itself.
pub fn friendly_type_name(ext: &str, raw: &str) -> Option<String> {
    let raw = raw.trim();
    let progid_like = !raw.contains(char::is_whitespace) && raw.contains('.');
    let is_ext = raw.eq_ignore_ascii_case(ext) || raw.eq_ignore_ascii_case(&format!(".{ext}"));
    (!raw.is_empty() && !progid_like && !is_ext).then(|| raw.to_owned())
}

/// Starts the thread that asks `source` for the type name of each extension [`type_label`] needs
/// (Windows' friendly name; it never touches a file), so the UI thread never waits for it.
/// `changed` runs after names arrived.
pub fn start_type_names(
    source: impl Fn(&str) -> Option<String> + Send + 'static,
    changed: impl Fn() + Send + 'static,
) {
    let (tx, rx) = flume::unbounded::<String>();
    if ASK.set(tx).is_err() {
        return;
    }
    {
        let mut state = SYSTEM_NAMES.lock();
        state.follow_language();
        state.ask_known();
    }
    let spawned = std::thread::Builder::new()
        .name("type-names".into())
        .spawn(move || {
            while let Ok(ext) = rx.recv() {
                set_type_name(&ext, source(&ext).as_deref());
                while let Ok(ext) = rx.try_recv() {
                    set_type_name(&ext, source(&ext).as_deref());
                }
                changed();
            }
        });
    if let Err(e) = spawned {
        log::warn!("type name thread: {e}");
    }
}

/// Every extension [`known_type`] has a name for (a test keeps the two in step); these are looked
/// up in the background at startup.
const KNOWN_EXTENSIONS: &[&str] = &[
    "txt", "log", "md", "exe", "msi", "dll", "lnk", "url", "bat", "cmd", "ps1", "zip", "7z", "rar",
    "jpg", "jpeg", "png", "gif", "webp", "svg", "ico", "mp3", "wav", "flac", "mp4", "mkv", "mov",
    "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "csv", "json", "xml", "html", "htm", "rs",
    "py", "js", "ts", "toml", "yaml", "yml", "iso",
];

/// Translation key for an extension (`type.*` in `locales/core.yml`).
fn known_type(ext: &str) -> Option<&'static str> {
    Some(match ext {
        "txt" | "log" => "type.text",
        "md" => "type.markdown",
        "exe" => "type.exe",
        "msi" => "type.msi",
        "dll" => "type.dll",
        "lnk" => "type.lnk",
        "url" => "type.url",
        "bat" | "cmd" => "type.batch",
        "ps1" => "type.ps1",
        "zip" => "type.zip",
        "7z" => "type.7z",
        "rar" => "type.rar",
        "jpg" | "jpeg" => "type.jpeg",
        "png" => "type.png",
        "gif" => "type.gif",
        "webp" => "type.webp",
        "svg" => "type.svg",
        "ico" => "type.ico",
        "mp3" => "type.mp3",
        "wav" => "type.wav",
        "flac" => "type.flac",
        "mp4" => "type.mp4",
        "mkv" => "type.mkv",
        "mov" => "type.mov",
        "pdf" => "type.pdf",
        "doc" | "docx" => "type.word",
        "xls" | "xlsx" => "type.excel",
        "ppt" | "pptx" => "type.powerpoint",
        "csv" => "type.csv",
        "json" => "type.json",
        "xml" => "type.xml",
        "html" | "htm" => "type.html",
        "rs" => "type.rust",
        "py" => "type.python",
        "js" => "type.javascript",
        "ts" => "type.typescript",
        "toml" => "type.toml",
        "yaml" | "yml" => "type.yaml",
        "iso" => "type.iso",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str) -> Entry {
        Entry::new(name, EntryKind::File, 1, None, 0)
    }

    /// Switching language moves the version at once (views re-sort by the new texts), not only
    /// when a text is next asked for.
    #[test]
    fn language_switch_moves_the_names_version() {
        rust_i18n::set_locale("en");
        language_changed();
        let before = type_names_version();
        language_changed();
        assert_eq!(
            type_names_version(),
            before,
            "same language: nothing changes"
        );
        rust_i18n::set_locale("zh-TW");
        language_changed();
        assert_ne!(type_names_version(), before);
        rust_i18n::set_locale("en");
    }

    #[test]
    fn friendly_names_reject_progids_and_the_extension() {
        let ok = |raw| friendly_type_name("dwg", raw);
        assert_eq!(ok("AutoCAD Drawing").as_deref(), Some("AutoCAD Drawing"));
        assert_eq!(
            ok(" Word 97-2003.doc ").as_deref(),
            Some("Word 97-2003.doc")
        );
        assert_eq!(ok("Word.Document.12"), None, "a ProgID");
        assert_eq!(ok("DWG"), None);
        assert_eq!(ok(".dwg"), None);
        assert_eq!(ok(""), None);
    }

    /// Built-in names win; others show Windows' name once known, else the built-in "XYZ File".
    #[test]
    fn type_label_decides_between_table_windows_and_fallback() {
        rust_i18n::set_locale("en");
        assert_eq!(type_label(&file("a.dwg")), "DWG File");
        set_type_name("dwg", Some("AutoCAD Drawing"));
        set_type_name("txt", Some("Something Else"));
        assert_eq!(type_label(&file("a.dwg")), "AutoCAD Drawing");
        assert_eq!(
            type_label(&file("a.txt")),
            "Text Document",
            "built-in table while Windows' language is unknown"
        );
        set_type_name("qqq", Some("Qqq.Document.3"));
        assert_eq!(type_label(&file("a.qqq")), "QQQ File", "ProgID rejected");
        set_type_name("rrr", None);
        assert_eq!(type_label(&file("a.rrr")), "RRR File");
    }

    /// Windows' name wins for the built-in table only when the UI language is Windows' language.
    #[test]
    fn windows_names_replace_built_in_ones_only_in_its_language() {
        rust_i18n::set_locale("en");
        language_changed();
        set_type_name("iso", Some("Disc Image File"));
        set_windows_language(Some("en"));
        assert_eq!(type_label(&file("a.iso")), "Disc Image File");
        set_windows_language(Some("zh-TW"));
        assert_eq!(type_label(&file("a.iso")), "Disc Image", "other language");
        set_windows_language(None);
        assert_eq!(type_label(&file("a.iso")), "Disc Image", "unknown language");
        assert!(names_apply("en", Some("en")));
        assert!(!names_apply("zh-TW", Some("en")));
        assert!(!names_apply("en", None));
    }

    /// Asking for the built-in table happens once per language, only when Windows' names apply,
    /// and a language change starts over (the cache is per UI language).
    #[test]
    fn known_extensions_are_asked_once_per_language() {
        let (tx, rx) = flume::unbounded::<String>();
        let mut state = SystemNames {
            locale: "en".into(),
            ..SystemNames::default()
        };
        state.ask_known_to(&tx, Some("zh-TW"));
        assert_eq!(rx.try_iter().count(), 0, "languages differ: nothing asked");
        state.ask_known_to(&tx, Some("en"));
        assert_eq!(rx.try_iter().count(), KNOWN_EXTENSIONS.len());
        state.ask_known_to(&tx, Some("en"));
        assert_eq!(rx.try_iter().count(), 0, "already asked");
        state.asked.clear();
        state.ask_known_to(&tx, Some("en"));
        assert_eq!(
            rx.try_iter().count(),
            KNOWN_EXTENSIONS.len(),
            "new language"
        );
    }

    #[test]
    fn known_extension_list_matches_the_table() {
        for ext in KNOWN_EXTENSIONS {
            assert!(known_type(ext).is_some(), "{ext}");
        }
        let unique: HashSet<_> = KNOWN_EXTENSIONS.iter().collect();
        assert_eq!(unique.len(), KNOWN_EXTENSIONS.len());
    }

    /// The lookup runs on its own thread, once per extension; the label shows the built-in name
    /// until the answer arrives.
    #[test]
    fn names_are_looked_up_off_the_calling_thread() {
        rust_i18n::set_locale("en");
        let caller = std::thread::current().id();
        let (asked_tx, asked_rx) = flume::unbounded::<(String, bool)>();
        let (changed_tx, changed_rx) = flume::unbounded::<()>();
        start_type_names(
            move |ext| {
                let _ = asked_tx.send((ext.to_owned(), std::thread::current().id() != caller));
                Some("AutoCAD Drawing".to_owned())
            },
            move || {
                let _ = changed_tx.send(());
            },
        );
        let before = type_names_version();
        assert_eq!(type_label(&file("a.dwg")), "DWG File");
        changed_rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        assert_eq!(type_label(&file("c.dwg")), "AutoCAD Drawing");
        assert_ne!(type_names_version(), before);
        // Other tests may have made the built-in table asked too; only dwg is of interest.
        let asked: Vec<_> = asked_rx
            .try_iter()
            .filter(|(ext, _)| ext == "dwg")
            .collect();
        assert_eq!(asked, [("dwg".to_owned(), true)]);
    }

    #[test]
    fn sizes() {
        // Base 1000: the same byte count gives a larger number.
        assert_eq!(format_size_base(999, true), "999 B");
        assert_eq!(format_size_base(1000, true), "1.0 KB");
        assert_eq!(format_size_base(1536, true), "1.5 KB");
        assert_eq!(format_size_base(50 * 1024 * 1024, true), "52 MB");
        assert_eq!(format_size_base(1536, false), "1.5 KB");
        assert_eq!(format_size(0), "0 B");
        assert_eq!(format_size(1023), "1023 B");
        assert_eq!(format_size(1536), "1.5 KB");
        assert_eq!(format_size(50 * 1024 * 1024), "50 MB");
        assert_eq!(format_size_with(0, SizeFormat::AlwaysKb), "0 KB");
        assert_eq!(format_size_with(1, SizeFormat::AlwaysKb), "1 KB");
        assert_eq!(format_size_with(1024, SizeFormat::AlwaysKb), "1 KB");
        assert_eq!(format_size_with(1025, SizeFormat::AlwaysKb), "2 KB");
        assert_eq!(
            format_size_with(50 * 1024 * 1024, SizeFormat::AlwaysKb),
            "51,200 KB"
        );
    }

    #[test]
    fn iso_8601_formats_and_week_dates() {
        let local = DateTimeParts {
            year: 2026,
            month: 12,
            day: 6,
            hour: 19,
            minute: 48,
            second: 30,
        };
        let utc = DateTimeParts {
            year: 2026,
            month: 12,
            day: 6,
            hour: 10,
            minute: 48,
            second: 30,
        };
        assert_eq!(
            format_iso_time(local, utc, 9 * 3600, DateTimeFormat::IsoLocal),
            "2026-12-06 19:48:30"
        );
        assert_eq!(
            format_iso_time(local, utc, 9 * 3600, DateTimeFormat::IsoExtended),
            "2026-12-06T19:48:30"
        );
        assert_eq!(
            format_iso_time(local, utc, 9 * 3600, DateTimeFormat::IsoOffset),
            "2026-12-06T19:48:30+09:00"
        );
        assert_eq!(
            format_iso_time(local, utc, 9 * 3600, DateTimeFormat::IsoUtc),
            "2026-12-06T10:48:30Z"
        );
        assert_eq!(
            format_iso_time(local, utc, 9 * 3600, DateTimeFormat::IsoWeek),
            "2026-W49-7 19:48:30"
        );
        assert_eq!(
            format_iso_time(local, utc, 9 * 3600, DateTimeFormat::IsoOrdinal),
            "2026-340 19:48:30"
        );
        // ISO week year edge case: 2021-01-01 belongs to 2020-W53-5.
        assert_eq!(iso_week_date(2021, 1, 1), (2020, 53, 5));
    }

    #[test]
    fn counts() {
        assert_eq!(format_count(5), "5");
        assert_eq!(format_count(50000), "50,000");
        assert_eq!(format_count(1234567), "1,234,567");
    }

    #[test]
    fn hex_round_trips() {
        let bytes = [0u8, 1, 15, 16, 127, 128, 254, 255];
        assert_eq!(hex(&bytes), "00010f107f80feff");
        assert_eq!(hex(&[]), "");
        assert_eq!(from_hex(&hex(&bytes)).as_deref(), Some(&bytes[..]));
        assert_eq!(from_hex("ABcd").as_deref(), Some(&[0xab, 0xcd][..]));
        assert_eq!(from_hex("").as_deref(), Some(&[][..]));
        assert_eq!(from_hex("abc"), None);
        assert_eq!(from_hex("zz"), None);
        // `u8::from_str_radix` would take a sign.
        assert_eq!(from_hex("+f"), None);
    }
}
