//! Durable checkpoint generation and append-only, independently validated updates.
//! The base snapshot is published before the old log is retired. An interrupted
//! compaction therefore leaves either the old pair or a complete new snapshot.
use flate2::{Compression, read::ZlibDecoder, write::ZlibEncoder};
use std::{
    borrow::Cow,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::Path,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const MAGIC: &[u8; 8] = b"IRISDL01";
const HEADER: usize = 40;
// Lengths are bounded well below bit 31. Older frames always use zlib.
const RAW: u32 = 1 << 31;
const COMPRESS_AT: usize = 4 * 1024;
const MAX_RAW: usize = 256 * 1024 * 1024;
const LOG_LIMIT: u64 = 16 * 1024 * 1024;
const MAX_APPENDS: u32 = 128;

#[derive(Default, Clone, Copy)]
pub(super) struct Writer {
    generation: u128,
    base: u64,
    number: u32,
    length: u64,
    pub(super) seq: u64,
    pub(super) attempted: u64,
    pub(super) skipped: u64,
    pub(super) records: usize,
    pub(super) slow: bool,
    baseline: u64,
    organized: Option<Instant>,
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid Iris index delta")
}

fn encode(raw: &[u8], state: Writer) -> io::Result<Vec<u8>> {
    if raw.len() > MAX_RAW {
        return Err(invalid());
    }
    let mut bytes = Vec::with_capacity(HEADER);
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(&state.generation.to_le_bytes());
    bytes.extend_from_slice(&state.base.to_le_bytes());
    bytes.extend_from_slice(&state.number.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    if raw.len() >= COMPRESS_AT {
        let mut encoder = ZlibEncoder::new(&mut bytes, Compression::fast());
        encoder.write_all(raw)?;
        encoder.finish()?;
    }
    let stored = bytes.len() == HEADER || bytes.len() - HEADER > raw.len() * 9 / 10;
    if stored {
        bytes.truncate(HEADER);
        bytes.extend_from_slice(raw);
    }
    let len = u32::try_from(bytes.len() - HEADER).map_err(io::Error::other)?
        | if stored { RAW } else { 0 };
    bytes[36..40].copy_from_slice(&len.to_le_bytes());
    let crc = crc32fast::hash(&bytes);
    bytes.extend_from_slice(&crc.to_le_bytes());
    Ok(bytes)
}

fn decode<'a>(input: &mut &'a [u8], state: Writer) -> Option<Cow<'a, [u8]>> {
    let header = input.get(..HEADER)?;
    if header.get(..8)? != MAGIC
        || header[8..24] != state.generation.to_le_bytes()
        || header[24..32] != state.base.to_le_bytes()
        || header[32..36] != state.number.to_le_bytes()
    {
        return None;
    }
    let flags = u32::from_le_bytes(header[36..40].try_into().ok()?);
    let len = (flags & !RAW) as usize;
    if len > MAX_RAW {
        return None;
    }
    let (data, tail) = input.split_at_checked(HEADER.checked_add(len)?)?;
    let (crc, tail) = tail.split_at_checked(4)?;
    if crc != crc32fast::hash(data).to_le_bytes() {
        return None;
    }
    if flags & RAW != 0 {
        *input = tail;
        return Some(Cow::Borrowed(&data[HEADER..]));
    }
    let mut raw = Vec::with_capacity(len.saturating_mul(2).min(8 * 1024 * 1024));
    ZlibDecoder::new(&data[HEADER..])
        .take(MAX_RAW as u64 + 1)
        .read_to_end(&mut raw)
        .ok()?;
    if raw.len() > MAX_RAW {
        return None;
    }
    *input = tail;
    Some(Cow::Owned(raw))
}

fn read_bounded(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let file = File::open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > limit {
        return Err(invalid());
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(invalid());
    }
    Ok(bytes)
}

impl Writer {
    pub(super) fn consolidate(&self, live: usize, updated: usize) -> bool {
        // A replacement of nearly every key costs about as much as appending
        // that frame, even before accounting for the old data we can retire.
        if self.number > 0 && live >= 128 && updated.saturating_mul(4) >= live.saturating_mul(3) {
            return true;
        }
        if self.length < 64 * 1024
            || self
                .organized
                .is_some_and(|at| at.elapsed() < Duration::from_mins(2))
        {
            return false;
        }
        self.slow
            || self.records.saturating_add(updated) >= live.saturating_mul(2)
            || (self.length >= self.baseline.saturating_mul(2) && self.records > live)
    }

    pub(super) fn compact(&self, base: u64) -> bool {
        self.generation == 0
            || self.base != base
            || self.number >= MAX_APPENDS
            || self.length >= LOG_LIMIT
    }

