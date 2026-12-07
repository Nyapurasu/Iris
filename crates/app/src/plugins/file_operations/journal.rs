//! Durable receipts for plugin writes. This module owns neither UI nor file operations.

use std::fs::{self, File};
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::Kind;
use crate::platform::plugins::{lock_cache, plain};

const MAX_RECORDS: usize = 512;
const MAX_RECORD_BYTES: u64 = 512 * 1024;

static CHANGES: AtomicU64 = AtomicU64::new(1);

pub(in crate::plugins) fn generation() -> u64 {
    CHANGES.load(Ordering::Acquire)
}

/// Dropping the handle also releases ownership after a crash. Review and
/// reclamation try the same exclusive claim before making a durable decision.
pub(super) struct Writer {
    handle: Option<File>,
    changed: bool,
}

impl Writer {
    pub(super) fn settled(&mut self) {
        self.changed = false;
    }

    pub(super) fn new(root: &Path, id: &str) -> io::Result<Self> {
        fs::create_dir_all(root)?;
        plain(root, true)?;
        claim(root, id).map(|handle| Self {
            handle: Some(handle),
            changed: true,
        })
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        drop(self.handle.take());
        if self.changed {
            CHANGES.fetch_add(1, Ordering::Release);
        }
    }
}

fn claim(root: &Path, id: &str) -> io::Result<File> {
    crate::platform::plugins::claim_receipt(&path(root, id)?.with_extension("writing"))
}

fn try_claim(root: &Path, id: &str) -> io::Result<Option<File>> {
    match claim(root, id) {
        Ok(file) => Ok(Some(file)),
        Err(error) if crate::platform::plugins::receipt_is_claimed(&error) => Ok(None),
        Err(error) => Err(error),
    }
}

pub(super) fn epoch() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
}

pub(super) fn id(epoch: u128, invocation: u64) -> String {
    format!("{epoch:032x}{:08x}{invocation:016x}", std::process::id())
}

pub(super) fn valid_id(id: &str) -> bool {
    id.len() == 56 && id.bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct Owner {
    pub plugin: String,
    pub package: String,
    pub kind: Kind,
}

#[derive(Deserialize, Serialize)]
pub(super) struct Record {
    pub owner: Owner,
    pub intent: Vec<(PathBuf, PathBuf)>,
    pub result: Option<Value>,
    #[serde(default)]
    pub staged: Vec<Staged>,
}

#[derive(Deserialize, Serialize)]
pub(super) struct Staged {
    pub source: PathBuf,
    pub destination: PathBuf,
    pub temporary: PathBuf,
    pub identity: [u8; 24],
}

impl Record {
    pub(super) fn recover(
        &self,
        id: &str,
        identity: impl Fn(&Path) -> io::Result<[u8; 24]>,
    ) -> Value {
        let mut all_published = !self.intent.is_empty();
        let items: Vec<_> = self
            .intent
            .iter()
            .map(|(source, intended_destination)| {
                let Some(item) = self.staged.iter().find(|item| item.source == *source) else {
                    all_published = false;
                    return serde_json::json!({
                        "source": source, "destination": intended_destination, "status": "not_reported",
                    });
                };
                let matches = |path| identity(path).is_ok_and(|found| found == item.identity);
                let status = if matches(item.destination.as_path()) {
                    "published"
                } else if matches(item.temporary.as_path()) {
                    all_published = false;
                    "staged"
                } else {
                    all_published = false;
                    "not_reported"
                };
                serde_json::json!({
                    "source": item.source, "destination": item.destination, "status": status,
                })
            })
            .collect();
        serde_json::json!({
            "operation_id": id,
            "status": if all_published { "published" } else { "needs_reconciliation" },
            "items": items,
            "undo_available": false,
        })
    }
}

fn path(root: &Path, id: &str) -> io::Result<PathBuf> {
    if !valid_id(id) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid operation ID",
        ));
    }
    Ok(root.join(format!("{id}.json")))
}

pub(super) fn load(root: &Path, id: &str) -> io::Result<Record> {
    plain(root, true)?;
    let path = path(root, id)?;
    plain(&path, false)?;
    let mut data = Vec::new();
    File::open(path)?
        .take(MAX_RECORD_BYTES + 1)
        .read_to_end(&mut data)?;
    if data.len() as u64 > MAX_RECORD_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "oversize operation receipt",
        ));
    }
    Ok(serde_json::from_slice(&data)?)
}

