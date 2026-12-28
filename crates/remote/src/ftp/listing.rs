//! RFC 3659 MLSD, with Unix and DOS LIST as fallbacks.
use iris_core::{Entry, EntryKind};

use super::{Result, invalid};

#[cfg(test)]
pub(super) fn parse(text: &str, modern: bool) -> Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for line in text.lines().filter(|l| !l.is_empty()) {
        if let Some(e) = parse_line(line, modern)? {
            entries.push(e);
        }
    }
    Ok(entries)
}

pub(super) fn parse_line(line: &str, modern: bool) -> Result<Option<Entry>> {
    let entry = if modern {
        mlsd(line)?
    } else if line.starts_with("total ") {
        None
    } else {
        Some(list(line)?)
    };
    Ok(entry.filter(|e| crate::hub::plain_name(&e.name) && !e.name.contains(char::is_control)))
}

pub(super) fn mlst(line: &str, expected: &str) -> Option<Entry> {
    let (facts, path) = line.trim_start().split_once(' ')?;
    let name = path.trim_end_matches('/').rsplit('/').next()?;
    if name != expected || !crate::hub::plain_name(name) || name.contains(char::is_control) {
        return None;
    }
    mlsd(&format!("{facts} {name}")).ok().flatten()
}

fn mlsd(line: &str) -> Result<Option<Entry>> {
    let (facts, name) = line.trim_start().split_once(' ').ok_or_else(invalid)?;
    let mut kind = None;
    let mut size = 0;
    let mut modified = None;
    for fact in facts.split(';').filter(|s| !s.is_empty()) {
        let (key, value) = fact.split_once('=').ok_or_else(invalid)?;
        if key.eq_ignore_ascii_case("type") {
            kind = Some(match value.to_ascii_lowercase().as_str() {
                "cdir" | "pdir" => return Ok(None),
                "dir" => EntryKind::Dir,
                "file" => EntryKind::File,
                _ => EntryKind::Link { is_dir: false },
            });
        } else if key.eq_ignore_ascii_case("size") {
            size = value.parse().map_err(|_err| invalid())?;
        } else if key.eq_ignore_ascii_case("modify")
            && let Some(date) = value.get(..14)
        {
            modified = jiff::Timestamp::strptime("%Y%m%d%H%M%S%z", format!("{date}+0000"))
                .ok()
                .map(Into::into);
        }
    }
    Ok(Some(Entry::new(
        name,
        kind.ok_or_else(invalid)?,
        size,
        modified,
        0,
    )))
}

fn field<'a>(rest: &mut &'a str) -> Result<&'a str> {
    let (first, tail) = rest
        .trim_start()
        .split_once(char::is_whitespace)
        .ok_or_else(invalid)?;
    *rest = tail;
    Ok(first)
}

fn list(mut line: &str) -> Result<Entry> {
    let mode = field(&mut line)?;
    let (kind, size) = if mode.starts_with(['d', '-', 'l']) {
        for _ in 0..3 {
            field(&mut line)?;
        } // links, owner, group
        let size = field(&mut line)?.parse().map_err(|_err| invalid())?;
        for _ in 0..3 {
            field(&mut line)?;
        } // month, day, year/time
        let kind = if mode.starts_with('d') {
            EntryKind::Dir
        } else if mode.starts_with('l') {
            if let Some((name, _)) = line.split_once(" -> ") {
                line = name;
            }
            EntryKind::Link { is_dir: false }
        } else {
            EntryKind::File
        };
        (kind, size)
    } else if mode.starts_with(|c: char| c.is_ascii_digit()) {
        field(&mut line)?; // time
        let value = field(&mut line)?;
        line = line.trim_start();
        if value.eq_ignore_ascii_case("<DIR>") {
            (EntryKind::Dir, 0)
        } else {
            (EntryKind::File, value.parse().map_err(|_err| invalid())?)
        }
    } else {
        return Err(invalid());
    };
    Ok(Entry::new(line, kind, size, None, 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn machine_listing() {
        let rows = parse("type=cdir; .\r\ntype=pdir; ..\r\nType=file;Modify=20260401010203.000;Size=45; 文件 a.txt\r\ntype=dir; ../bad\r\n", true).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(&*rows[0].name, "文件 a.txt");
        assert_eq!(rows[0].size, 45);
        assert!(rows[0].modified.is_some());
    }

    #[test]
    fn legacy_listings() {
        let rows = parse("total 2\n-rw-r--r-- 1 me staff 23 Jan 28 09:03 a b.txt\nlrwxrwxrwx 1 user group 6 Feb 1 2023 link -> /other\n05-04-23  10:01AM       <DIR>          docs\n", false).unwrap();
        assert_eq!(&*rows[0].name, "a b.txt");
        assert_eq!(rows[1].kind, EntryKind::Link { is_dir: false });
        assert_eq!(&*rows[2].name, "docs");
        assert!(rows[2].is_dir_like());
    }
}
