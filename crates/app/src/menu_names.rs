//! Names of files in the menu items other programs add, as in `Add to "report.zip"`: cut out of
//! them, so an item is the same one for every file, and so what Iris keeps of a menu on disk
//! holds no name of a file or folder the user has.

use std::path::Path;

/// Stands for a name that was cut out.
const CUT: char = '…';
/// Programs shorten a long name: its first characters, this many, are enough to tell it by.
const SHORTENED: usize = 8;
/// How many of the items a menu is for are looked for in its labels, which name one or two.
const ITEMS: usize = 4;

/// `label` without what is in quotes, usually a file's name.
pub(crate) fn without_quoted(label: &str) -> String {
    quoted_key(label, false)
}

pub(crate) fn matches_pin(pin: &str, key: &str) -> bool {
    pin == key || (key.contains(CUT) && without_quoted(pin) == key)
}
pub(crate) fn has_pin(keys: &[String], key: &str) -> bool {
    keys.iter().any(|k| k == key)
        || keys.iter().filter(|k| matches_pin(k, key)).take(2).count() == 1
}

pub(crate) fn quoted_key(label: &str, keep_type: bool) -> String {
    let mut start = 0;
    let mut out = String::with_capacity(label.len());
    let mut closing: Option<char> = None;
    for (i, c) in label.char_indices() {
        match closing {
            Some(end) if c == end => {
                if keep_type
                    && let Some((_, ext)) = label[start..i].rsplit_once('.')
                    && ext.len() <= 16
                    && ext.bytes().any(|b| b.is_ascii_alphabetic())
                    && ext.bytes().all(|b| b.is_ascii_alphanumeric())
                {
                    out.push('.');
                    out.push_str(ext);
                }
                out.push(c);
                closing = None;
            }
            Some(_) => {}
            None => {
                out.push(c);
                let end = match c {
                    '"' => Some('"'),
                    '“' => Some('”'),
                    // CJK corner brackets, used in localized labels on zh/ja systems.
                    '「' => Some('」'),
                    '『' => Some('』'),
                    _ => None,
                };
                if end.is_some() {
                    out.push(CUT);
                    start = i + c.len_utf8();
                    closing = end;
                }
            }
        }
    }
    out.trim().to_string()
}

/// The names `cut` looks for in the labels of a menu for `paths`: the items' own, with and without
/// their extensions, and that of the folder they are in.
pub(crate) fn of_items<'a>(paths: impl IntoIterator<Item = &'a Path>) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let mut add = |name: Option<&std::ffi::OsStr>| {
        let name = name.map_or_default(|n| n.to_string_lossy().into_owned());
        if !name.is_empty() && !names.contains(&name) {
            names.push(name);
        }
    };
    for path in paths.into_iter().take(ITEMS) {
        add(path.file_name());
        add(path.file_stem());
        add(path.parent().and_then(Path::file_name));
    }
    names
}

/// `label` without what is in quotes and without any of `names`, an ellipsis in their place. Where
/// a program shortened a long name, what follows its start goes too.
pub(crate) fn cut(label: &str, names: &[String]) -> String {
    let mut text: Vec<char> = without_quoted(label).chars().collect();
    let names: Vec<Vec<char>> = names.iter().map(|name| name.chars().collect()).collect();
    for name in &names {
        let mut from = 0;
        while let Some(at) = find(&text, name, from, true) {
            text.splice(at..at + name.len(), [CUT]);
            from = at + 1;
        }
    }
    for name in &names {
        if name.len() > SHORTENED
            && let Some(at) = find(&text, &name[..SHORTENED], 0, false)
        {
            text.truncate(at);
            text.push(CUT);
        }
    }
    text.into_iter().collect::<String>().trim().to_owned()
}

/// Where `name` is in `text`, from `from` on, whatever the case, as a word of its own (`whole`) or
/// as the start of one.
fn find(text: &[char], name: &[char], from: usize, whole: bool) -> Option<usize> {
    let last = text.len().checked_sub(name.len())?;
    (from..=last).find(|&at| {
        let end = at + name.len();
        text[at..end].iter().zip(name).all(|(a, b)| same(*a, *b))
            && (at == 0 || parted(text[at - 1], text[at]))
            && (!whole || end == text.len() || parted(text[end - 1], text[end]))
    })
}

fn same(a: char, b: char) -> bool {
    a == b || a.to_lowercase().eq(b.to_lowercase())
}

/// Whether a word may end between `a` and `b`. Only plain Latin letters and digits run on:
/// Chinese, Japanese and Korean labels have no spaces around a name.
const fn parted(a: char, b: char) -> bool {
    !(a.is_ascii_alphanumeric() && b.is_ascii_alphanumeric())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(names: &[&str]) -> Vec<String> {
        names.iter().map(ToString::to_string).collect()
    }

    /// A label is the same for every file once the names are out of it, quoted or not, whatever
    /// else the program made of them.
    #[test]
    fn a_files_name_is_cut_out_of_a_label() {
        let report = names(&["report.docx", "report", "work"]);
        for (label, cut_to) in [
            ("Add to \"report.zip\"", "Add to \"…\""),
            ("Add to report.zip", "Add to ….zip"),
            ("Compare Report.docx", "Compare …"),
            ("Extract to work\\report\\", "Extract to …\\…\\"),
            ("加入到report.zip", "加入到….zip"),
            // Not the name: other words that have it inside.
            ("Reporting tools", "Reporting tools"),
            ("Open workspace", "Open workspace"),
        ] {
            assert_eq!(cut(label, &report), cut_to, "{label}");
        }
        let cjk = names(&["報告.docx", "報告"]);
        assert_eq!(cut("加入到報告.zip", &cjk), "加入到….zip");
    }

    /// A long name is often shortened in a label: nothing of it stays.
    #[test]
    fn a_shortened_name_goes_with_what_follows_it() {
        let long = names(&["quarterly figures 2026.xlsx", "quarterly figures 2026"]);
        assert_eq!(cut("Add to quarterly fig...2026.7z", &long), "Add to …");
        assert_eq!(
            cut("Add to quarterly figures 2026.7z", &long),
            "Add to ….7z"
        );
    }

    /// An ellipsis as a file's name doesn't hang the search.
    #[test]
    fn a_file_named_like_the_mark_is_cut_once() {
        assert_eq!(cut("Open … now", &names(&["…"])), "Open … now");
        assert_eq!(cut("", &names(&["a"])), "");
    }

    #[test]
    #[cfg_attr(not(windows), ignore = "written with Windows paths")]
    fn the_names_are_the_items_and_their_folders() {
        let paths = [r"C:\work\a.txt", r"C:\work\b.txt"].map(Path::new);
        assert_eq!(of_items(paths), ["a.txt", "a", "work", "b.txt", "b"]);
        assert!(of_items([Path::new(r"C:\")]).is_empty());
    }
}

#[test]
fn legacy_pin_keeps_its_handler_only_when_unambiguous() {
    let old = without_quoted("Add to \"item.zip\"");
    let zip = quoted_key("Add to \"other.zip\"", true);
    let rar = quoted_key("Add to \"other.rar\"", true);
    assert!(has_pin(std::slice::from_ref(&zip), &old));
    assert!(!has_pin(&[zip.clone(), rar.clone()], &old));
    assert!(has_pin(&[zip.clone(), rar], &zip));
}