pub(super) fn save(root: &Path, id: &str, record: &Record, new: bool) -> io::Result<()> {
    let path = path(root, id)?;
    fs::create_dir_all(root)?;
    plain(root, true)?;
    let _lock = lock_cache(&root.join(".journal-lock"))?;
    if new {
        make_room(root)?;
    } else {
        plain(&path, false)?;
    }
    persist(root, path, record, new)
}

fn persist(root: &Path, path: PathBuf, record: &Record, new: bool) -> io::Result<()> {
    let bytes = serde_json::to_vec(record)?;
    if bytes.len() as u64 > MAX_RECORD_BYTES {
        return Err(io::Error::other("operation receipt exceeds its size limit"));
    }
    let mut staged = tempfile::Builder::new()
        .prefix(".receipt-")
        .tempfile_in(root)?;
    staged.write_all(&bytes)?;
    staged.as_file().sync_all()?;
    if new {
        staged.persist_noclobber(path)?;
    } else {
        staged.persist(path)?;
    }
    Ok(())
}

fn entries(root: &Path) -> io::Result<Vec<(SystemTime, PathBuf)>> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(root)? {
        let path = entry?.path();
        let Some(id) = path.file_stem().and_then(|name| name.to_str()) else {
            continue;
        };
        if path.extension().is_some_and(|ext| ext == "json") && valid_id(id) {
            let modified = fs::symlink_metadata(&path)
                .and_then(|metadata| metadata.modified())
                .unwrap_or(UNIX_EPOCH);
            entries.push((modified, path));
        }
    }
    entries.sort_unstable();
    Ok(entries)
}

fn make_room(root: &Path) -> io::Result<()> {
    let entries = entries(root)?;
    if entries.len() < MAX_RECORDS {
        return Ok(());
    }
    let mut unresolved = Vec::new();
    for (_, path) in entries {
        let Some(id) = path.file_stem().and_then(|name| name.to_str()) else {
            continue;
        };
        let Ok(record) = load(root, id) else { continue };
        if record.result.is_some() {
            if let Some(_guard) = try_claim(root, id)? {
                return fs::remove_file(path);
            }
        } else {
            unresolved.push(path);
        }
    }
    // An interrupted publication is reclaimable even if no plugin ever asks
    // for its receipt. Ambiguous writes always require a local user's review.
    for path in unresolved {
        let Some(id) = path.file_stem().and_then(|name| name.to_str()) else {
            continue;
        };
        if let Some(_guard) = try_claim(root, id)?
            && load(root, id)?.recover(id, crate::platform::plugins::file_identity)["status"]
                == "published"
        {
            return fs::remove_file(path);
        }
    }
    Err(io::Error::other(
        "the plugin write journal is full of unresolved operations",
    ))
}

/// Re-read after acquiring ownership. A live writer has priority over inspection.
pub(super) fn resolve(
    root: &Path,
    id: &str,
    allow: impl Fn(&Owner) -> bool,
    acknowledge: bool,
) -> io::Result<Option<(Owner, Value)>> {
    let mut record = load(root, id)?;
    if !allow(&record.owner) {
        return Ok(None);
    }
    if let Some(result) = record.result {
        return Ok(Some((record.owner, result)));
    }
    let Some(_guard) = try_claim(root, id)? else {
        return Ok(Some((
            record.owner,
            serde_json::json!({"operation_id": id, "status": "committing"}),
        )));
    };
    record = load(root, id)?;
    if !allow(&record.owner) {
        return Ok(None);
    }
    if let Some(result) = record.result {
        return Ok(Some((record.owner, result)));
    }
    let mut result = record.recover(id, crate::platform::plugins::file_identity);
    if result["status"] == "published" || acknowledge {
        if result["status"] != "published" {
            result["status"] = "reviewed".into();
        }
        record.result = Some(result.clone());
        save(root, id, &record, false)?;
        CHANGES.fetch_add(1, Ordering::Release);
    }
    Ok(Some((record.owner, result)))
}

pub(in crate::plugins) struct PendingReview {
    pub id: String,
    pub plugin: String,
    pub first: Option<(PathBuf, PathBuf)>,
    pub count: usize,
}

