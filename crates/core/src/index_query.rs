//! Query syntax for global search (close to Everything):
//!
//! | Syntax | Meaning |
//! |---|---|
//! | `report` | name match: as typed first, fuzzy (`rprt` finds report) only on request, see [`NameMatch`] |
//! | `'report` | as typed only (no similar results) |
//! | `docs\report` | last segment matches the name, the rest the containing folder |
//! | `ext:pdf`, `ext:pdf;docx`, `*.pdf` | extension |
//! | `size:>10mb`, `size:<1kb`, `size:1mb..10mb`, `size:large` | size (files only); `empty` `tiny` `small` `medium` `large` `huge` `gigantic` as in Everything |
//! | `dm:today`, `dm:yesterday`, `dm:thisweek`, `dm:thismonth`, `dm:thisyear` | modified date (local time; UI-language words also work, see `locales/core.yml`) |
//! | `dm:7d`, `dm:24h`, `dm:2w` | last N days / hours / weeks |
//! | `dm:2026`, `dm:2026-11`, `dm:2026-11-08`, `dm:>2026-01-01`, `dm:2026-01..2026-03` | date range |
//! | `file:`, `folder:` | files only / folders only |
//! | `type:image`, `type:document;video` | file type ([`TypeFilter`]; `type:folder` is folders only) |
//! | `content:invoice`, `content:"due date"` | text inside files (this folder and subfolders only) |
//! | `+term`, `+"exact phrase"`, `"exact phrase"` | required substring (spaces preserved inside quotes) |
//! | `-term`, `-"exact phrase"`, `-ext:tmp`, `-*.tmp` | exclude matching names or extensions |
//! | `a|b`, `"foo bar"|baz` | match any alternative |
//! | `report_202?.pdf`, `IMG_*.jpg` | wildcard (`*` = any chars, `?` = single char) |
//! | `/regex/`, `/regex/c`, `-/regex/`, `regex:pat` | regular expression (`c` = case-sensitive; default ignore-case) |
//!
//! Unknown `xxx:` is treated as part of the name. With filters but no name, results are
//! listed newest first. Quotes keep spaces inside one term. Pure computation, no file system
//! access.
//!
//! The search box's filter chips edit the text through [`set_facet`] and read it back with
//! [`type_state`] and friends, so the typed syntax and the chips are always one model.

use std::sync::Arc;

use crate::filetype::{EXT_MAX, FileKind, ext_lowercase, kind_for_extension};
use crate::regex::{CompiledRegex, glob_to_regex_pattern, parse_regex};
use crate::sort::{SearchColumn, SearchSort};
use crate::time::{civil_from_days, days_from_civil};

/// Clock for date parsing: current time and time zone (from the system in the app, fixed in tests).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Clock {
    /// Unix seconds.
    pub now: i64,
    /// Seconds local time is ahead of UTC (+28800 for UTC+8).
    pub utc_offset: i64,
}

/// Item type restriction from `file:` / `folder:`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Files only (also implied by a size filter).
    File,
    /// Folders only.
    Folder,
}

/// File type group for `type:` (and the Type chip).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TypeFilter {
    /// Folders.
    Folder,
    /// Documents: PDF, word processor, spreadsheet, slides and plain text.
    Document,
    /// Images.
    Image,
    /// Audio.
    Audio,
    /// Video.
    Video,
    /// Compressed archives and disk images.
    Archive,
    /// Source code, markup and config files.
    Code,
    /// Programs and installers.
    Executable,
}

mod software;
pub use software::SoftwareFormat;

/// One alternative in a file-format filter group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileFormat {
    /// One of Iris's file categories.
    Category(TypeFilter),
    /// Formats used in a kind of software.
    Software(SoftwareFormat),
    /// A lowercase extension, without the dot.
    Extension(String),
}

impl FileFormat {
    /// Maximum number of distinct alternatives in a format group.
    pub const LIMIT: usize = 5;

    /// Normalizes a user-entered extension, with an optional dot or wildcard prefix.
    pub fn extension(input: &str) -> Option<Self> {
        let input = input.trim();
        let ext = input
            .strip_prefix("*.")
            .or_else(|| input.strip_prefix('.'))
            .unwrap_or(input)
            .to_lowercase();
        if ext.is_empty()
            || ext.len() > 32
            || !ext
                .chars()
                .all(|ch| ch.is_alphanumeric() || matches!(ch, '-' | '_' | '+'))
        {
            return None;
        }
        Some(Self::Extension(ext))
    }

    fn parse(value: &str) -> Option<Self> {
        if value.starts_with('.') {
            Self::extension(value)
        } else {
            let value = value.to_ascii_lowercase();
            if let Some(software) = value.strip_prefix("software-") {
                SoftwareFormat::parse(software).map(Self::Software)
            } else {
                TypeFilter::parse(&value)
                    .filter(|kind| *kind != TypeFilter::Folder)
                    .map(Self::Category)
            }
        }
    }

    /// Whether a file name belongs to this format, without accessing the file.
    pub fn accepts(&self, name: &str) -> bool {
        match self {
            Self::Category(kind) => kind.accepts(name, false),
            Self::Software(kind) => kind.accepts(name),
            Self::Extension(ext) => name.rsplit_once('.').is_some_and(|(stem, suffix)| {
                !stem.is_empty()
                    && (suffix.eq_ignore_ascii_case(ext)
                        || (!suffix.is_ascii() && suffix.to_lowercase() == *ext))
            }),
        }
    }
}

impl TypeFilter {
    /// Every type, in chip order.
    pub const ALL: [Self; 8] = [
        Self::Folder,
        Self::Document,
        Self::Image,
        Self::Audio,
        Self::Video,
        Self::Archive,
        Self::Code,
        Self::Executable,
    ];

    /// Keyword written after `type:`.
    pub const fn keyword(self) -> &'static str {
        match self {
            Self::Folder => "folder",
            Self::Document => "document",
            Self::Image => "image",
            Self::Audio => "audio",
            Self::Video => "video",
            Self::Archive => "archive",
            Self::Code => "code",
            Self::Executable => "app",
        }
    }

    fn parse(word: &str) -> Option<Self> {
        Some(match word {
            "folder" | "folders" | "dir" => Self::Folder,
            "document" | "documents" | "doc" | "docs" => Self::Document,
            "image" | "images" | "picture" | "pictures" | "pic" | "photo" => Self::Image,
            "audio" | "music" | "sound" => Self::Audio,
            "video" | "videos" | "movie" => Self::Video,
            "archive" | "archives" | "zip" | "compressed" => Self::Archive,
            "code" | "source" => Self::Code,
            "app" | "apps" | "exe" | "program" | "executable" => Self::Executable,
            _ => return None,
        })
    }

    /// Whether a file of this category belongs to the group (folders are checked separately).
    const fn has(self, kind: FileKind) -> bool {
        matches!(
            (self, kind),
            (
                Self::Document,
                FileKind::Pdf
                    | FileKind::Document
                    | FileKind::Spreadsheet
                    | FileKind::Presentation
                    | FileKind::Text
            ) | (Self::Image, FileKind::Image)
                | (Self::Audio, FileKind::Audio)
                | (Self::Video, FileKind::Video)
                | (Self::Archive, FileKind::Archive | FileKind::DiskImage)
                | (Self::Code, FileKind::Code)
                | (Self::Executable, FileKind::Executable)
        )
    }

    fn accepts(self, name: &str, is_dir: bool) -> bool {
        if self == Self::Folder || is_dir {
            return self == Self::Folder && is_dir;
        }
        let ext = match name.rfind('.') {
            Some(at) if at > 0 => &name[at + 1..],
            _ => "",
        };
        let mut buf = [0; EXT_MAX];
        self.has(kind_for_extension(ext_lowercase(ext, &mut buf)))
    }
}

/// One name-matching rule parsed from search operators (`+term`, `-term`, `"exact phrase"`,
/// `a|b`, `*`/`?` wildcards, `/regex/`, or `regex:pattern`).
#[derive(Clone, Debug)]
pub enum NameRule {
    /// Name must contain this lowercase substring (case-insensitive).
    Contains(String),
    /// Name must NOT contain this lowercase substring (case-insensitive).
    NotContains(String),
    /// Name must match this regular expression.
    Regex {
        /// Original pattern string (used for equality checks).
        pattern: String,
        /// Whether matching is case-sensitive.
        case_sensitive: bool,
        /// Compiled regular expression.
        compiled: Arc<CompiledRegex>,
    },
    /// Name must NOT match this regular expression.
    NotRegex {
        /// Original pattern string (used for equality checks).
        pattern: String,
        /// Whether matching is case-sensitive.
        case_sensitive: bool,
        /// Compiled regular expression.
        compiled: Arc<CompiledRegex>,
    },
    /// Malformed regex while typing (matches nothing until corrected).
    InvalidRegex(String),
    /// At least one branch must match (`a|b`).
    Or(Vec<Self>),
}

