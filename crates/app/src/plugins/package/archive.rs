//! ZIP distribution for both plugin runtimes. Only the two named files may enter staging.

use std::fs::File;
use std::io::{BufReader, Read, Seek};
use std::path::Path;

use zip::read::{ArchiveOffset, Config, ZipFileEntry};
use zip::unstable::read::ZipIterable;
use zip::{CompressionMethod, ZipReadOptions};

use super::{MANIFEST, MAX_MANIFEST, Result, write_bounded};
use crate::plugins::manifest::{self, Installed, Manifest, Runtime};

pub(super) fn stage(source: &Path, target: &Path) -> Result<Installed> {
    if !source
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
    {
        return Err("select a .zip plugin package".into());
    }
    manifest::plain(source, false)?;
    manifest::plain(target, true)?;
    let file = File::open(source)?;
    let max_archive = Runtime::Native.byte_limit() + MAX_MANIFEST + 4 * 1024 * 1024;
    if file.metadata()?.len() > max_archive {
        return Err("plugin archive exceeds its size limit".into());
    }

    let mut reader = BufReader::new(file);
    let config = Config {
        archive_offset: ArchiveOffset::Known(0),
    };
    let mut archive = ZipIterable::try_new(&mut reader, config)?.enforce_header_consistency(true);
    if archive.len() != 2 {
        return Err(
            "plugin ZIP must contain plugin.json and its entry file at the archive root".into(),
        );
    }
    let mut entries = archive
        .files()?
        .collect::<zip::result::ZipResult<Vec<_>>>()?;
    let manifest_index = entries
        .iter()
        .position(|entry| entry.name_raw() == MANIFEST.as_bytes())
        .ok_or("plugin ZIP is missing plugin.json at the archive root")?;
    let entry = entries.remove(manifest_index);
    stage_file(entry, &mut reader, &target.join(MANIFEST), MAX_MANIFEST)?;
    let candidate = Manifest::read(target)?;
    candidate.compatibility()?;
    let entry = entries
        .pop()
        .ok_or("plugin ZIP is missing its entry file")?;
    if entry.name_raw() != candidate.library.as_bytes() {
        return Err("plugin ZIP entry file must match the library in plugin.json".into());
    }
    stage_file(
        entry,
        &mut reader,
        &target.join(&candidate.library),
        candidate.runtime.byte_limit(),
    )?;
    Ok(Installed::inspect(target.to_owned(), &candidate.id)?)
}

fn stage_file<'a, R: Read + Seek>(
    entry: ZipFileEntry<'a>,
    reader: &'a mut R,
    target: &Path,
    limit: u64,
) -> Result<()> {
    if !entry.is_file()
        || entry
            .unix_mode()
            .is_some_and(|mode| !matches!(mode & 0o170_000, 0 | 0o100_000))
        || entry.encrypted()
        || !matches!(
            entry.compression(),
            CompressionMethod::Stored | CompressionMethod::Deflated
        )
    {
        return Err(
            "plugin ZIP entries must be regular files stored or deflated without encryption".into(),
        );
    }
    let size = entry.size();
    if size > limit {
        return Err("plugin file exceeds its size limit".into());
    }
    let input = entry.with_reader(reader, ZipReadOptions::default())?;
    if write_bounded(input, target, limit)? != size {
        return Err("plugin ZIP entry size does not match its contents".into());
    }
    Ok(())
}
