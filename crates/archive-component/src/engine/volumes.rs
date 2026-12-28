//! A seekable, read-only view over split archives. The volumes stay on disk.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

const MAX_PARTS: u32 = 9999;

#[derive(Debug)]
pub(super) struct Volumes {
    parts: Vec<(u64, PathBuf)>,
    current: Option<(usize, File)>,
    position: u64,
    len: u64,
    /// A normalized ZIP central directory at the end of the original file data.
    zip_tail: Option<(u64, File)>,
}

impl Volumes {
    pub(super) fn open(paths: Vec<PathBuf>) -> io::Result<Self> {
        let mut parts = Vec::with_capacity(paths.len());
        let mut len = 0u64;
        for path in paths {
            let size = std::fs::metadata(&path)
                .map_err(|error| {
                    io::Error::new(error.kind(), format!("{}: {error}", path.display()))
                })?
                .len();
            if size == 0 {
                return Err(invalid("Empty archive part"));
            }
            parts.push((len, path));
            len = len
                .checked_add(size)
                .ok_or_else(|| invalid("Archive size overflow"))?;
        }
        Ok(Self {
            parts,
            current: None,
            position: 0,
            len,
            zip_tail: None,
        })
    }

    pub(super) fn numbered(first: &Path) -> io::Result<Self> {
        let name = first
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| invalid("Invalid archive part name"))?;
        let stem = name
            .strip_suffix("001")
            .ok_or_else(|| invalid("Expected the .001 part"))?;
        let parent = first
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let mut parts = std::collections::BTreeMap::new();
        for entry in std::fs::read_dir(parent)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let Some(prefix) = name.get(..stem.len()) else {
                continue;
            };
            let tail = &name[stem.len()..];
            if prefix.eq_ignore_ascii_case(stem)
                && tail.len() >= 3
                && tail.bytes().all(|byte| byte.is_ascii_digit())
                && let Ok(number @ 1..=MAX_PARTS) = tail.parse::<u32>()
                && format!("{number:03}") == tail
            {
                parts.insert(number, entry.path());
            }
        }
        let last = parts.last_key_value().map_or(1, |(&number, _)| number);
        let paths = (1..=last)
            .map(|number| {
                parts.remove(&number).ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::NotFound,
                        format!("Missing archive part {stem}{number:03}"),
                    )
                })
            })
            .collect::<io::Result<Vec<_>>>()?;
        Self::open(paths)
    }

    /// Recognizes disk-numbered ZIPs opened through their last volume (`.zip`).
    pub(super) fn zip(path: &Path, file: &mut File) -> io::Result<Option<Self>> {
        let size = file.metadata()?.len();
        let len = usize::try_from(size.min(65_557 + 20)).unwrap_or_default();
        let mut tail = vec![0; len];
        file.seek(SeekFrom::Start(size - len as u64))?;
        file.read_exact(&mut tail)?;
        file.rewind()?;
        let Some((at, end)) = tail.windows(22).enumerate().rev().find(|(at, bytes)| {
            bytes.starts_with(b"PK\x05\x06") && at + 22 + usize::from(u16_at(bytes, 20)) == len
        }) else {
            return Ok(None);
        };
        let locator = at
            .checked_sub(20)
            .map(|start| &tail[start..at])
            .filter(|bytes| bytes.starts_with(b"PK\x06\x07"));
        let disks =
            locator.map_or_else(|| u32::from(u16_at(end, 4)) + 1, |bytes| u32_at(bytes, 16));
        if disks <= 1 {
            return Ok(None);
        }
        if disks > MAX_PARTS {
            return Err(invalid("Too many ZIP parts"));
        }
        let paths = (1..disks)
            .map(|number| path.with_extension(format!("z{number:02}")))
            .chain(std::iter::once(path.to_path_buf()))
            .collect();
        let mut reader = Self::open(paths)?;
        let end_at = reader.len - (len - at) as u64;
        reader.normalize_zip(end_at, &tail[at..], locator)?;
        reader.rewind()?;
        Ok(Some(reader))
    }

    fn part_offset(&self, disk: u32, relative: u64) -> io::Result<u64> {
        let disk = disk as usize;
        let &(start, _) = self
            .parts
            .get(disk)
            .ok_or_else(|| invalid("Invalid ZIP disk number"))?;
        let end = self.parts.get(disk + 1).map_or(self.len, |part| part.0);
        start
            .checked_add(relative)
            .filter(|&position| position <= end)
            .ok_or_else(|| invalid("ZIP offset outside its disk"))
    }

    fn normalize_zip(&mut self, at: u64, end: &[u8], locator: Option<&[u8]>) -> io::Result<()> {
        let (directory, entries, size) = if let Some(locator) = locator {
            let zip64_at = self.part_offset(u32_at(locator, 4), u64_at(locator, 8))?;
            let mut header = [0; 56];
            self.seek(SeekFrom::Start(zip64_at))?;
            self.read_exact(&mut header)?;
            if !header.starts_with(b"PK\x06\x06") {
                return Err(invalid("Missing ZIP64 end record"));
            }
            (
                self.part_offset(u32_at(&header, 20), u64_at(&header, 48))?,
                u64_at(&header, 32),
                u64_at(&header, 40),
            )
        } else {
            (
                self.part_offset(u32::from(u16_at(end, 6)), u64::from(u32_at(end, 16)))?,
                u64::from(u16_at(end, 10)),
                u64::from(u32_at(end, 12)),
            )
        };
        let end_directory = directory
            .checked_add(size)
            .filter(|&end| end <= at)
            .ok_or_else(|| invalid("Invalid ZIP directory size"))?;
        if entries > size / 46 {
            return Err(invalid("Invalid ZIP entry count"));
        }
        // Only the directory is copied. File data stays in the original volumes. The new
        // directory can contain ZIP64 offsets even when the original disk-relative ones fit
        // in 32 bits.
        let mut tail = io::BufWriter::new(tempfile::tempfile()?);
        self.seek(SeekFrom::Start(directory))?;
        for _ in 0..entries {
            self.normalize_entry(end_directory, &mut tail)?;
        }
        let size = tail.stream_position()?;
        let zip64_at = directory
            .checked_add(size)
            .ok_or_else(|| invalid("Archive size overflow"))?;
        tail.write_all(b"PK\x06\x06")?;
        tail.write_all(&44u64.to_le_bytes())?;
        tail.write_all(&45u16.to_le_bytes())?;
        tail.write_all(&45u16.to_le_bytes())?;
        tail.write_all(&[0; 8])?;
        tail.write_all(&entries.to_le_bytes())?;
        tail.write_all(&entries.to_le_bytes())?;
        tail.write_all(&size.to_le_bytes())?;
        tail.write_all(&directory.to_le_bytes())?;
        tail.write_all(b"PK\x06\x07")?;
        tail.write_all(&0u32.to_le_bytes())?;
        tail.write_all(&zip64_at.to_le_bytes())?;
        tail.write_all(&1u32.to_le_bytes())?;
        let mut end = end.to_vec();
        end[4..8].fill(0);
        end[8..20].fill(255);
        tail.write_all(&end)?;
        let len = tail.stream_position()?;
        self.len = directory
            .checked_add(len)
            .ok_or_else(|| invalid("Archive size overflow"))?;
        self.zip_tail = Some((
            directory,
            tail.into_inner().map_err(io::IntoInnerError::into_error)?,
        ));
        Ok(())
    }

    fn normalize_entry(&mut self, directory_end: u64, tail: &mut impl Write) -> io::Result<()> {
        let mut header = [0; 46];
        self.read_exact(&mut header)?;
        if !header.starts_with(b"PK\x01\x02") {
            return Err(invalid("Invalid ZIP directory entry"));
        }
        let name_len = usize::from(u16_at(&header, 28));
        let extra_len = usize::from(u16_at(&header, 30));
        let comment_len = usize::from(u16_at(&header, 32));
        let end = self
            .position
            .checked_add((name_len + extra_len + comment_len) as u64)
            .filter(|&end| end <= directory_end);
        if end.is_none() {
            return Err(invalid("ZIP directory entry is truncated"));
        }
        let mut fields = vec![0; name_len + extra_len + comment_len];
        self.read_exact(&mut fields)?;
        let extras = &fields[name_len..name_len + extra_len];
        let mut payload = Vec::with_capacity(24);
        let original = zip64_field(extras)?;
        let mut zip64 = original
            .as_ref()
            .map_or(&[][..], |range| &extras[range.start + 4..range.end]);
        for at in [24, 20] {
            if u32_at(&header, at) == u32::MAX {
                payload.extend(take(&mut zip64, 8)?);
            }
        }
        let mut offset = u64::from(u32_at(&header, 42));
        if offset == u64::from(u32::MAX) {
            offset = u64_at(take(&mut zip64, 8)?, 0);
        }
        let mut disk = u32::from(u16_at(&header, 34));
        if disk == u32::from(u16::MAX) {
            disk = u32_at(take(&mut zip64, 4)?, 0);
        }
        let offset = self.part_offset(disk, offset)?;
        let short_offset = u32::try_from(offset).unwrap_or(u32::MAX);
        if short_offset == u32::MAX {
            payload.extend(offset.to_le_bytes());
            let version = u16_at(&header, 6).max(45);
            header[6..8].copy_from_slice(&version.to_le_bytes());
        }
        let original_len = original.as_ref().map_or(0, std::ops::Range::len);
        let added = if payload.is_empty() {
            0
        } else {
            4 + payload.len()
        };
        let new_len = u16::try_from(extra_len - original_len + added)
            .map_err(|_error| invalid("ZIP extra fields are too large"))?;
        header[30..32].copy_from_slice(&new_len.to_le_bytes());
        header[34..36].fill(0);
        header[42..46].copy_from_slice(&short_offset.to_le_bytes());
        tail.write_all(&header)?;
        tail.write_all(&fields[..name_len])?;
        if !payload.is_empty() {
            tail.write_all(&1u16.to_le_bytes())?;
            let payload_len = u16::try_from(payload.len())
                .map_err(|_error| invalid("ZIP64 extra fields are too large"))?;
            tail.write_all(&payload_len.to_le_bytes())?;
            tail.write_all(&payload)?;
        }
        if let Some(range) = original {
            tail.write_all(&extras[..range.start])?;
            tail.write_all(&extras[range.end..])?;
        } else {
            tail.write_all(extras)?;
        }
        tail.write_all(&fields[name_len + extra_len..])?;
        Ok(())
    }
}