impl PartialEq for NameRule {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Contains(a), Self::Contains(b))
            | (Self::NotContains(a), Self::NotContains(b))
            | (Self::InvalidRegex(a), Self::InvalidRegex(b)) => a == b,
            (
                Self::Regex {
                    pattern: pa,
                    case_sensitive: ca,
                    ..
                },
                Self::Regex {
                    pattern: pb,
                    case_sensitive: cb,
                    ..
                },
            )
            | (
                Self::NotRegex {
                    pattern: pa,
                    case_sensitive: ca,
                    ..
                },
                Self::NotRegex {
                    pattern: pb,
                    case_sensitive: cb,
                    ..
                },
            ) => pa == pb && ca == cb,
            (Self::Or(a), Self::Or(b)) => a == b,
            _ => false,
        }
    }
}

impl Eq for NameRule {}

impl NameRule {
    /// Whether `name` satisfies this rule.
    pub fn matches(&self, name: &str) -> bool {
        match self {
            Self::Contains(needle) => contains_case_insensitive(name, needle),
            Self::NotContains(needle) => !contains_case_insensitive(name, needle),
            Self::Regex { compiled, .. } => compiled.is_match(name),
            Self::NotRegex { compiled, .. } => !compiled.is_match(name),
            Self::InvalidRegex(_) => false,
            Self::Or(branches) => branches.iter().any(|b| b.matches(name)),
        }
    }

    /// Whether an item with real `name` and optional localized `shown_name` satisfies this rule.
    pub fn matches_either(&self, name: &str, shown_name: &str) -> bool {
        if name == shown_name {
            return self.matches(name);
        }
        match self {
            Self::NotContains(_) | Self::NotRegex { .. } => {
                self.matches(name) && self.matches(shown_name)
            }
            _ => self.matches(name) || self.matches(shown_name),
        }
    }
}

/// Parsed global search input: name text plus filters (see the module docs).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Query {
    /// Name for fuzzy matching (may contain `folder\`).
    pub text: String,
    /// Extensions, lowercase without the dot.
    pub ext: Vec<String>,
    /// Excluded extensions (`-ext:tmp`, `-*.tmp`), lowercase without the dot.
    pub exclude_ext: Vec<String>,
    /// Size range in bytes, inclusive.
    pub size: Option<(u64, u64)>,
    /// Modified time [start, end) in Unix seconds.
    pub modified: Option<(i64, i64)>,
    /// Restrict to files or folders.
    pub kind: Option<Kind>,
    /// File type groups from `type:` (any of them).
    pub types: Vec<TypeFilter>,
    /// Excluded file type groups (`-type:image`).
    pub exclude_types: Vec<TypeFilter>,
    /// Alternative file formats. This group intersects with other query conditions.
    pub formats: Vec<FileFormat>,
    /// Name rules from `+`, `-`, `"..."`, `|`, `*`/`?`, and `/regex/` / `regex:`.
    pub rules: Vec<NameRule>,
    /// Text to find inside files (`content:`); may be empty while still being typed.
    pub content: Option<String>,
    /// How the name text matches (not part of the typed text; [`Self::parse`] gives
    /// [`NameMatch::Any`]).
    pub names: NameMatch,
    /// Which of the matches are listed when there are more than asked for (not part of the typed
    /// text either; [`Self::parse`] gives [`BestBy::Match`]).
    pub best: BestBy,
}

/// Which matches a search lists when there are more than it was asked for. Results put in the order
/// of a column have to be picked by it too: sorting the best matching ones by date afterwards
/// leaves out newer files that match no worse.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BestBy {
    /// How well the name matches; without a name (filters only) the newest.
    #[default]
    Match,
    /// The latest modified.
    Newest,
    /// The earliest modified.
    Oldest,
    /// The largest.
    Largest,
    /// The smallest.
    Smallest,
}

impl BestBy {
    pub(crate) fn rank_match(self, score: u32, modified: u32, size: impl FnOnce() -> u64) -> u64 {
        if self == Self::Match {
            return u64::from(score);
        }
        self.place(modified, if self.by_size() { size() } else { 0 })
            .unwrap_or_else(|| u64::from(score))
    }

    /// Where an item comes among the matches, larger first; `None` for [`Self::Match`].
    /// `modified` is Unix seconds.
    #[inline]
    pub(crate) fn place(self, modified: u32, size: u64) -> Option<u64> {
        match self {
            Self::Match => None,
            Self::Newest => Some(u64::from(modified)),
            Self::Oldest => Some(u64::from(u32::MAX - modified)),
            Self::Largest => Some(size),
            Self::Smallest => Some(u64::MAX - size),
        }
    }

    /// Whether the dates decide what is listed.
    pub const fn by_date(self) -> bool {
        matches!(self, Self::Newest | Self::Oldest)
    }

    /// Whether the sizes decide what is listed.
    pub const fn by_size(self) -> bool {
        matches!(self, Self::Largest | Self::Smallest)
    }
}

impl From<Option<SearchSort>> for BestBy {
    /// What to pick for results in the order of `sort`. Names and folders have no value to pick
    /// by in passing, so those order the best matches.
    fn from(sort: Option<SearchSort>) -> Self {
        match sort {
            Some(SearchSort {
                column: SearchColumn::Modified,
                ascending,
            }) => {
                if ascending {
                    Self::Oldest
                } else {
                    Self::Newest
                }
            }
            Some(SearchSort {
                column: SearchColumn::Size,
                ascending,
            }) => {
                if ascending {
                    Self::Smallest
                } else {
                    Self::Largest
                }
            }
            _ => Self::Match,
        }
    }
}

/// What a query wants beside its text: how names match, and which matches when there are too many.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Wanted {
    /// See [`Query::names`].
    pub names: NameMatch,
    /// See [`Query::best`].
    pub best: BestBy,
}

impl From<NameMatch> for Wanted {
    fn from(names: NameMatch) -> Self {
        Self {
            names,
            best: BestBy::Match,
        }
    }
}

/// How a search matches the name text (#396). Searches list the names that have the text as
/// typed ([`Self::Exact`]); the ones that only have its letters in order ([`Self::Similar`])
/// are looked for only when asked, or when nothing matches as typed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum NameMatch {
    /// Fuzzy, exact matches included (the filter of this folder and Ctrl+T).
    #[default]
    Any,
    /// As typed: every term appears in the name as it was typed.
    Exact,
    /// Fuzzy matches that aren't [`Self::Exact`] ones.
    Similar,
}

const DAY: i64 = 86_400;
const KB: u64 = 1024;

impl Query {
    /// Parses `input`; unrecognized `xxx:` tokens stay part of the name text.
    pub fn parse(input: &str, clock: Clock) -> Self {
        let mut q = Self::default();
        let mut text: Vec<&str> = Vec::new();
        for (_, token) in tokens(input) {
            if !q.apply_filter(token, clock) && !q.apply_name_rule(token) {
                text.push(token);
            }
        }
        q.text = text.join(" ");
        // Size only makes sense for files (folder sizes are not in the listing).
        if q.size.is_some() && q.kind.is_none() {
            q.kind = Some(Kind::File);
        }
        q
    }

    /// Parses only name operator rules (`+`, `-`, `"..."`, `|`, `*`/`?`, `/regex/`) from `input`,
    /// leaving plain/fuzzy tokens in the returned remaining text. Used by [`crate::filter::filter_entries`].
    pub fn parse_name_rules(input: &str) -> (Vec<NameRule>, String) {
        let mut q = Self::default();
        let mut text: Vec<&str> = Vec::new();
        for (_, token) in tokens(input) {
            if !q.apply_name_rule(token) {
                text.push(token);
            }
        }
        (q.rules, text.join(" "))
    }

    /// Whether any structured facet filter (`ext:`, `size:`, `dm:`, `file:`, `folder:`, `type:`)
    /// is set — excludes pure name rules so path detection (`Ctrl+T`) is unaffected.
    const fn has_structured_filters(&self) -> bool {
        !self.ext.is_empty()
            || !self.exclude_ext.is_empty()
            || self.size.is_some()
            || self.modified.is_some()
            || self.kind.is_some()
            || !self.types.is_empty()
            || !self.exclude_types.is_empty()
            || !self.formats.is_empty()
    }