    pub(super) fn write(
        &mut self,
        path: &Path,
        base: u64,
        full: bool,
        raw: &[u8],
    ) -> io::Result<u64> {
        let log = path.with_extension("delta");
        if full {
            let generation = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
                .max(self.generation.saturating_add(1));
            let mut state = Self {
                generation,
                base,
                ..Self::default()
            };
            let bytes = encode(raw, state)?;
            let tmp = path.with_extension("checkpoint.tmp");
            // Do not truncate a leftover temp file through a link.
            match fs::remove_file(&tmp) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
            let mut file = File::create_new(&tmp)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            drop(file);
            fs::rename(tmp, path)?;
            state.baseline = bytes.len() as u64;
            state.organized = Some(Instant::now());
            *self = state;
            let _ = fs::remove_file(log);
            return Ok(bytes.len() as u64);
        }
        let mut next = *self;
        next.number += 1;
        let bytes = encode(raw, next)?;
        // Append only to a regular log of the expected generation/length. If a
        // previous append tore, replace the pair at the next checkpoint.
        let mut options = OpenOptions::new();
        options.append(true).create_new(self.length == 0);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt as _;
            options.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
        }
        let mut file = options.open(log)?;
        let meta = file.metadata()?;
        if !meta.is_file() || meta.len() != self.length || next.base != base {
            return Err(invalid());
        }
        file.write_all(&bytes)?;
        file.sync_data()?;
        next.length += bytes.len() as u64;
        *self = next;
        Ok(bytes.len() as u64)
    }

    /// Commit each frame only after both its CRC and its payload validate. A bad
    /// tail never advances the cursor past the last replayable change.
    pub(super) fn read(
        path: &Path,
        base: u64,
        mut apply: impl FnMut(&[u8]) -> bool,
    ) -> Option<Self> {
        let bytes = read_bounded(path, 2 * MAX_RAW as u64).ok()?;
        if bytes.starts_with(super::CHECKPOINT_MAGIC) {
            return apply(&bytes).then(Self::default);
        }
        let mut state = Self {
            generation: u128::from_le_bytes(bytes.get(8..24)?.try_into().ok()?),
            base,
            ..Self::default()
        };
        state.baseline = bytes.len() as u64;
        let mut rest = bytes.as_slice();
        let raw = decode(&mut rest, state)?;
        if !rest.is_empty() || !apply(&raw) {
            return None;
        }
        drop(raw);
        drop(bytes);
        let bytes = match read_bounded(
            &path.with_extension("delta"),
            LOG_LIMIT + 2 * MAX_RAW as u64,
        ) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Some(state),
            Err(_) => return Some(Self::default()),
        };
        let mut tail = bytes.as_slice();
        while !tail.is_empty() {
            state.number += 1;
            if state.number > MAX_APPENDS
                || !decode(&mut tail, state).is_some_and(|raw| apply(&raw))
            {
                log::warn!(
                    "global search: recovered {} complete index deltas, ignoring invalid tail",
                    state.number - 1
                );
                return Some(Self::default());
            }
        }
        state.length = bytes.len() as u64;
        Some(state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_delta_raw_and_compressed_frames_share_one_log() {
        let w = Writer {
            generation: 1,
            ..Writer::default()
        };
        let tiny = b"one";
        let large = vec![9; 32768];
        let mut bytes = encode(tiny, w).unwrap();
        bytes.extend(encode(&large, w).unwrap());
        assert!(bytes.len() < large.len());
        let mut rest = bytes.as_slice();
        assert!(matches!(decode(&mut rest, w), Some(Cow::Borrowed(b"one"))));
        assert_eq!(&*decode(&mut rest, w).unwrap(), &large);
        assert!(rest.is_empty());
        assert!(!w.consolidate(1000, 1000));
        let w = Writer { number: 1, ..w };
        assert!(w.consolidate(1000, 1000));
        assert!(!w.consolidate(1000, 10));
        let w = Writer {
            length: 65536,
            slow: true,
            ..w
        };
        assert!(w.consolidate(1000, 10));
        assert!(
            !Writer {
                organized: Some(Instant::now()),
                ..w
            }
            .consolidate(1000, 10)
        );
    }

    #[test]
    fn index_delta_compaction_rejects_previous_generation_and_bad_crc() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("index.checkpoint");
        let delta = root.with_extension("delta");
        let mut writer = Writer::default();
        writer.write(&root, 3, true, b"first").unwrap();
        let original = fs::read(&root).unwrap();
        for _ in 0..MAX_APPENDS {
            assert!(!writer.compact(3));
            writer.write(&root, 3, false, b"added").unwrap();
        }
        assert!(writer.compact(3));
        let old_log = fs::read(&delta).unwrap();
        let mut corrupt = old_log.clone();
        *corrupt.last_mut().unwrap() ^= 1;
        fs::write(&delta, &corrupt).unwrap();
        let mut count = 0;
        let recovered = Writer::read(&root, 3, |_| {
            count += 1;
            true
        })
        .unwrap();
        assert_eq!(count, MAX_APPENDS);
        assert!(recovered.compact(3));
        assert_eq!(fs::read(&root).unwrap(), original);
        writer.write(&root, 3, true, b"second").unwrap();
        assert!(!delta.exists());
        // Simulate a crash between snapshot publication and log cleanup.
        fs::write(&delta, old_log).unwrap();
        let mut restored = Vec::new();
        Writer::read(&root, 3, |b| {
            restored.extend_from_slice(b);
            true
        })
        .unwrap();
        assert_eq!(restored, b"second");
        assert!(Writer::read(&root, 4, |_| panic!("wrong volume")).is_none());
    }

    #[test]
    fn index_delta_reads_legacy_and_rejects_every_incomplete_frame() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("index.checkpoint");
        fs::write(&path, super::super::CHECKPOINT_MAGIC).unwrap();
        let old = Writer::read(&path, 1, |bytes| bytes == super::super::CHECKPOINT_MAGIC).unwrap();
        assert!(old.compact(1));
        let frame = encode(b"valid", old).unwrap();
        for i in 0..frame.len() {
            assert!(decode(&mut &frame[..i], old).is_none());
        }
        assert_eq!(&*decode(&mut &frame[..], old).unwrap(), b"valid");
    }
}
