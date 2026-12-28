//! Type-to-select in the file list.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::entry::Entry;

/// Type-to-select in the list, matching Windows Explorer.
#[derive(Debug, Default)]
pub struct TypeAhead {
    buffer: String,
    last_input: Option<Instant>,
    /// Lowercase pinyin spellings of names with Han characters, filled as the pinyin pass
    /// reaches them (#659) and dropped when a new prefix starts. A name's spellings never change.
    spelled: HashMap<Arc<str>, Vec<String>>,
    spelling: crate::Transliteration,
}

/// Pause after which the next key starts a new prefix.
const TYPEAHEAD_TIMEOUT: Duration = Duration::from_millis(1000);

impl TypeAhead {
    /// Feeds a typed character and returns the index to select. `current` is the current selection.
    pub fn input(
        &mut self,
        text: &str,
        now: Instant,
        entries: &[Entry],
        current: Option<usize>,
    ) -> Option<usize> {
        self.input_by(
            text,
            now,
            current,
            entries.len(),
            |i| entries[i].shown_name(),
            |prefix, start| find_prefix(entries, prefix, start),
        )
    }

    /// A list with its own identities and order, without building a second set of entries.
    pub fn input_names<'a>(
        &mut self,
        text: &str,
        now: Instant,
        current: Option<usize>,
        len: usize,
        name: impl Fn(usize) -> &'a str + Copy,
    ) -> Option<usize> {
        if len == 0 {
            return None;
        }
        self.input_by(text, now, current, len, name, |prefix, start| {
            let start = start % len;
            (start..len).chain(0..start).find(|&i| {
                let mut letters = name(i).chars().flat_map(char::to_lowercase);
                prefix.chars().all(|c| letters.next() == Some(c))
            })
        })
    }

    fn input_by<'a>(
        &mut self,
        text: &str,
        now: Instant,
        current: Option<usize>,
        len: usize,
        name: impl Fn(usize) -> &'a str + Copy,
        find: impl Fn(&str, usize) -> Option<usize>,
    ) -> Option<usize> {
        if self
            .last_input
            .is_none_or(|t| now.duration_since(t) > TYPEAHEAD_TIMEOUT)
        {
            self.buffer.clear();
            self.spelled.clear();
        }
        self.last_input = Some(now);
        self.buffer.push_str(&text.to_lowercase());

        // Same character repeated: cycle through items starting with it.
        let mut chars = self.buffer.chars();
        let first = chars.next()?;
        let cycling = self.buffer.chars().count() > 1 && chars.all(|c| c == first);
        if cycling {
            let mut buf = [0u8; 4];
            let prefix = first.encode_utf8(&mut buf);
            let start = current.map_or(0, |c| c + 1);
            return find(prefix, start).or_else(|| self.find_spelled(len, name, prefix, start));
        }
        // Otherwise search from the current item, inclusive, so typing more letters stays put.
        let start = current.unwrap_or(0);
        find(&self.buffer, start).or_else(|| {
            let typed = std::mem::take(&mut self.buffer);
            let found = self.find_spelled(len, name, &typed, start);
            self.buffer = typed;
            found
        })
    }

    /// First item from `start` (wrapping around) with a Chinese name whose pinyin, full or
    /// initials, starts with the typed text (`wd` or `wendang` for 文档, #659). Only tried when
    /// no name starts with it. Names without Han characters cost one ASCII check; the others
    /// are spelled once per typing and stop at the first match.
    fn find_spelled<'a>(
        &mut self,
        n: usize,
        name_at: impl Fn(usize) -> &'a str,
        typed: &str,
        start: usize,
    ) -> Option<usize> {
        let spelling = crate::Transliteration::active();
        if self.spelling != spelling {
            self.spelling = spelling;
            self.spelled.clear();
        }
        if spelling == crate::Transliteration::default() {
            return None;
        }
        if n == 0 {
            return None;
        }
        let start = start % n;
        for i in (start..n).chain(0..start) {
            let name = name_at(i);
            if !spelling.has_aliases(name) {
                continue;
            }
            if self.spelled.len() >= 4096 {
                self.spelled.clear();
            }
            let spelled = self.spelled.entry(Arc::from(name)).or_insert_with(|| {
                spelling
                    .spellings(name)
                    .into_iter()
                    .map(|s| s.to_lowercase())
                    .collect()
            });
            if spelled.iter().any(|s| s.starts_with(typed)) {
                return Some(i);
            }
        }
        None
    }

    /// A type-ahead is in progress (last key still within the timeout), so space is part of
    /// the name rather than quick preview.
    pub fn is_typing(&self, now: Instant) -> bool {
        !self.buffer.is_empty()
            && self
                .last_input
                .is_some_and(|t| now.duration_since(t) <= TYPEAHEAD_TIMEOUT)
    }

    /// Forgets the typed prefix (e.g. after navigating).
    pub fn reset(&mut self) {
        self.buffer.clear();
        self.spelled.clear();
        self.last_input = None;
    }
}