    /// Whether any filter (extension, size, date, kind, type, or name rule) is set. Content
    /// search (`content:`) is not one of them; see [`Self::content_needle`].
    pub const fn has_filters(&self) -> bool {
        self.has_structured_filters() || !self.rules.is_empty()
    }

    /// Text to search for inside files: `content:` with something after it.
    pub fn content_needle(&self) -> Option<&str> {
        self.content.as_deref().filter(|c| !c.trim().is_empty())
    }

    /// No name text, no filters and no content text; searching it returns no hits.
    pub fn is_empty(&self) -> bool {
        self.text.is_empty() && !self.has_filters() && self.content_needle().is_none()
    }

    /// Same filters and content text (everything except the name text).
    pub fn same_filters(&self, other: &Self) -> bool {
        self.ext == other.ext
            && self.exclude_ext == other.exclude_ext
            && self.size == other.size
            && self.modified == other.modified
            && self.kind == other.kind
            && self.types == other.types
            && self.exclude_types == other.exclude_types
            && self.formats == other.formats
            && self.rules == other.rules
            && self.content_needle() == other.content_needle()
    }

    /// Whether an item passes the filters and name rules (fuzzy name matching not included).
    /// `modified` is Unix seconds, 0 if unknown.
    pub fn accepts(&self, name: &str, is_dir: bool, size: u64, modified: i64) -> bool {
        self.accepts_with_shown(name, name, is_dir, size, modified)
    }

    /// Like [`Self::accepts`], also checking localized `shown_name` against name rules.
    pub fn accepts_with_shown(
        &self,
        name: &str,
        shown_name: &str,
        is_dir: bool,
        size: u64,
        modified: i64,
    ) -> bool {
        match self.kind {
            Some(Kind::File) if is_dir => return false,
            Some(Kind::Folder) if !is_dir => return false,
            _ => {}
        }
        if !self.ext.is_empty() {
            let ext = match name.rfind('.') {
                Some(at) if at > 0 && !is_dir => &name[at + 1..],
                _ => return false,
            };
            if !self.ext.iter().any(|e| e.eq_ignore_ascii_case(ext)) {
                return false;
            }
        }
        if !self.exclude_ext.is_empty()
            && !is_dir
            && let Some(at) = name.rfind('.')
            && at > 0
            && self
                .exclude_ext
                .iter()
                .any(|e| e.eq_ignore_ascii_case(&name[at + 1..]))
        {
            return false;
        }
        if let Some((lo, hi)) = self.size
            && !(lo..=hi).contains(&size)
        {
            return false;
        }
        if let Some((lo, hi)) = self.modified
            && (modified == 0 || !(lo..hi).contains(&modified))
        {
            return false;
        }
        if !self.types.is_empty() && !self.types.iter().any(|t| t.accepts(name, is_dir)) {
            return false;
        }
        if !self.formats.is_empty()
            && (is_dir || !self.formats.iter().any(|format| format.accepts(name)))
        {
            return false;
        }
        if !self.exclude_types.is_empty()
            && self.exclude_types.iter().any(|t| t.accepts(name, is_dir))
        {
            return false;
        }
        if !self
            .rules
            .iter()
            .all(|rule| rule.matches_either(name, shown_name))
        {
            return false;
        }
        // Folders have no contents to search.
        !(is_dir && self.content_needle().is_some())
    }

    fn apply_filter(&mut self, token: &str, clock: Clock) -> bool {
        // *.pdf
        if let Some(ext) = token.strip_prefix("*.")
            && !ext.is_empty()
            && !ext.contains(['*', '?', '.', '\\', '/'])
        {
            self.ext.push(ext.to_lowercase());
            return true;
        }
        let Some((key, value)) = token.split_once(':') else {
            return false;
        };
        match key.to_ascii_lowercase().as_str() {
            "ext" if !value.is_empty() => {
                self.ext.extend(
                    value
                        .split([';', ','])
                        .map(|e| e.trim_start_matches('.').to_lowercase())
                        .filter(|e| !e.is_empty()),
                );
                true
            }
            "size" => match parse_size_filter(value) {
                Some(range) => {
                    self.size = Some(range);
                    true
                }
                None => false,
            },
            "dm" | "datemodified" => match parse_date_filter(value, clock) {
                Some(range) => {
                    self.modified = Some(range);
                    true
                }
                None => false,
            },
            "file" if value.is_empty() => {
                self.kind = Some(Kind::File);
                true
            }
            "folder" if value.is_empty() => {
                self.kind = Some(Kind::Folder);
                true
            }
            "type" if !value.is_empty() => {
                let types: Option<Vec<TypeFilter>> = value
                    .split([';', ','])
                    .filter(|t| !t.is_empty())
                    .map(|t| TypeFilter::parse(&t.to_ascii_lowercase()))
                    .collect();
                match types {
                    Some(types) if !types.is_empty() => {
                        self.types.extend(types);
                        true
                    }
                    _ => false,
                }
            }
            "content" => {
                self.content = Some(value.replace('"', ""));
                true
            }
            "format" => {
                let Some(formats) = parse_file_formats(value) else {
                    return false;
                };
                add_file_formats(&mut self.formats, formats);
                true
            }
            _ => false,
        }
    }

    fn apply_name_rule(&mut self, token: &str) -> bool {
        // Negated structured filters (`-ext:tmp`, `-*.tmp`, `-folder:`, `-file:`, `-type:image`).
        if let Some(rest) = token.strip_prefix('-')
            && self.apply_negated_filter(rest)
        {
            return true;
        }
        // Alternation (`a|b`, `"foo bar"|baz`), except inside `/.../` or `regex:...` where `|`
        // belongs to the regex itself.
        if !looks_like_regex_token(token)
            && !token.contains('\\')
            && let Some(branches) = split_unquoted_pipe(token)
        {
            let rules: Vec<NameRule> = branches
                .into_iter()
                .filter_map(parse_positive_rule)
                .collect();
            if rules.len() >= 2 {
                self.rules.push(NameRule::Or(rules));
                return true;
            }
        }
        // Negated term (`-draft`, `-"old draft"`, `-/regex/`, `-regex:pat`, `-*tmp*`).
        if let Some(rest) = token.strip_prefix('-') {
            if rest.is_empty() || rest == "-" {
                return false;
            }
            if let Some(rule) = parse_regex_rule(rest, true) {
                self.rules.push(rule);
                return true;
            }
            if let Some(quoted) = strip_quotes(rest) {
                if quoted.is_empty() {
                    return false;
                }
                self.rules
                    .push(NameRule::NotContains(quoted.to_lowercase()));
                return true;
            }
            if !rest.contains('\\') && rest.contains(['*', '?']) {
                self.rules.push(compile_glob_rule(rest, true));
                return true;
            }
            self.rules.push(NameRule::NotContains(rest.to_lowercase()));
            return true;
        }
        // Required term (`+final`, `+"my report"`, `+/regex/`, `+regex:pat`, `+*glob*`).
        if let Some(rest) = token.strip_prefix('+') {
            if let Some(rule) = parse_positive_rule(rest) {
                self.rules.push(rule);
                return true;
            }
            return false;
        }
        // Quoted exact phrase (`"my report"`).
        if let Some(quoted) = strip_quotes(token) {
            if quoted.is_empty() {
                return false;
            }
            self.rules.push(NameRule::Contains(quoted.to_lowercase()));
            return true;
        }
        // Standalone regex (`/pattern/`, `/pattern/c`, `regex:pat`, `re:pat`).
        if let Some(rule) = parse_regex_rule(token, false) {
            self.rules.push(rule);
            return true;
        }
        // Wildcards (`IMG_*.jpg`, `report_202?.pdf`), excluding path queries containing `\`.
        if !token.contains('\\') && token.contains(['*', '?']) {
            self.rules.push(compile_glob_rule(token, false));
            return true;
        }
        false
    }