impl Read for Volumes {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() || self.position >= self.len {
            return Ok(0);
        }
        if let Some((at, tail)) = self.zip_tail.as_mut()
            && self.position >= *at
        {
            tail.seek(SeekFrom::Start(self.position - *at))?;
            let n = tail.read(out)?;
            self.position += n as u64;
            return Ok(n);
        }
        let disk = self.parts.partition_point(|part| part.0 <= self.position) - 1;
        let (start, path) = &self.parts[disk];
        if self
            .current
            .as_ref()
            .is_none_or(|(index, _)| *index != disk)
        {
            self.current = Some((disk, File::open(path)?));
        }
        let Some((_, file)) = self.current.as_mut() else {
            return Err(invalid("Archive volume is unavailable"));
        };
        file.seek(SeekFrom::Start(self.position - start))?;
        let end = self
            .parts
            .get(disk + 1)
            .map_or(self.len, |part| part.0)
            .min(self.zip_tail.as_ref().map_or(self.len, |(at, _)| *at));
        let available = out
            .len()
            .min(usize::try_from(end - self.position).unwrap_or(usize::MAX));
        let n = file.read(&mut out[..available])?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.position += n as u64;
        Ok(n)
    }
}

impl Seek for Volumes {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        self.position = match from {
            SeekFrom::Start(position) => Some(position),
            SeekFrom::Current(offset) => self.position.checked_add_signed(offset),
            SeekFrom::End(offset) => self.len.checked_add_signed(offset),
        }
        .ok_or_else(|| invalid("Invalid archive seek"))?;
        Ok(self.position)
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn zip64_field(extras: &[u8]) -> io::Result<Option<std::ops::Range<usize>>> {
    let mut start = 0;
    while let Some(header) = extras.get(start..start + 4) {
        let end = start + 4 + usize::from(u16_at(header, 2));
        if end > extras.len() {
            return Err(invalid("Invalid ZIP extra field"));
        }
        if u16_at(header, 0) == 1 {
            return Ok(Some(start..end));
        }
        start = end;
    }
    Ok(None)
}

fn take<'a>(bytes: &mut &'a [u8], length: usize) -> io::Result<&'a [u8]> {
    let (head, tail) = bytes
        .split_at_checked(length)
        .ok_or_else(|| invalid("Missing ZIP64 field"))?;
    *bytes = tail;
    Ok(head)
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(std::array::from_fn(|index| bytes[at + index]))
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(std::array::from_fn(|index| bytes[at + index]))
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(std::array::from_fn(|index| bytes[at + index]))
}
