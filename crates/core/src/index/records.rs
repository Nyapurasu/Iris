//! A parent prefix is defined inline on first use. Read it once per batch and
//! validate it before constructing any child paths. The service publishes a
//! batch only after the entire enclosing frame has passed validation.
use super::{Overlay, Seen, persist::bad_format};
use std::{
    collections::HashMap,
    io,
    path::{Component, Path, PathBuf},
};

const MAX_PATH: usize = 64 * 1024;
// Bound expansion even if a damaged batch references a long prefix repeatedly.
const MAX_EXPANDED: usize = 256 * 1024 * 1024;

fn put_text(bytes: &mut Vec<u8>, text: &str) -> io::Result<()> {
    let len = u16::try_from(text.len()).map_err(|_invalid| bad_format())?;
    bytes.extend(len.to_le_bytes());
    bytes.extend_from_slice(text.as_bytes());
    Ok(())
}

fn take<'a>(input: &mut &'a [u8], len: usize) -> io::Result<&'a [u8]> {
    let (head, rest) = input.split_at_checked(len).ok_or_else(bad_format)?;
    *input = rest;
    Ok(head)
}

fn number<const N: usize>(input: &mut &[u8]) -> io::Result<[u8; N]> {
    take(input, N)?.try_into().map_err(|_invalid| bad_format())
}

fn text<'a>(input: &mut &'a [u8]) -> io::Result<&'a str> {
    let len = usize::from(u16::from_le_bytes(number(input)?));
    std::str::from_utf8(take(input, len)?).map_err(|_invalid| bad_format())
}

fn read_path<'a>(
    input: &mut &'a [u8],
    dirs: &mut Vec<&'a str>,
    roots: &[PathBuf],
    remaining: &mut usize,
) -> io::Result<PathBuf> {
    let id = u32::from_le_bytes(number(input)?) as usize;
    if id == dirs.len() {
        let parent = text(input)?;
        let path = Path::new(parent);
        if !parent.ends_with(['\\', '/'])
            || parent.contains('\0')
            || !roots.iter().any(|r| path.starts_with(r))
            || path.components().any(|c| matches!(c, Component::ParentDir))
        {
            return Err(bad_format());
        }
        dirs.push(parent);
    }
    let dir = dirs.get(id).ok_or_else(bad_format)?;
    let name = text(input)?;
    // A root or trailing separator is represented by an empty leaf.
    if matches!(name, "." | "..")
        || name.contains(['\\', '/', '\0'])
        || dir.len() + name.len() > MAX_PATH
    {
        return Err(bad_format());
    }
    *remaining = remaining
        .checked_sub(dir.len() + name.len())
        .ok_or_else(bad_format)?;
    let mut path = String::with_capacity(dir.len() + name.len());
    path.push_str(dir);
    path.push_str(name);
    Ok(path.into())
}

fn write_path<'a>(
    dirs: &mut HashMap<&'a str, u32>,
    bytes: &mut Vec<u8>,
    path: &'a Path,
) -> io::Result<()> {
    let path = path.to_str().ok_or_else(bad_format)?;
    let sep = path.rfind(['\\', '/']).ok_or_else(bad_format)?;
    let (prefix, name) = path.split_at(sep + 1);
    if path.len() > MAX_PATH {
        return Err(bad_format());
    }
    let next = dirs.len() as u32;
    let id = *dirs.entry(prefix).or_insert(next);
    bytes.extend(id.to_le_bytes());
    if id == next {
        put_text(bytes, prefix)?;
    }
    put_text(bytes, name)
}

impl Overlay {
    /// Write (after, through] without constructing another overlay or cloning paths.
    pub(crate) fn write_records(
        &self,
        bytes: &mut Vec<u8>,
        after: u64,
        through: u64,
    ) -> io::Result<usize> {
        let mut dirs = HashMap::<&str, u32>::new();
        let mut remaining = MAX_EXPANDED;
        let start = bytes.len();
        bytes.extend([0; 8]);
        let mut added = 0u32;
        let mut removed = 0u32;
        for (path, (seen, seq)) in &self.added {
            if *seq <= after || *seq > through {
                continue;
            }
            remaining = remaining
                .checked_sub(path.as_os_str().len())
                .ok_or_else(bad_format)?;
            write_path(&mut dirs, bytes, path)?;
            bytes.extend([
                seen.stored_kind(),
                u8::from(seen.hidden) | (u8::from(seen.cloud) << 1) | (seen.attrs << 2),
            ]);
            bytes.extend(seen.size.to_le_bytes());
            bytes.extend(seen.modified.to_le_bytes());
            added += 1;
        }
        for (path, seq) in &self.removed {
            if *seq <= after || *seq > through {
                continue;
            }
            remaining = remaining
                .checked_sub(path.as_os_str().len())
                .ok_or_else(bad_format)?;
            write_path(&mut dirs, bytes, path)?;
            removed += 1;
        }
        bytes[start..start + 4].copy_from_slice(&added.to_le_bytes());
        bytes[start + 4..start + 8].copy_from_slice(&removed.to_le_bytes());
        Ok(added as usize + removed as usize)
    }

    pub(crate) fn read_records(input: &mut &[u8], roots: &[PathBuf]) -> io::Result<Self> {
        let added = u32::from_le_bytes(number(input)?) as usize;
        let removed = u32::from_le_bytes(number(input)?) as usize;
        if added
            .saturating_mul(24)
            .saturating_add(removed.saturating_mul(6))
            > input.len()
        {
            return Err(bad_format());
        }
        let mut dirs = Vec::new();
        let mut remaining = MAX_EXPANDED;
        let mut result = Self::default();
        result
            .added
            .try_reserve(added.min(200_000))
            .map_err(|_invalid| bad_format())?;
        result
            .removed
            .try_reserve(removed.min(200_000))
            .map_err(|_invalid| bad_format())?;
        for _ in 0..added {
            let path = read_path(input, &mut dirs, roots, &mut remaining)?;
            let [kind, flags] = number(input)?;
            if kind > 2 {
                return Err(bad_format());
            }
            let seen = Seen {
                is_dir: kind != 0,
                hidden: flags & 1 != 0,
                cloud: flags & 2 != 0,
                attrs: (flags >> 2) | if kind == 2 { super::INCOMPLETE } else { 0 },
                size: u64::from_le_bytes(number(input)?),
                modified: u64::from_le_bytes(number(input)?),
            };
            result.seq += 1;
            result.added.insert(path, (seen, result.seq));
        }
        for _ in 0..removed {
            let path = read_path(input, &mut dirs, roots, &mut remaining)?;
            result.record(path, None);
        }
        if result.len() != added + removed {
            return Err(bad_format());
        }
        Ok(result)
    }
}