    fn apply_negated_filter(&mut self, rest: &str) -> bool {
        if let Some(ext) = rest.strip_prefix("*.")
            && !ext.is_empty()
            && !ext.contains(['*', '?', '.', '\\', '/'])
        {
            self.exclude_ext.push(ext.to_lowercase());
            return true;
        }
        let Some((key, value)) = rest.split_once(':') else {
            return false;
        };
        match key.to_ascii_lowercase().as_str() {
            "ext" if !value.is_empty() => {
                self.exclude_ext.extend(
                    value
                        .split([';', ','])
                        .map(|e| e.trim_start_matches('.').to_lowercase())
                        .filter(|e| !e.is_empty()),
                );
                true
            }
            "folder" if value.is_empty() => {
                self.kind = Some(Kind::File);
                true
            }
            "file" if value.is_empty() => {
                self.kind = Some(Kind::Folder);
                true
            }
            "type" if !value.is_empty() => {
                let types: Option<Vec<TypeFilter>> = value
                    .split([';', ','])
                    .filter(|t| !t.is_empty())
                    .map(|t| TypeFilter::parse(&t.to_ascii_lowercase()))
                    .collect();
                match types {
                    Some(types) if !types.is_empty() => {
                        self.exclude_types.extend(types);
                        true
                    }
                    _ => false,
                }
            }
            _ => false,
        }
    }
}

fn contains_case_insensitive(haystack: &str, needle_lower: &str) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    if haystack.is_ascii() && needle_lower.is_ascii() {
        return haystack
            .as_bytes()
            .windows(needle_lower.len())
            .any(|w| w.eq_ignore_ascii_case(needle_lower.as_bytes()));
    }
    haystack.to_lowercase().contains(needle_lower)
}

fn strip_quotes(token: &str) -> Option<&str> {
    let rest = token.strip_prefix('"')?;
    Some(rest.strip_suffix('"').unwrap_or(rest))
}

fn looks_like_regex_token(token: &str) -> bool {
    let body = token.strip_prefix(['+', '-']).unwrap_or(token);
    if body.starts_with('/') {
        return true;
    }
    body.split_once(':')
        .is_some_and(|(k, _)| k.eq_ignore_ascii_case("regex") || k.eq_ignore_ascii_case("re"))
}

fn split_unquoted_pipe(token: &str) -> Option<Vec<&str>> {
    if !token.contains('|') {
        return None;
    }
    let mut parts = Vec::new();
    let mut start = 0;
    let mut quoted = false;
    for (at, ch) in token.char_indices() {
        match ch {
            '"' => quoted = !quoted,
            '|' if !quoted => {
                let seg = &token[start..at];
                if seg.is_empty() {
                    return None;
                }
                parts.push(seg);
                start = at + 1;
            }
            _ => {}
        }
    }
    let tail = &token[start..];
    if tail.is_empty() || parts.is_empty() {
        return None;
    }
    parts.push(tail);
    Some(parts)
}

fn parse_positive_rule(token: &str) -> Option<NameRule> {
    if token.is_empty() {
        return None;
    }
    if let Some(rule) = parse_regex_rule(token, false) {
        return Some(rule);
    }
    if let Some(quoted) = strip_quotes(token) {
        return (!quoted.is_empty()).then(|| NameRule::Contains(quoted.to_lowercase()));
    }
    if !token.contains('\\') && token.contains(['*', '?']) {
        return Some(compile_glob_rule(token, false));
    }
    Some(NameRule::Contains(token.to_lowercase()))
}

fn compile_glob_rule(glob: &str, negated: bool) -> NameRule {
    // Explorer treats *.* as all names, including names with no dot.
    let glob = if glob == "*.*" { "*" } else { glob };
    let pattern = format!("^{}$", glob_to_regex_pattern(glob));
    compile_regex_rule(pattern, false, negated)
}

fn compile_regex_rule(pattern: String, case_sensitive: bool, negated: bool) -> NameRule {
    match parse_regex(&pattern, case_sensitive) {
        Ok(compiled) => {
            let compiled = Arc::new(compiled);
            if negated {
                NameRule::NotRegex {
                    pattern,
                    case_sensitive,
                    compiled,
                }
            } else {
                NameRule::Regex {
                    pattern,
                    case_sensitive,
                    compiled,
                }
            }
        }
        Err(_) => NameRule::InvalidRegex(pattern),
    }
}

fn parse_regex_rule(token: &str, negated: bool) -> Option<NameRule> {
    if let Some((key, value)) = token.split_once(':')
        && (key.eq_ignore_ascii_case("regex") || key.eq_ignore_ascii_case("re"))
    {
        let pat = strip_quotes(value).unwrap_or(value);
        if pat.is_empty() {
            return None;
        }
        return Some(compile_regex_rule(pat.to_owned(), false, negated));
    }
    let rest = token.strip_prefix('/')?;
    let (body, case_sensitive) = if let Some(b) = rest.strip_suffix("/c") {
        (b, true)
    } else if let Some(b) = rest.strip_suffix("/i") {
        (b, false)
    } else {
        (rest.strip_suffix('/')?, false)
    };
    if body.is_empty() {
        return None;
    }
    // Reject unescaped `/` inside the body so Unix-like paths (`/usr/local/`) aren't misread.
    let mut unescaped = String::with_capacity(body.len());
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(next) = chars.next() {
                if next == '/' {
                    unescaped.push('/');
                } else {
                    unescaped.push('\\');
                    unescaped.push(next);
                }
            } else {
                unescaped.push('\\');
            }
        } else if c == '/' {
            return None;
        } else {
            unescaped.push(c);
        }
    }
    Some(compile_regex_rule(unescaped, case_sensitive, negated))
}

// ───────────────────────── Terms and chips ─────────────────────────

/// Splits input into terms at whitespace outside double quotes; each with its byte offset.
fn tokens(input: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let mut start = None;
    let mut quoted = false;
    for (at, ch) in input.char_indices() {
        if ch == '"' {
            quoted = !quoted;
        }
        if ch.is_whitespace() && !quoted {
            if let Some(s) = start.take() {
                out.push((s, &input[s..at]));
            }
        } else if start.is_none() {
            start = Some(at);
        }
    }
    if let Some(s) = start {
        out.push((s, &input[s..]));
    }
    out
}

fn parse_file_formats(value: &str) -> Option<Vec<FileFormat>> {
    value.split(';').map(FileFormat::parse).collect()
}

fn add_file_formats(list: &mut Vec<FileFormat>, formats: Vec<FileFormat>) {
    for format in formats {
        if list.len() < FileFormat::LIMIT && !list.contains(&format) {
            list.push(format);
        }
    }
}

/// Extract the file-format group, leaving the editable text and all other conditions.
pub fn split_file_formats(input: &str) -> (Vec<FileFormat>, String) {
    let mut formats = Vec::new();
    let terms = tokens(input)
        .into_iter()
        .filter_map(|(_, token)| {
            if let Some((key, value)) = token.split_once(':')
                && key.eq_ignore_ascii_case("format")
                && let Some(group) = parse_file_formats(value)
            {
                add_file_formats(&mut formats, group);
                return None;
            }
            Some(token)
        })
        .collect::<Vec<_>>();
    let text = if formats.is_empty() {
        input.to_owned()
    } else {
        terms.join(" ")
    };
    (formats, text)
}

/// Encode the selections in the query passed to the local and indexed search engines.
pub fn with_file_formats(input: &str, formats: &[FileFormat]) -> String {
    if formats.is_empty() {
        return input.to_owned();
    }
    let mut query = String::from("format:");
    for (index, format) in formats.iter().take(FileFormat::LIMIT).enumerate() {
        if index != 0 {
            query.push(';');
        }
        match format {
            FileFormat::Category(kind) => query.push_str(kind.keyword()),
            FileFormat::Software(kind) => {
                query.push_str("software-");
                query.push_str(kind.keyword());
            }
            FileFormat::Extension(ext) => {
                query.push('.');
                query.push_str(ext);
            }
        }
    }
    if !input.is_empty() {
        query.push(' ');
        query.push_str(input);
    }
    query
}

/// Which chip a term belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Facet {
    /// `type:`, `folder:`, `file:`, `ext:`, `*.x`.
    Type,
    /// `size:`.
    Size,
    /// `dm:`.
    Date,
    /// `content:`.
    Content,
}

/// The facet of one term, `None` for name text (anything not recognized as a filter).
fn facet_of(token: &str) -> Option<Facet> {
    let mut q = Query::default();
    if !q.apply_filter(token, Clock::default()) {
        return None;
    }
    Some(if q.size.is_some() {
        Facet::Size
    } else if q.modified.is_some() {
        Facet::Date
    } else if q.content.is_some() {
        Facet::Content
    } else {
        Facet::Type
    })
}

/// Size chip presets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SizePreset {
    /// Over 1 MB.
    Over1Mb,
    /// Over 100 MB.
    Over100Mb,
    /// Over 1 GB.
    Over1Gb,
    /// Empty files.
    Empty,
}