pub(in crate::plugins) fn pending(root: &Path) -> io::Result<Vec<PendingReview>> {
    match plain(root, true) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        other => other?,
    }
    let mut pending = Vec::new();
    for (_, path) in entries(root)? {
        let Some(id) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let record = match load(root, id) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            other => other?,
        };
        if record.result.is_some() {
            continue;
        }
        let result = match resolve(root, id, |_| true, false) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            other => other?,
        };
        if result.is_some_and(|(_, value)| value["status"] == "needs_reconciliation") {
            pending.push(PendingReview {
                id: id.to_owned(),
                plugin: record.owner.plugin,
                count: record.intent.len(),
                first: record.intent.into_iter().next(),
            });
        }
    }
    Ok(pending)
}

/// Acknowledgement only records the user's review; it never repeats a file operation.
pub(in crate::plugins) fn acknowledge(root: &Path, id: &str) -> io::Result<()> {
    let result = resolve(root, id, |_| true, true)?;
    if result.is_some_and(|(_, payload)| payload["status"] == "committing") {
        return Err(io::ErrorKind::WouldBlock.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_write_record_survives_interruption_and_prevents_reuse() {
        let temp = tempfile::tempdir().unwrap();
        let id = id(epoch(), 1);
        let mut record = Record {
            owner: Owner {
                plugin: "org.arke.test".into(),
                package: "approved".into(),
                kind: Kind::Copy,
            },
            intent: vec![("old".into(), "new".into())],
            result: None,
            staged: Vec::new(),
        };
        save(temp.path(), &id, &record, true).unwrap();
        assert!(load(temp.path(), &id).unwrap().result.is_none());
        assert!(save(temp.path(), &id, &record, true).is_err());
        record.staged.push(Staged {
            source: "old".into(),
            destination: "new".into(),
            temporary: "staging".into(),
            identity: [1; 24],
        });
        save(temp.path(), &id, &record, false).unwrap();
        let interrupted = load(temp.path(), &id).unwrap();
        let before = interrupted.recover(&id, |path| {
            if path == Path::new("staging") {
                Ok([1; 24])
            } else {
                Err(io::ErrorKind::NotFound.into())
            }
        });
        assert_eq!(before["status"], "needs_reconciliation");
        assert_eq!(before["items"][0]["status"], "staged");
        let after = interrupted.recover(&id, |path| {
            if path == Path::new("new") {
                Ok([1; 24])
            } else {
                Err(io::ErrorKind::NotFound.into())
            }
        });
        assert_eq!(after["status"], "published");
        record.result = Some(serde_json::json!({"status":"done","operation_id":id}));
        save(temp.path(), &id, &record, false).unwrap();
        assert_eq!(load(temp.path(), &id).unwrap().result, record.result);
        assert!(load(temp.path(), "../ledger").is_err());
    }
    #[test]
    fn plugin_recovery_persists_verified_publication_and_requires_review_of_ambiguity() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let published = root.join("published");
        fs::write(&published, b"file").unwrap();
        let mut record = Record {
            owner: Owner {
                plugin: "test".into(),
                package: "revision".into(),
                kind: Kind::Copy,
            },
            intent: vec![(root.join("source"), published.clone())],
            result: None,
            staged: vec![Staged {
                source: root.join("source"),
                destination: published.clone(),
                temporary: root.join("stage"),
                identity: crate::platform::plugins::file_identity(&published).unwrap(),
            }],
        };
        let epoch = epoch();
        let confirmed = id(epoch, 1);
        let writer = Writer::new(root, &confirmed).unwrap();
        save(root, &confirmed, &record, true).unwrap();
        assert_eq!(
            resolve(root, &confirmed, |_| true, false)
                .unwrap()
                .unwrap()
                .1["status"],
            "committing"
        );
        drop(writer);
        assert_eq!(
            resolve(root, &confirmed, |_| true, false)
                .unwrap()
                .unwrap()
                .1["status"],
            "published"
        );
        assert_eq!(
            load(root, &confirmed).unwrap().result.unwrap()["status"],
            "published"
        );

        let uncertain = id(epoch, 2);
        record.staged.clear();
        save(root, &uncertain, &record, true).unwrap();
        assert_eq!(pending(root).unwrap()[0].id, uncertain);
        acknowledge(root, &uncertain).unwrap();
        assert!(pending(root).unwrap().is_empty());
        assert_eq!(
            load(root, &uncertain).unwrap().result.unwrap()["status"],
            "reviewed"
        );
        assert_eq!(fs::read(&published).unwrap(), b"file");
    }
}