/// First item from `start` (wrapping around) whose lowercase name starts with `prefix`.
pub fn find_prefix(entries: &[Entry], prefix: &str, start: usize) -> Option<usize> {
    let n = entries.len();
    if n == 0 {
        return None;
    }
    let start = start % n;
    (start..n)
        .chain(0..start)
        .find(|&i| entries[i].shown_key().starts_with(prefix))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::EntryKind;

    fn list(names: &[&str]) -> Vec<Entry> {
        names
            .iter()
            .map(|n| Entry::new(*n, EntryKind::File, 0, None, 0))
            .collect()
    }

    #[test]
    fn prefix_and_cycle() {
        let e = list(&["alpha", "beta", "bravo", "charlie"]);
        let mut t = TypeAhead::default();
        let now = Instant::now();
        assert_eq!(t.input("b", now, &e, Some(0)), Some(1));
        assert_eq!(t.input("r", now, &e, Some(1)), Some(2));
        t.reset();
        assert_eq!(t.input("b", now, &e, Some(0)), Some(1));
        assert_eq!(t.input("b", now, &e, Some(1)), Some(2));
        assert_eq!(t.input("b", now, &e, Some(2)), Some(1));
        // Starts over after the timeout.
        let later = now + Duration::from_secs(2);
        assert_eq!(t.input("C", later, &e, Some(1)), Some(3));
    }

    fn type_all(
        t: &mut TypeAhead,
        e: &[Entry],
        text: &str,
        mut at: Option<usize>,
    ) -> Option<usize> {
        let now = Instant::now();
        for c in text.chars() {
            at = t.input(&c.to_string(), now, e, at);
        }
        at
    }

    #[test]
    fn chinese_names_are_found_by_pinyin() {
        let _policy = crate::Transliteration::pinyin_for_test();
        let e = list(&["alpha.txt", "文档", "照片"]);
        let mut t = TypeAhead::default();
        // Initials and full pinyin (#659).
        assert_eq!(type_all(&mut t, &e, "wd", Some(0)), Some(1));
        t.reset();
        assert_eq!(type_all(&mut t, &e, "wendang", Some(0)), Some(1));
        t.reset();
        assert_eq!(type_all(&mut t, &e, "zp", Some(0)), Some(2));
        t.reset();
        assert_eq!(type_all(&mut t, &e, "zhaopian", Some(0)), Some(2));
        t.reset();
        assert_eq!(type_all(&mut t, &e, "wx", Some(0)), None);
    }

    #[test]
    fn a_name_match_wins_over_pinyin() {
        let _policy = crate::Transliteration::pinyin_for_test();
        let e = list(&["文档", "wd-notes.txt"]);
        let mut t = TypeAhead::default();
        assert_eq!(type_all(&mut t, &e, "wd", Some(0)), Some(1));
    }

    #[test]
    fn mixed_names_and_no_han_names() {
        let _policy = crate::Transliteration::pinyin_for_test();
        let e = list(&["readme.md", "2024文档.txt"]);
        let mut t = TypeAhead::default();
        assert_eq!(type_all(&mut t, &e, "2024wd", Some(0)), Some(1));
        t.reset();
        // Nothing has Han characters: no match stays no match.
        let plain = list(&["alpha", "beta"]);
        assert_eq!(type_all(&mut t, &plain, "wd", Some(0)), None);
    }

    #[test]
    fn repeated_letter_cycles_pinyin_matches() {
        let _policy = crate::Transliteration::pinyin_for_test();
        let e = list(&["文档", "文件", "照片"]);
        let mut t = TypeAhead::default();
        assert_eq!(type_all(&mut t, &e, "w", Some(2)), Some(0));
        assert_eq!(type_all(&mut t, &e, "w", Some(0)), Some(1));
        assert_eq!(type_all(&mut t, &e, "w", Some(1)), Some(0));
    }
}