impl SizePreset {
    /// Every preset, in chip order.
    pub const ALL: [Self; 4] = [Self::Over1Mb, Self::Over100Mb, Self::Over1Gb, Self::Empty];

    /// The term the chip writes.
    pub const fn term(self) -> &'static str {
        match self {
            Self::Over1Mb => "size:>1mb",
            Self::Over100Mb => "size:>100mb",
            Self::Over1Gb => "size:>1gb",
            Self::Empty => "size:empty",
        }
    }
}

/// Date modified chip presets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DatePreset {
    /// Today.
    Today,
    /// This week (from Monday).
    ThisWeek,
    /// This month.
    ThisMonth,
    /// This year.
    ThisYear,
}

impl DatePreset {
    /// Every preset, in chip order.
    pub const ALL: [Self; 4] = [Self::Today, Self::ThisWeek, Self::ThisMonth, Self::ThisYear];

    /// The term the chip writes.
    pub const fn term(self) -> &'static str {
        match self {
            Self::Today => "dm:today",
            Self::ThisWeek => "dm:thisweek",
            Self::ThisMonth => "dm:thismonth",
            Self::ThisYear => "dm:thisyear",
        }
    }
}

/// What a chip shows for the current text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FacetState<T> {
    /// No term for this facet.
    Off,
    /// Exactly one of the presets.
    Preset(T),
    /// Something else typed by hand (the raw terms, shown as the chip label).
    Custom(String),
}

/// Terms of one facet in `input`, in order.
fn facet_terms(input: &str, facet: Facet) -> Vec<&str> {
    tokens(input)
        .into_iter()
        .filter(|(_, t)| facet_of(t) == Some(facet))
        .map(|(_, t)| t)
        .collect()
}

fn state_of<T: Copy>(terms: &[&str], found: Option<T>) -> FacetState<T> {
    match (terms, found) {
        ([], _) => FacetState::Off,
        ([_], Some(preset)) => FacetState::Preset(preset),
        _ => FacetState::Custom(terms.join(" ")),
    }
}

/// Type chip state: a single `type:x` (or `folder:`) is that preset.
pub fn type_state(input: &str) -> FacetState<TypeFilter> {
    let terms = facet_terms(input, Facet::Type);
    let found = match terms.as_slice() {
        [term] => {
            let q = Query::parse(term, Clock::default());
            match (q.types.as_slice(), q.kind, q.ext.is_empty()) {
                ([t], None, true) => Some(*t),
                ([], Some(Kind::Folder), true) => Some(TypeFilter::Folder),
                _ => None,
            }
        }
        _ => None,
    };
    state_of(&terms, found)
}

/// Size chip state: a term with the same range as a preset (`size:>1MB` too) is that preset.
pub fn size_state(input: &str) -> FacetState<SizePreset> {
    let terms = facet_terms(input, Facet::Size);
    let found = match terms.as_slice() {
        [term] => {
            let size = Query::parse(term, Clock::default()).size;
            SizePreset::ALL
                .into_iter()
                .find(|p| Query::parse(p.term(), Clock::default()).size == size)
        }
        _ => None,
    };
    state_of(&terms, found)
}

/// Date chip state: a term with the same range as a preset (UI-language words too) is that
/// preset.
pub fn date_state(input: &str, clock: Clock) -> FacetState<DatePreset> {
    let terms = facet_terms(input, Facet::Date);
    let found = match terms.as_slice() {
        [term] => {
            let range = Query::parse(term, clock).modified;
            DatePreset::ALL
                .into_iter()
                .find(|p| Query::parse(p.term(), clock).modified == range)
        }
        _ => None,
    };
    state_of(&terms, found)
}

/// Replaces every term of `facet` with `term` (or just removes them with `None`). Other text
/// keeps its order; the new term goes where the first old one was, or at the end.
pub fn set_facet(input: &str, facet: Facet, term: Option<&str>) -> String {
    let mut out: Vec<&str> = Vec::new();
    let mut placed = false;
    for (_, token) in tokens(input) {
        if facet_of(token) == Some(facet) {
            if !placed && let Some(term) = term {
                out.push(term);
            }
            placed = true;
        } else {
            out.push(token);
        }
    }
    if !placed && let Some(term) = term {
        out.push(term);
    }
    out.join(" ")
}

/// Whether the text has a `content:` term (the "search in file contents" chip is on).
pub fn has_content_term(input: &str) -> bool {
    !facet_terms(input, Facet::Content).is_empty()
}

/// Turns content search on or off. On: the name text moves into one `content:"…"` term (an
/// empty `content:""` when there is no text, ready to type into). Off: the content text becomes
/// name text again. Filters stay.
pub fn set_content_search(input: &str, on: bool) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut words: Vec<String> = Vec::new();
    for (_, token) in tokens(input) {
        match facet_of(token) {
            Some(Facet::Content) => {
                let value = token
                    .split_once(':')
                    .map_or("", |(_, v)| v)
                    .replace('"', "");
                if !value.trim().is_empty() {
                    words.push(value.trim().to_string());
                }
            }
            Some(_) => out.push(token.to_string()),
            None => words.push(token.to_string()),
        }
    }
    let text = words.join(" ");
    if on {
        out.push(format!("content:\"{text}\""));
    } else if !text.is_empty() {
        out.push(text);
    }
    out.join(" ")
}

/// The conditions in `input` (Type, Size and Date terms, which the search box shows as tokens), in
/// order, and the text left. `finished_only`: a term still being typed (the last one, with nothing
/// after it) stays in the text, and the text keeps its own spacing, less the space after each term
/// taken; otherwise every condition is taken and the text is trimmed. `content:` stays in the
/// text, where it is typed.
pub fn take_conditions(input: &str, finished_only: bool) -> (Vec<String>, String) {
    let found = tokens(input);
    let open_end = !input.ends_with(char::is_whitespace);
    let mut terms = Vec::new();
    let mut rest = String::with_capacity(input.len());
    let mut from = 0;
    for (i, &(at, token)) in found.iter().enumerate() {
        let typing = finished_only && open_end && i + 1 == found.len();
        let condition = matches!(
            facet_of(token),
            Some(Facet::Type | Facet::Size | Facet::Date)
        );
        if !condition || typing {
            continue;
        }
        rest.push_str(&input[from..at]);
        terms.push(token.to_owned());
        let end = at + token.len();
        from = input[end..]
            .chars()
            .next()
            .filter(|c| c.is_whitespace())
            .map_or(end, |c| end + c.len_utf8());
    }
    rest.push_str(&input[from..]);
    if !finished_only {
        rest = rest.trim().to_owned();
    }
    (terms, rest)
}

/// The query of conditions `terms` and the text typed with them, as one search box text: the
/// conditions first, the text as typed.
pub fn join_conditions(terms: &[String], text: &str) -> String {
    let mut out = terms.join(" ");
    if !text.is_empty() {
        if !out.is_empty() && !text.starts_with(char::is_whitespace) {
            out.push(' ');
        }
        out.push_str(text);
    }
    out
}

/// Input without any `content:` term (for "This PC", which can't search contents).
pub fn without_content(input: &str) -> String {
    set_facet(input, Facet::Content, None)
}

// ───────────────────────── Size ─────────────────────────

fn parse_size(s: &str) -> Option<u64> {
    let s = s.trim().to_ascii_lowercase();
    let digits_end = s
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(s.len());
    let (num, unit) = s.split_at(digits_end);
    let num: f64 = num.parse().ok()?;
    let mult = match unit {
        "" | "b" => 1,
        "k" | "kb" => KB,
        "m" | "mb" => KB * KB,
        "g" | "gb" => KB * KB * KB,
        "t" | "tb" => KB * KB * KB * KB,
        _ => return None,
    };
    let bytes = (num * mult as f64) as u64;
    Some(bytes)
}

/// Size filter -> [min, max] inclusive.
fn parse_size_filter(value: &str) -> Option<(u64, u64)> {
    let named = match value.to_ascii_lowercase().as_str() {
        "empty" => Some((0, 0)),
        "tiny" => Some((1, 10 * KB)),
        "small" => Some((10 * KB + 1, 100 * KB)),
        "medium" => Some((100 * KB + 1, KB * KB)),
        "large" => Some((KB * KB + 1, 16 * KB * KB)),
        "huge" => Some((16 * KB * KB + 1, 128 * KB * KB)),
        "gigantic" => Some((128 * KB * KB + 1, u64::MAX)),
        _ => None,
    };
    if named.is_some() {
        return named;
    }
    if let Some((a, b)) = value.split_once("..") {
        return Some((parse_size(a)?, parse_size(b)?));
    }
    if let Some(v) = value.strip_prefix(">=") {
        return Some((parse_size(v)?, u64::MAX));
    }
    if let Some(v) = value.strip_prefix("<=") {
        return Some((0, parse_size(v)?));
    }
    if let Some(v) = value.strip_prefix('>') {
        return Some((parse_size(v)?.saturating_add(1), u64::MAX));
    }
    if let Some(v) = value.strip_prefix('<') {
        return Some((0, parse_size(v)?.checked_sub(1)?));
    }
    let v = parse_size(value.strip_prefix('=').unwrap_or(value))?;
    Some((v, v))
}

