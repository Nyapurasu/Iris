//! Read the host's compact v1 file-command payload and retain file leaves only.

use std::ops::Range;

use iris_plugin_api::request::form::PreviewId;
use memchr::{memchr, memrchr2};

const VISIBLE: usize = super::MAX_BATCH;

pub struct Command<'a> {
    pub id: PreviewId,
    pub form_values: &'a str,
    pub selection: Selection,
}

pub struct Selection {
    text: String,
    names: Vec<Range<usize>>,
    pub total: usize,
    pub parent: String,
    pub supported: bool,
}

impl Selection {
    pub fn example() -> Self {
        let mut text = String::from("sample.txt");
        let first = 0..text.len();
        text.push_str("photo.png");
        Self {
            names: vec![first.clone(), first.end..text.len()],
            text,
            total: 2,
            parent: "sample".into(),
            supported: true,
        }
    }

    pub fn names(&self) -> impl ExactSizeIterator<Item = &str> + Clone {
        self.names.iter().map(|range| &self.text[range.clone()])
    }

    pub fn name(&self, index: usize) -> &str {
        &self.text[self.names[index].clone()]
    }
}

impl<'a> Command<'a> {
    pub fn parse(text: &'a str) -> Option<Self> {
        // Field markers include unescaped quotes, so they cannot match text
        // inside file paths. Find the selection's closing bracket next to
        // the window ID or the end of the context object.
        let paths = tail(text, r#""selection":["#)?;
        let array_end = memchr::memchr_iter(b']', paths.as_bytes()).find(|&at| {
            let next = &paths[at + 1..];
            next.starts_with(r#","window_id":"#)
                || next == "}}"
                || next
                    .strip_prefix("},")
                    .and_then(string)
                    .is_some_and(|(_, rest)| rest.starts_with(':'))
        })?;
        let header = &text[..text.len() - paths.len()];
        let trailer = &paths[array_end + 1..];
        let field = |key| tail(header, key).or_else(|| tail(trailer, key));
        let form_values = field(r#""form_values":{"#)?;
        let id = preview_id(trailer).or_else(|| preview_id(header))?;
        let directory = field(r#""directory":"#)
            .and_then(string)
            .map_or("", |(path, _)| path);
        Some(Self {
            id,
            form_values,
            selection: selection_in(directory, &paths[..array_end])?,
        })
    }
}

fn tail<'a>(text: &'a str, field: &str) -> Option<&'a str> {
    memchr::memchr_iter(b'"', text.as_bytes()).find_map(|offset| text[offset..].strip_prefix(field))
}

pub fn preview_id(text: &str) -> Option<PreviewId> {
    let preview = memchr::memchr_iter(b'"', text.as_bytes())
        .rev()
        .find_map(|at| text[at..].strip_prefix(r#""rename_preview":{"#))?;
    Some(PreviewId {
        window_id: number(tail(preview, r#""window_id":"#)?)?,
        revision: number(tail(preview, r#""revision":"#)?)?,
    })
}

pub fn settings_in(init: &str) -> Option<(bool, &str)> {
    let language = string(tail(init, r#""language":"#)?)?.0;
    Some((language == "zh-CN", tail(init, r#""settings":{"#)?))
}

pub fn parse_settings(settings: &str, mut set: impl FnMut(&str, &str)) -> Option<&str> {
    let start = settings;
    let mut settings = settings;
    while !settings.starts_with('}') {
        let (key, rest) = string(settings)?;
        let rest = rest.strip_prefix(':')?;
        let end = scalar_end(rest)?;
        set(key, &rest[..end]);
        settings = rest[end..].strip_prefix(',').unwrap_or(&rest[end..]);
    }
    Some(&start[..start.len() - settings.len() + 1])
}

fn scalar_end(value: &str) -> Option<usize> {
    if !value.starts_with('"') {
        return memchr::memchr2(b',', b'}', value.as_bytes());
    }
    let mut offset = 1;
    loop {
        offset += memchr::memchr2(b'"', b'\\', value.as_bytes().get(offset..)?)?;
        if value.as_bytes()[offset] == b'"' {
            return Some(offset + 1);
        }
        offset += 2;
    }
}

pub fn setting_string(value: &str) -> Option<String> {
    if memchr(b'\\', value.as_bytes()).is_none() {
        Some(value.strip_prefix('"')?.strip_suffix('"')?.to_owned())
    } else {
        serde_json::from_str(value).ok()
    }
}

fn number(digits: &str) -> Option<u64> {
    let end = digits
        .bytes()
        .position(|byte| !byte.is_ascii_digit())
        .unwrap_or(digits.len());
    digits[..end].parse().ok()
}

// Valid Windows paths cannot contain a double quote. Backslashes encoded
// by the host remain doubled until we split off the directory prefix.
fn string(text: &str) -> Option<(&str, &str)> {
    let text = text.strip_prefix('"')?;
    let end = memchr(b'"', text.as_bytes())?;
    Some((&text[..end], &text[end + 1..]))
}

fn selection_in(directory: &str, mut entries: &str) -> Option<Selection> {
    let directory_path = directory.trim_end_matches(['\\', '/']);
    let mut supported = matches!(directory.as_bytes(), [drive, b':', b'\\' | b'/', ..] if drive.is_ascii_alphabetic());
    let parent = memrchr2(b'\\', b'/', directory_path.as_bytes())
        .map_or("", |at| &directory_path[at + 1..])
        .to_owned();
    let mut selection = Selection {
        text: String::with_capacity(entries.len() / 2),
        names: Vec::with_capacity(VISIBLE),
        total: 0,
        parent,
        supported,
    };
    while !entries.is_empty() {
        if selection.total == VISIBLE {
            selection.total += 1 + memchr::memchr_iter(b'}', entries.as_bytes())
                .filter(|&at| entries[at..].starts_with(r#"},{""#))
                .count();
            break;
        }
        let entry = entries.strip_prefix('{')?;
        let (path, is_directory, rest) = selected_entry(entry)?;
        if let Some((folder, leaf)) = path.and_then(|path| {
            let slash = memrchr2(b'\\', b'/', path.as_bytes())?;
            Some((&path[..slash], &path[slash + 1..]))
        }) {
            supported &= folder.trim_end_matches('\\') == directory_path
                && !leaf.is_empty()
                && !is_directory;
            let start = selection.text.len();
            selection.text.push_str(leaf);
            selection.names.push(start..selection.text.len());
        } else {
            supported = false;
        }
        selection.total += 1;
        entries = rest.strip_prefix(',').unwrap_or(rest);
    }
    selection.supported = supported;
    Some(selection)
}

fn selected_entry(entry: &str) -> Option<(Option<&str>, bool, &str)> {
    if let Some(entry) = entry.strip_prefix(r#""directory":"#) {
        let (is_dir, entry) = boolean(entry)?;
        let (path, rest) = optional_path(entry.strip_prefix(r#","path":"#)?)?;
        Some((path, is_dir, rest.strip_prefix('}')?))
    } else {
        let (path, rest) = optional_path(entry.strip_prefix(r#""path":"#)?)?;
        let (is_dir, rest) = boolean(rest.strip_prefix(r#","directory":"#)?)?;
        Some((path, is_dir, rest.strip_prefix('}')?))
    }
}

fn boolean(text: &str) -> Option<(bool, &str)> {
    if let Some(rest) = text.strip_prefix("false") {
        Some((false, rest))
    } else {
        text.strip_prefix("true").map(|rest| (true, rest))
    }
}

fn optional_path(text: &str) -> Option<(Option<&str>, &str)> {
    if let Some(rest) = text.strip_prefix("null") {
        Some((None, rest))
    } else {
        string(text).map(|(path, rest)| (Some(path), rest))
    }
}