// ───────────────────────── Dates ─────────────────────────

/// Date keyword. English always works; UI-language words from `query.dm.*` in
/// `locales/core.yml` are accepted too (comma-separated alternatives).
fn date_word(s: &str) -> String {
    const WORDS: [&str; 5] = ["today", "yesterday", "thisweek", "thismonth", "thisyear"];
    for word in WORDS {
        let local = rust_i18n::t!(format!("query.dm.{word}"));
        if local.split(',').any(|w| w.trim() == s) {
            return word.to_string();
        }
    }
    s.to_string()
}

/// One date term -> [start, end) in Unix seconds.
fn parse_date_span(s: &str, clock: Clock) -> Option<(i64, i64)> {
    const MIN_YEAR: i64 = 1;
    const MAX_YEAR: i64 = 9999;
    let local_day = clock.now.checked_add(clock.utc_offset)?.div_euclid(DAY);
    // Unix seconds at local midnight of a day.
    let start = |day: i64| -> Option<i64> { day.checked_mul(DAY)?.checked_sub(clock.utc_offset) };
    let (y, m, _) = civil_from_days(local_day);
    let word = date_word(&s.to_lowercase());
    let span = match word.as_str() {
        "today" => (start(local_day)?, start(local_day.checked_add(1)?)?),
        "yesterday" => (start(local_day.checked_sub(1)?)?, start(local_day)?),
        "thisweek" => {
            // Weeks start on Monday (1970-01-01 was a Thursday).
            let monday = local_day.checked_sub(local_day.checked_add(3)?.rem_euclid(7))?;
            (start(monday)?, start(monday.checked_add(7)?)?)
        }
        "thismonth" => {
            let (ny, nm) = if m == 12 {
                (y.checked_add(1)?, 1)
            } else {
                (y, m + 1)
            };
            (
                start(days_from_civil(y, m, 1))?,
                start(days_from_civil(ny, nm, 1))?,
            )
        }
        "thisyear" => (
            start(days_from_civil(y, 1, 1))?,
            start(days_from_civil(y.checked_add(1)?, 1, 1))?,
        ),
        other => {
            // 7d, 24h, 2w: a recent period.
            let unit = match other.chars().last()? {
                'd' => DAY,
                'h' => 3600,
                'w' => 7 * DAY,
                _ => return parse_calendar(other, start, MIN_YEAR, MAX_YEAR),
            };
            let n: i64 = other[..other.len() - 1].parse().ok()?;
            if n < 0 {
                return None;
            }
            let delta = n.checked_mul(unit)?;
            let from = clock.now.checked_sub(delta)?;
            (from, i64::MAX)
        }
    };
    Some(span)
}

/// 2026, 2026-11, 2026-11-08 (`/` and `.` also accepted).
fn parse_calendar(
    s: &str,
    start: impl Fn(i64) -> Option<i64>,
    min_year: i64,
    max_year: i64,
) -> Option<(i64, i64)> {
    let parts: Vec<i64> = s
        .split(['-', '/', '.'])
        .map(|p| p.parse().ok())
        .collect::<Option<_>>()?;
    match parts.as_slice() {
        [y] if (1970..=max_year).contains(y) => Some((
            start(days_from_civil(*y, 1, 1))?,
            start(days_from_civil(y + 1, 1, 1))?,
        )),
        [y, m] if (min_year..=max_year).contains(y) && (1..=12).contains(m) => {
            let (ny, nm) = if *m == 12 { (y + 1, 1) } else { (*y, m + 1) };
            Some((
                start(days_from_civil(*y, *m, 1))?,
                start(days_from_civil(ny, nm, 1))?,
            ))
        }
        [y, m, d]
            if (min_year..=max_year).contains(y)
                && (1..=12).contains(m)
                && (1..=31).contains(d) =>
        {
            let day = days_from_civil(*y, *m, *d);
            Some((start(day)?, start(day + 1)?))
        }
        _ => None,
    }
}

fn parse_date_filter(value: &str, clock: Clock) -> Option<(i64, i64)> {
    if let Some((a, b)) = value.split_once("..") {
        return Some((parse_date_span(a, clock)?.0, parse_date_span(b, clock)?.1));
    }
    if let Some(v) = value.strip_prefix(">=") {
        return Some((parse_date_span(v, clock)?.0, i64::MAX));
    }
    if let Some(v) = value.strip_prefix("<=") {
        return Some((i64::MIN, parse_date_span(v, clock)?.1));
    }
    if let Some(v) = value.strip_prefix('>') {
        return Some((parse_date_span(v, clock)?.1, i64::MAX));
    }
    if let Some(v) = value.strip_prefix('<') {
        return Some((i64::MIN, parse_date_span(v, clock)?.0));
    }
    parse_date_span(value.strip_prefix('=').unwrap_or(value), clock)
}

// ───────────────────────── Exact and similar ─────────────────────────

/// A term with no marks of its own (`!` `^` `'` `$`, or a `\` escaping one): fuzzy unless made a
/// substring.
fn is_plain(term: &str) -> bool {
    !term.starts_with(['!', '^', '\'', '\\']) && !term.ends_with('$')
}

/// Name text for [`NameMatch::Exact`]: every plain term becomes a substring term (`'term`), so a
/// name matches only when it contains each term as typed. Marked terms keep their meaning.
pub fn exact_text(text: &str) -> String {
    let terms: Vec<String> = text
        .split_whitespace()
        .map(|term| {
            if is_plain(term) {
                format!("'{term}")
            } else {
                term.to_string()
            }
        })
        .collect();
    terms.join(" ")
}

/// Name text for fuzzy matching ([`NameMatch::Any`] and [`NameMatch::Similar`]): plain ASCII
/// terms of 1-2 chars match as substrings (like Everything). Fuzzy matching that short hits
/// almost every name (`ca` matches anything with c then a, over a million names on C:), which is
/// useless and slow. Two CJK chars are already specific, so those stay fuzzy.
pub fn fuzzy_text(text: &str) -> String {
    let terms: Vec<String> = text
        .split_whitespace()
        .map(|term| {
            if is_plain(term) && term.is_ascii() && term.len() <= 2 {
                format!("'{term}")
            } else {
                term.to_string()
            }
        })
        .collect();
    terms.join(" ")
}

/// Whether similar results can add anything to the exact ones for this name text
/// ([`Query::text`]): it has a term that matches fuzzily, and doesn't start with `'` (which asks
/// for exact matches only).
pub fn has_similar(text: &str) -> bool {
    let text = text.trim_start();
    !text.starts_with('\'')
        && text
            .split_whitespace()
            .any(|term| is_plain(term) && (!term.is_ascii() || term.len() > 2))
}

/// Looks like filter syntax (Ctrl+T uses it to tell it's not a path).
pub fn has_filter_syntax(input: &str) -> bool {
    Query::parse(input, Clock::default()).has_structured_filters()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_format_alternatives_keep_other_search_conditions() {
        let formats = [
            FileFormat::Category(TypeFilter::Video),
            FileFormat::extension(" *.PY ").unwrap(),
        ];
        let text = r#"memo size:>1kb -"ignore this""#;
        let input = with_file_formats(text, &formats);
        assert_eq!(split_file_formats(&input), (formats.to_vec(), text.into()));
        let query = Query::parse(&input, tw());
        assert_eq!(query.text, "memo");
        assert!(query.accepts("memo.MP4", false, 4096, 0));
        assert!(query.accepts("memo.Py", false, 4096, 0));
        assert!(!query.accepts("memo.pdf", false, 4096, 0));
        assert!(!query.accepts("memo.py", true, 4096, 0));
        assert!(!query.accepts("memo.py", false, 512, 0));
    }

    #[test]
    fn file_format_group_caps_unique_normalized_extensions() {
        let input = "format:.PY;.py;image;video;.rs;.cpp;audio";
        let query = Query::parse(input, tw());
        assert_eq!(query.formats, split_file_formats(input).0);
        assert_eq!(query.formats.len(), FileFormat::LIMIT);
        assert!(!query.is_empty());
        assert!(!query.accepts("song.mp3", false, 0, 0));
        assert!(FileFormat::extension("..py").is_none());
        assert!(FileFormat::extension("bad ext").is_none());
    }

    #[test]
    fn software_formats_match_file_families_and_round_trip_with_custom_extensions() {
        let formats = [
            FileFormat::Software(SoftwareFormat::Cad),
            FileFormat::Software(SoftwareFormat::WordProcessor),
            FileFormat::extension("xyz").unwrap(),
        ];
        let input = with_file_formats("size:>1kb", &formats);
        assert_eq!(
            split_file_formats(&input),
            (formats.to_vec(), "size:>1kb".into())
        );
        let query = Query::parse(&input, tw());
        for name in [
            "Plan.DWG",
            "Plan.dxf",
            "part.step",
            "report.docx",
            "report.odt",
            "report.WPS",
            "raw.xyz",
        ] {
            assert!(query.accepts(name, false, 4096, 0), "{name}");
        }
        assert!(!query.accepts("drawing.rvt", false, 4096, 0));
        assert!(!query.accepts("folder.dwg", true, 4096, 0));
        assert!(!query.accepts("tiny.docx", false, 12, 0));

        let media = Query::parse("format:software-video-media", tw());
        for name in ["camera.MTS", "studio.mxf", "edit.mp4"] {
            assert!(media.accepts(name, false, 0, 0), "{name}");
        }
        assert!(!media.accepts("source.ts", false, 0, 0));
    }

    const OFFSET: i64 = 8 * 3600;

    /// 2026-11-08 (Sunday) 20:00, UTC+8.
    fn tw() -> Clock {
        Clock {
            now: local(2026, 11, 8) + 20 * 3600,
            utc_offset: OFFSET,
        }
    }

    fn local(y: i64, m: i64, d: i64) -> i64 {
        days_from_civil(y, m, d) * DAY - OFFSET
    }

    /// The search box's tokens: Type, Size and Date terms come out of the text; `content:` and
    /// plain words stay. While typing, the last term stays until a space ends it.
    #[test]
    fn conditions_come_out_of_the_text_and_back() {
        let owned = |terms: &[&str]| terms.iter().map(|t| (*t).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            take_conditions("report type:image size:>1mb", false),
            (owned(&["type:image", "size:>1mb"]), "report".to_owned())
        );
        assert_eq!(
            take_conditions(r#"dm:thisweek content:"pay me""#, false),
            (owned(&["dm:thisweek"]), r#"content:"pay me""#.to_owned())
        );
        assert_eq!(
            take_conditions("ext:jpg mem", true),
            (owned(&["ext:jpg"]), "mem".to_owned())
        );
        assert_eq!(
            take_conditions("foo ext:jp", true),
            (Vec::new(), "foo ext:jp".to_owned()),
            "still being typed"
        );
        assert_eq!(
            take_conditions("*.pdf ", true),
            (owned(&["*.pdf"]), String::new())
        );
        assert_eq!(
            take_conditions("a foo:bar", true),
            (Vec::new(), "a foo:bar".to_owned())
        );
        assert_eq!(
            join_conditions(&owned(&["type:image"]), "a"),
            "type:image a"
        );
        assert_eq!(join_conditions(&owned(&["type:image"]), ""), "type:image");
        assert_eq!(join_conditions(&[], "x "), "x ");
    }

    #[test]
    fn civil_dates_round_trip() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(civil_from_days(days_from_civil(2026, 11, 8)), (2026, 11, 8));
        assert_eq!(civil_from_days(days_from_civil(2024, 2, 29)), (2024, 2, 29));
        // Local date of tw().now is 2026-11-08.
        assert_eq!(
            civil_from_days((tw().now + tw().utc_offset).div_euclid(DAY)),
            (2026, 11, 8)
        );
    }

    #[test]
    fn parses_names_and_filters() {
        let q = Query::parse("report ext:pdf;DOCX size:>10mb dm:today", tw());
        assert_eq!(q.text, "report");
        assert_eq!(q.ext, ["pdf", "docx"]);
        assert_eq!(q.size, Some((10 * KB * KB + 1, u64::MAX)));
        assert_eq!(q.kind, Some(Kind::File), "size implies files");
        assert_eq!(q.modified, Some((local(2026, 11, 8), local(2026, 11, 9))));

        let q = Query::parse(r"docs\report *.md folder:", tw());
        assert_eq!(q.text, r"docs\report");
        assert_eq!(q.ext, ["md"]);
        assert_eq!(q.kind, Some(Kind::Folder));

        // Unknown terms become name text: drive letters, mistyped filters.
        let q = Query::parse("C: size:abc foo:bar", tw());
        assert_eq!(q.text, "C: size:abc foo:bar");
        assert!(!q.has_filters());
        assert!(Query::parse("  ", tw()).is_empty());
        assert!(has_filter_syntax("ext:pdf"));
        assert!(!has_filter_syntax(r"C:\Users"));
    }

    #[test]
    fn size_and_date_forms() {
        let size = |v| Query::parse(&format!("size:{v}"), tw()).size;
        assert_eq!(size("1.5kb"), Some((1536, 1536)));
        assert_eq!(size("<1kb"), Some((0, 1023)));
        assert_eq!(size("1mb..2mb"), Some((KB * KB, 2 * KB * KB)));
        assert_eq!(size("empty"), Some((0, 0)));
        assert_eq!(size("gigantic").map(|s| s.1), Some(u64::MAX));

        // Date keywords are also accepted in the UI language; the zh-TW words are the point.
        rust_i18n::set_locale("zh-TW");
        let dm = |v: &str| Query::parse(&format!("dm:{v}"), tw()).modified;
        assert_eq!(dm("這週"), dm("thisweek"), "UI-language word");
        rust_i18n::set_locale("zh-CN");
        assert_eq!(dm("本周"), dm("thisweek"), "zh-CN word");
        assert_eq!(dm("这个月"), dm("thismonth"), "zh-CN word");
        assert_eq!(dm("今年"), dm("thisyear"), "zh-CN word");
        rust_i18n::set_locale("zh-TW");
        assert_eq!(dm("昨天"), Some((local(2026, 11, 7), local(2026, 11, 8))));
        // 2026-11-08 is a Sunday: this week is 11-02 (Mon) to 11-09.
        assert_eq!(
            dm("thisweek"),
            Some((local(2026, 11, 2), local(2026, 11, 9)))
        );
        assert_eq!(
            dm("thismonth"),
            Some((local(2026, 11, 1), local(2026, 12, 1)))
        );
        assert_eq!(dm("2026-12"), Some((local(2026, 12, 1), local(2027, 1, 1))));
        assert_eq!(
            dm("2026/1/31"),
            Some((local(2026, 1, 31), local(2026, 2, 1)))
        );
        assert_eq!(dm("7d"), Some((tw().now - 7 * DAY, i64::MAX)));
        assert_eq!(dm(">2026-01-01"), Some((local(2026, 1, 2), i64::MAX)));
        assert_eq!(
            dm("2026-01..2026-03"),
            Some((local(2026, 1, 1), local(2026, 4, 1)))
        );
        assert_eq!(dm("13/40"), None);
    }

    #[test]
    fn accepts_checks_every_filter() {
        let q = Query::parse("ext:pdf size:>1kb dm:2026", tw());
        let in_2026 = local(2026, 6, 1);
        assert!(q.accepts("a.PDF", false, 2048, in_2026));
        assert!(!q.accepts("a.pdf", false, 10, in_2026), "too small");
        assert!(!q.accepts("a.txt", false, 2048, in_2026), "extension");
        assert!(!q.accepts("a.pdf", false, 2048, local(2025, 6, 1)), "date");
        assert!(!q.accepts("a.pdf", false, 2048, 0), "unknown date");
        assert!(
            !q.accepts(".pdf", false, 2048, in_2026),
            "a leading dot alone is not an extension"
        );
        let folders = Query::parse("folder:", tw());
        assert!(folders.accepts("src", true, 0, 0));
        assert!(!folders.accepts("a.rs", false, 1, 0));
    }

    #[test]
    fn type_and_content_terms() {
        let q = Query::parse("type:image;document report", tw());
        assert_eq!(q.types, [TypeFilter::Image, TypeFilter::Document]);
        assert_eq!(q.text, "report");
        assert!(q.accepts("a.JPG", false, 1, 1));
        assert!(
            q.accepts("notes.md", false, 1, 1),
            "text counts as a document"
        );
        assert!(!q.accepts("a.rs", false, 1, 1));
        assert!(!q.accepts("photos", true, 0, 1), "folders are not images");
        let folders = Query::parse("type:folder", tw());
        assert!(folders.accepts("photos", true, 0, 0));
        assert!(!folders.accepts("a.jpg", false, 1, 0));
        // Unknown type words stay name text.
        assert_eq!(Query::parse("type:banana", tw()).text, "type:banana");

        let q = Query::parse(r#"ext:txt content:"due date" memo"#, tw());
        assert_eq!(q.content_needle(), Some("due date"));
        assert_eq!(q.text, "memo");
        assert_eq!(q.ext, ["txt"]);
        assert!(!q.accepts("docs", true, 0, 1), "folders have no contents");
        let q = Query::parse("content:", tw());
        assert_eq!(q.content.as_deref(), Some(""));
        assert_eq!(q.content_needle(), None, "still being typed");
        assert!(q.is_empty());
        assert!(!Query::parse("content:x", tw()).is_empty());
    }

    #[test]
    fn chips_read_and_write_the_text() {
        // Writing replaces the facet's term in place and keeps everything else.
        let input = "report dm:7d size:<1kb";
        assert_eq!(
            set_facet(input, Facet::Size, Some(SizePreset::Over1Gb.term())),
            "report dm:7d size:>1gb"
        );
        assert_eq!(
            set_facet(input, Facet::Date, None),
            "report size:<1kb",
            "removing a chip removes its term"
        );
        assert_eq!(
            set_facet("report", Facet::Type, Some("type:image")),
            "report type:image"
        );
        assert_eq!(
            set_facet("a ext:pdf type:code b", Facet::Type, Some("type:video")),
            "a type:video b",
            "every type term is replaced by one"
        );

        // Reading: presets are recognized however they were typed, the rest shows as typed.
        assert_eq!(
            type_state("x type:IMAGE"),
            FacetState::Preset(TypeFilter::Image)
        );
        assert_eq!(
            type_state("folder:"),
            FacetState::Preset(TypeFilter::Folder)
        );
        assert_eq!(type_state("*.pdf"), FacetState::Custom("*.pdf".into()));
        assert_eq!(type_state("report"), FacetState::Off);
        assert_eq!(
            size_state("size:>1MB"),
            FacetState::Preset(SizePreset::Over1Mb)
        );
        assert_eq!(
            size_state("size:>2mb"),
            FacetState::Custom("size:>2mb".into())
        );
        assert_eq!(
            date_state("dm:thisweek", tw()),
            FacetState::Preset(DatePreset::ThisWeek)
        );
        rust_i18n::set_locale("zh-TW");
        assert_eq!(
            date_state("dm:今天", tw()),
            FacetState::Preset(DatePreset::Today),
            "UI-language words light the chip too"
        );
        rust_i18n::set_locale("en");
        assert_eq!(
            date_state("dm:7d", tw()),
            FacetState::Custom("dm:7d".into())
        );
        assert_eq!(size_state("size:abc"), FacetState::Off, "not a size term");
    }

    #[test]
    fn content_toggle_moves_the_name_text() {
        assert_eq!(
            set_content_search("due date ext:txt", true),
            r#"ext:txt content:"due date""#
        );
        assert_eq!(set_content_search("ext:txt", true), r#"ext:txt content:"""#);
        assert!(has_content_term(r#"content:"""#));
        assert_eq!(
            set_content_search(r#"ext:txt content:"due date""#, false),
            "ext:txt due date"
        );
        assert_eq!(set_content_search(r#"content:"""#, false), "");
        assert_eq!(without_content(r#"a content:"x y" b"#), "a b");
        // Quoted terms stay whole when other chips edit the text.
        assert_eq!(
            set_facet(r#"content:"x y" size:empty"#, Facet::Size, None),
            r#"content:"x y""#
        );
    }

    /// #396: exact text makes every plain term a substring; fuzzy text only the short ones.
    /// Marked terms keep their meaning in both.
    #[test]
    fn exact_and_fuzzy_name_text() {
        assert_eq!(exact_text("validrive"), "'validrive");
        assert_eq!(exact_text("  cargo  ab 中文 "), "'cargo 'ab '中文");
        assert_eq!(
            exact_text("^src !test .md$ 'x"),
            "^src !test .md$ 'x",
            "already exact"
        );
        assert_eq!(fuzzy_text("cargo ab 中文"), "cargo 'ab 中文");
        assert_eq!(fuzzy_text("^a b$"), "^a b$");
        // Similar results only when a term matches fuzzily, never with a leading `'`.
        assert!(has_similar("validrive"));
        assert!(has_similar("ab 相簿"), "CJK terms match fuzzily");
        assert!(!has_similar("ab cd"), "short terms are substrings anyway");
        assert!(!has_similar("'validrive"), "exact only");
        assert!(!has_similar("  'validrive other"), "exact only");
        assert!(!has_similar("^report .pdf$ !old"));
        assert!(!has_similar(""));
        // The parsed name text: filters aren't part of it.
        assert!(!has_similar(&Query::parse("ext:pdf dm:today", tw()).text));
        assert_eq!(Query::parse("report", tw()).names, NameMatch::Any);
    }

    #[test]
    fn search_operators_plus_minus_quotes_or_wildcards_and_regex() {
        // Quoted exact phrase + required include + exclude.
        let q = Query::parse(r#"+"my report" +2026 -draft"#, tw());
        assert!(q.text.is_empty());
        assert!(q.has_filters());
        assert!(q.accepts("My Report 2026 final.pdf", false, 0, 0));
        assert!(!q.accepts("My Report 2026 draft.pdf", false, 0, 0));
        assert!(!q.accepts("My_Report_2026.pdf", false, 0, 0));

        // Negated quoted phrase and negated extension.
        let q = Query::parse(r#"-"old copy" -*.tmp"#, tw());
        assert!(q.accepts("report.pdf", false, 0, 0));
        assert!(!q.accepts("report old copy.pdf", false, 0, 0));
        assert!(!q.accepts("report.tmp", false, 0, 0));

        // Alternation (`|`).
        let q = Query::parse("invoice|receipt -void", tw());
        assert!(q.accepts("2026_invoice.pdf", false, 0, 0));
        assert!(q.accepts("store_receipt.jpg", false, 0, 0));
        assert!(!q.accepts("invoice_void.pdf", false, 0, 0));
        assert!(!q.accepts("notes.txt", false, 0, 0));

        // Wildcards (`*` and `?`).
        let q = Query::parse("IMG_202?.jpg", tw());
        assert!(q.accepts("img_2026.jpg", false, 0, 0));
        assert!(!q.accepts("img_20260.jpg", false, 0, 0));

        // Regex (`/pat/`, `/pat/c`, `-/pat/`, `regex:`).
        let q = Query::parse(r"/^IMG_\d{4}\.(jpg|png)$/ -/0000/", tw());
        assert!(q.accepts("img_0042.JPG", false, 0, 0));
        assert!(!q.accepts("img_0000.jpg", false, 0, 0));
        assert!(!q.accepts("photo_0042.jpg", false, 0, 0));

        let cs = Query::parse(r"/^README/c", tw());
        assert!(cs.accepts("README.md", false, 0, 0));
        assert!(!cs.accepts("readme.md", false, 0, 0));

        let re_kw = Query::parse(r#"regex:"report\s+\d+""#, tw());
        assert!(re_kw.accepts("Final Report 42.docx", false, 0, 0));
        assert!(!re_kw.accepts("Final Report.docx", false, 0, 0));

        // Hyphens inside words and Unix-like paths stay untouched.
        let hyphen = Query::parse("foo-bar 2026-11-08", tw());
        assert_eq!(hyphen.text, "foo-bar 2026-11-08");
        assert!(hyphen.rules.is_empty());
        assert!(!has_filter_syntax("/usr/local/"));
        assert!(has_filter_syntax("ext:pdf"));
    }

    #[test]
    fn extreme_date_filters_do_not_overflow() {
        for raw in [
            "dm:999999999999999d",
            "dm:99999999999999w",
            "dm:-5d",
            "dm:9223372036854775807",
            "dm:9999999999999999-01-01",
            "dm:10000",
        ] {
            assert_eq!(Query::parse(raw, tw()).modified, None, "{raw}");
        }
    }
}
